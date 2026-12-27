// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

//! Kokoro-82M DJ announcements.
//!
//! The announcement pipeline has three parts:
//!
//! 1. [`DjController::announce`] is called when a track starts. It asks a
//!    background worker to render the sentence with Kokoro immediately; the
//!    voice starts as soon as the clip is ready and playback is active. Tracks
//!    shorter than 30 seconds are skipped.
//! 2. The worker owns the loaded model, so loading and synthesis never block
//!    the UI or the audio callback. The voice, language, speed and model folder
//!    are all configurable from Settings.
//! 3. [`DjMixer`] is shared with the cpal callback. While a clip is playing it
//!    ducks the SID music and adds the voice samples, so the tune keeps playing
//!    underneath the DJ.

use any_tts::{ModelType, SynthesisRequest, TtsConfig, TtsModel, load_model};
use serde::Deserialize;
use std::collections::hash_map::RandomState;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Hugging Face repository that hosts the Kokoro-82M model files.
pub const MODEL_REPO: &str = "hexgrad/Kokoro-82M";
/// Source shown in the download dialog and used for the tree/resolve requests.
pub const MODEL_SOURCE_URL: &str = "https://huggingface.co/hexgrad/Kokoro-82M";
const MODEL_API_BASE: &str = "https://huggingface.co/api/models/hexgrad/Kokoro-82M/tree/main";
const MODEL_RESOLVE_BASE: &str = "https://huggingface.co/hexgrad/Kokoro-82M/resolve/main";

/// Tracks shorter than this are not introduced.
pub const MIN_ANNOUNCE_TRACK_DURATION: Duration = Duration::from_secs(30);

/// Default SID volume while the DJ is speaking (0.0 - 1.0).
pub const DEFAULT_MUSIC_VOLUME_DURING_TALK: f32 = 0.35;

/// Extra gain applied to the synthesized voice.
const VOICE_GAIN: f32 = 0.9;

/// Default Kokoro voice used for the announcements.
pub const DEFAULT_VOICE: &str = "af_jessica";

/// Default speaking-rate multiplier.
pub const DEFAULT_SPEED: f32 = 0.9;

/// Default language code passed to `SynthesisRequest::with_language`.
pub const DEFAULT_LANGUAGE: &str = "en-us";

/// Language choices for the Settings picker: `(any-tts code, display label)`.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en-us", "US American English"),
    ("en-gb", "🇬🇧 British English"),
    ("ja", "🇯🇵 Japanese"),
    ("es", "🇪🇸 Spanish"),
    ("fr", "🇫🇷 French"),
    ("it", "🇮🇹 Italian"),
];

/// Only these Kokoro voice families are indexed in the Settings picker.
const VOICE_PREFIXES: &[&str] = &[
    "am_", "af_", "bf_", "bm_", "em_", "ef_", "jm_", "jf_", "im_", "if_", "ff_",
];

/// Fixed sentence spoken by the Settings "Test" button.
pub const VOICE_TEST_TEXT: &str = "Microphone check, one, two, three. Testing levels now.";

/// Anons 10 saniyeyi geçmesin diye başlık ve sanatçı kelime sayısıyla sınırlandırılır.
const MAX_TITLE_WORDS: usize = 8;
const MAX_AUTHOR_WORDS: usize = 4;

/// Parçadan önce söylenebilecek kısa DJ girişleri (50 adet).
const PREFIXES: &[&str] = &[
    "Alright, cassette people!",
    "Turn it up, folks!",
    "Here's one for the 64 crowd.",
    "Fire up the SID chip!",
    "Grab your joystick, here we go.",
    "Sixty-four K of pure magic.",
    "Coming to you from the cassette deck.",
    "Let's rewind to 1985.",
    "Ladies and gents, stay tuned.",
    "Big shout to the demoscene!",
    "Hold on to your floppy disks.",
    "Brace yourselves, it's retro time.",
    "Straight out of the 6581 chip.",
    "Plug in the joystick, friends.",
    "Lock and load the datasette.",
    "Here comes the funky waveform.",
    "Listen to those arpeggios.",
    "Tape deck rolling, let's go.",
    "This one's a certified classic.",
    "From the bedrooms of the eighties.",
    "Neon lights on, it's showtime.",
    "Check this out, retro fans.",
    "Back to the sound of the eighties.",
    "Power on, volume up.",
    "Old school vibes incoming.",
    "Keep it locked on, friends.",
    "Dig out your mixtapes, here we go.",
    "Ready for some synth heaven?",
    "Calling all demo lovers.",
    "Ahoy, sound hunters!",
    "Gonna blow your mind, folks.",
    "Pixel perfect, sonic perfect.",
    "Dust off the disk drive, here we go.",
    "Old school, cool school.",
    "Smooth like a cassette, spinning now.",
    "Stay groovy, cruising through 1987.",
    "Nothing but pure chiptune love.",
    "Boot up the magic, folks.",
    "Heads up, a classic is spinning.",
    "Wake up, the SID is talking.",
    "Tune in, turn up, get funky.",
    "Radio's on, and we're off.",
    "A little neon and a lot of noise.",
    "Feel the rush of the past.",
    "Sit back and let the chip sing.",
    "Time to get nostalgic, everybody.",
    "Yo, retro heads, this one's for you.",
    "Lights, camera, SID chip.",
    "Hit play, the eighties are back.",
    "Mix it up, the commodore way.",
    "Big love to the scene, here we go.",
];

/// Parçadan sonra söylenebilecek kısa DJ kapanışları (50 adet).
const SUFFIXES: &[&str] = &[
    "Keep those joysticks warm.",
    "Stay tuned, more chip music coming up.",
    "That's the sound of 1985, folks.",
    "Turn it up one more notch!",
    "You're listening to the best retro hits.",
    "Rewind it if you missed a note.",
    "Keep the spirit alive, friends.",
    "Hope you enjoyed that little trip back.",
    "Don't touch that dial, we're not done.",
    "Thanks for riding along, retro fans.",
    "Peace out, and keep crunching bits.",
    "Now that's what I call a chiptune.",
    "Give it up for the coder, folks!",
    "Stay sharp, stay retro.",
    "That one goes straight to the hall of fame.",
    "Keep your floppies safe out there.",
    "Blow a kiss to the SID chip.",
    "Eighties forever, baby.",
    "We'll be right back with more retro goodness.",
    "And that's a wrap for this one.",
    "Thanks for hanging out, cassette crew.",
    "Hit rewind and do it again.",
    "Turn that joystick up to eleven.",
    "Respect to the bedroom coders.",
    "Pass the mixtape around, folks.",
    "Still rocking the 6581 like it's 1987.",
    "Another gem from the golden era.",
    "Yeah, that's pure oldschool magic.",
    "Let the arpeggios carry you home.",
    "Keep it locked, we'll be right back.",
    "Now that's a seriously groovy tune.",
    "Let's keep the retro fire burning.",
    "Hope your speakers survived that one.",
    "What a ride, huh?",
    "Gonna keep the vibes rolling.",
    "That's how we roll on the retro side.",
    "Smoking hot chiptune, no question.",
    "Bits, bytes, and big smiles, folks.",
    "Keep those demos coming, friends.",
    "Tune in next time for more blips and bloops.",
    "Alright, that's a certified oldie.",
    "Stay groovy, retro people.",
    "Let it echo through the neon night.",
    "Catch you on the flip side.",
    "Another round of sweet SID sounds.",
    "That's a tune you won't forget.",
    "Save your lives and your sound cards.",
    "Get out there and make some noise.",
    "Ride that waveform, friends.",
    "We're keeping the eighties alive tonight.",
    "Okay, one more for the road.",
];

/// Başlık ve sanatçı birlikteyken kullanılan 10 anons şablonu.
const ANNOUNCE_BOTH: &[&str] = &[
    "Coming up next, {title} by {author}.",
    "Spinning right now, {title} by {author}.",
    "Dropping the needle on {title} by {author}.",
    "Here's {title}, by {author}.",
    "We've got {title} by {author} on the turntable.",
    "Fresh from the SID chip, {title} by {author}.",
    "Next on the cassette deck, {title} by {author}.",
    "Pumping out {title} by {author} right now.",
    "On the speakers tonight, {title} by {author}.",
    "Cranking up {title}, by {author}.",
];

/// Yalnızca başlık varken kullanılan 10 anons şablonu.
const ANNOUNCE_TITLE_ONLY: &[&str] = &[
    "Coming up next, {title}.",
    "Spinning right now, {title}.",
    "Dropping the needle on {title}.",
    "Here's {title}.",
    "We've got {title} on the turntable.",
    "Fresh from the SID chip, {title}.",
    "Next on the cassette deck, {title}.",
    "Pumping out {title} right now.",
    "On the speakers tonight, {title}.",
    "Cranking up {title}.",
];

/// Yalnızca sanatçı varken kullanılan 10 anons şablonu.
const ANNOUNCE_AUTHOR_ONLY: &[&str] = &[
    "Coming up next, a tune by {author}.",
    "Spinning right now, a track by {author}.",
    "Dropping the needle on something by {author}.",
    "Here's a classic by {author}.",
    "We've got a tune by {author} on the turntable.",
    "Fresh from the SID chip, music by {author}.",
    "Next on the cassette deck, {author}.",
    "Pumping out a track by {author} right now.",
    "On the speakers tonight, {author}.",
    "Cranking up something by {author}.",
];

/// Standart kütüphaneden rastgele bir u64 üretir (harici crate gerekmez).
fn random_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// Listeden rastgele bir eleman seçer.
///
/// "tonight" içeren ifadeler yalnızca yerel saat 18:00-00:00 arasındayken
/// kullanılabilir; bu aralık dışında bu ifadeler aday havuzundan çıkarılır.
fn pick(list: &'static [&'static str]) -> &'static str {
    let allow_tonight = is_tonight_now();
    let mut count = 0usize;
    for &s in list {
        if allow_tonight || !contains_tonight(s) {
            count += 1;
        }
    }
    if count == 0 {
        return list[(random_u64() % list.len() as u64) as usize];
    }
    let mut pick_index = (random_u64() % count as u64) as usize;
    for &s in list {
        let eligible = allow_tonight || !contains_tonight(s);
        if !eligible {
            continue;
        }
        if pick_index == 0 {
            return s;
        }
        pick_index -= 1;
    }
    list[(random_u64() % list.len() as u64) as usize]
}

fn contains_tonight(s: &str) -> bool {
    s.as_bytes()
        .windows(7)
        .any(|w| w.eq_ignore_ascii_case(b"tonight"))
}

/// "Tonight" is only used in the local evening window (18:00..00:00).
fn is_tonight_now() -> bool {
    use chrono::Timelike;
    is_tonight_hour(chrono::Local::now().hour())
}

fn is_tonight_hour(hour: u32) -> bool {
    (18..24).contains(&hour)
}

/// Metni en fazla `max` kelimeye indirir.
fn limit_words(s: &str, max: usize) -> String {
    s.split_whitespace().take(max).collect::<Vec<_>>().join(" ")
}

/// One request for the background render worker.
struct RenderRequest {
    generation: u64,
    text: String,
    model_path: PathBuf,
    voice: String,
    language: String,
    speed: f32,
}

/// One finished (or failed) render.
enum RenderResult {
    Ready {
        generation: u64,
        sample_rate: u32,
        samples: Vec<f32>,
    },
    Error {
        generation: u64,
        message: String,
    },
}

/// An announcement or Settings voice test whose audio is being rendered.
struct PendingAnnouncement {
    generation: u64,
    /// Filled in by the render worker. Playback starts as soon as the clip is
    /// ready and the SID is actually playing, so pausing never cuts the voice.
    clip: Option<Vec<f32>>,
    /// A Settings preview starts even while the player is paused.
    preview: bool,
}

/// Shared voice mixer. The cpal callback locks this for the duration of one
/// buffer; the UI thread only touches it when an announcement starts or stops.
pub struct DjMixer {
    clip: Vec<f32>,
    pos: usize,
    music_volume: f32,
    /// A Settings preview is heard even when the SID player is paused.
    preview: bool,
    /// Lock-free flag so the audio callback skips buffer copies when silent.
    speaking: Arc<AtomicBool>,
}

impl DjMixer {
    fn new() -> Self {
        Self {
            clip: Vec::new(),
            pos: 0,
            music_volume: DEFAULT_MUSIC_VOLUME_DURING_TALK,
            preview: false,
            speaking: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Lock-free handle indicating whether a DJ clip is currently queued.
    pub fn speaking_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.speaking)
    }

    /// Wraps a mixer in the `Arc<Mutex<_>>` shared by the controller and the
    /// audio callback.
    pub fn shared() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::new()))
    }

    /// Starts playing `clip`, which must already be at the output sample rate.
    pub fn start(&mut self, clip: Vec<f32>) {
        self.start_clip(clip, false);
    }

    /// Starts a Settings preview that is audible while the player is paused.
    pub fn start_preview(&mut self, clip: Vec<f32>) {
        self.start_clip(clip, true);
    }

    fn start_clip(&mut self, clip: Vec<f32>, preview: bool) {
        let has_samples = !clip.is_empty();
        self.clip = clip;
        self.pos = 0;
        self.preview = preview;
        self.speaking.store(has_samples, Ordering::Release);
    }

    /// Stops the current clip immediately.
    pub fn stop(&mut self) {
        self.clip.clear();
        self.pos = 0;
        self.preview = false;
        self.speaking.store(false, Ordering::Release);
    }

    /// True while a clip is still being mixed.
    pub fn is_speaking(&self) -> bool {
        self.pos < self.clip.len()
    }

    /// Sets the SID level used while the DJ speaks.
    pub fn set_music_volume(&mut self, volume: f32) {
        self.music_volume = volume.clamp(0.0, 1.0);
    }

    /// Mixes the current announcement into `buffer` and ducks the music.
    ///
    /// `buffer` contains the SID output. When `paused` is true a track
    /// announcement is frozen as well, but a Settings preview keeps playing.
    pub fn mix(&mut self, buffer: &mut [f32], paused: bool) {
        if (paused && !self.preview) || !self.is_speaking() || buffer.is_empty() {
            return;
        }

        // Duck the whole buffer so the music does not jump back up when the
        // voice ends a few samples before the buffer does.
        for sample in buffer.iter_mut() {
            *sample *= self.music_volume;
        }

        let remaining = self.clip.len() - self.pos;
        let count = buffer.len().min(remaining);
        for (out, voice) in buffer.iter_mut().zip(self.clip[self.pos..].iter()) {
            *out = (*out + *voice * VOICE_GAIN).clamp(-1.0, 1.0);
        }
        self.pos += count;

        if self.pos >= self.clip.len() {
            self.stop();
        }
    }
}

/// Owns the render worker and schedules announcements.
pub struct DjController {
    mixer: Arc<Mutex<DjMixer>>,
    request_tx: Sender<RenderRequest>,
    result_rx: Receiver<RenderResult>,
    device_sample_rate: u32,
    generation: u64,
    pending: Option<PendingAnnouncement>,
    enabled: bool,
    model_path: Option<PathBuf>,
    voice: String,
    voices: Vec<String>,
    language: String,
    speed: f32,
    music_volume: f32,
    /// Last worker error, kept for the Settings panel.
    last_error: Option<String>,
    /// Error that has not yet been shown in the status bar.
    pending_status: Option<String>,
    /// Most recent sentence sent to Kokoro, shown in the player panel.
    last_announce: Option<String>,
}

impl DjController {
    /// Creates the controller and its background render worker.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device_sample_rate: u32,
        enabled: bool,
        model_path: Option<PathBuf>,
        voice: String,
        speed: f32,
        music_volume: f32,
        language: String,
    ) -> Self {
        let (request_tx, result_rx) = spawn_worker();
        let model_path = model_path.filter(|path| !path.as_os_str().is_empty());
        let voices = model_path
            .as_deref()
            .map(discover_voices)
            .unwrap_or_default();
        let mixer = DjMixer::shared();
        let music_volume = music_volume.clamp(0.0, 1.0);
        mixer
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .set_music_volume(music_volume);

        Self {
            mixer,
            request_tx,
            result_rx,
            device_sample_rate,
            generation: 0,
            pending: None,
            enabled,
            model_path,
            voice: if voice.trim().is_empty() {
                DEFAULT_VOICE.to_string()
            } else {
                voice
            },
            voices,
            language: if LANGUAGES
                .iter()
                .any(|(code, _)| language.eq_ignore_ascii_case(code))
            {
                language
            } else {
                DEFAULT_LANGUAGE.to_string()
            },
            speed: if speed.is_finite() && speed > 0.0 {
                speed
            } else {
                DEFAULT_SPEED
            },
            music_volume,
            last_error: None,
            pending_status: None,
            last_announce: None,
        }
    }

    /// Mixer handle for the cpal callback.
    pub fn mixer(&self) -> Arc<Mutex<DjMixer>> {
        Arc::clone(&self.mixer)
    }

    /// Lock-free flag indicating whether a DJ clip is currently queued.
    pub fn speaking_flag(&self) -> Arc<AtomicBool> {
        self.mixer
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .speaking_flag()
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.stop();
        }
    }

    pub fn model_path(&self) -> Option<&Path> {
        self.model_path.as_deref()
    }

    pub fn set_model_path(&mut self, path: Option<PathBuf>) {
        let path = path.filter(|path| !path.as_os_str().is_empty());
        if self.model_path == path {
            return;
        }
        self.stop();
        self.model_path = path;
        self.refresh_voices();
        self.last_error = None;
    }

    /// Re-reads `<model folder>/voices/*.pt` for the voice picker.
    pub fn refresh_voices(&mut self) {
        self.voices = self
            .model_path
            .as_deref()
            .map(discover_voices)
            .unwrap_or_default();
        if !self.voices.is_empty() && !self.voices.contains(&self.voice) {
            self.voice = self.voices[0].clone();
        }
    }

    pub fn voices(&self) -> &[String] {
        &self.voices
    }

    pub fn voice(&self) -> &str {
        &self.voice
    }

    pub fn set_voice(&mut self, voice: String) {
        let voice = voice.trim().to_string();
        if !voice.is_empty() {
            self.voice = voice;
        }
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn set_language(&mut self, language: String) {
        if LANGUAGES
            .iter()
            .any(|(code, _)| language.eq_ignore_ascii_case(code))
        {
            self.language = language;
        }
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: f32) {
        if speed.is_finite() && speed > 0.0 {
            self.speed = speed;
        }
    }

    pub fn music_volume(&self) -> f32 {
        self.music_volume
    }

    pub fn set_music_volume(&mut self, volume: f32) {
        self.music_volume = volume.clamp(0.0, 1.0);
        self.lock_mixer().set_music_volume(self.music_volume);
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Returns an error that has not been reported in the status bar yet.
    pub fn take_status(&mut self) -> Option<String> {
        self.pending_status.take()
    }

    /// The full sentence used for the most recent queued announcement.
    pub fn last_announce(&self) -> Option<&str> {
        self.last_announce.as_deref()
    }

    /// Starts rendering an announcement for a newly started track.
    ///
    /// Kokoro is put to work as soon as the SID begins playing; there is no
    /// fixed waiting period. The clip is played as soon as it is ready. Calling
    /// this again (for example when the user skips to another track) cancels
    /// the previous announcement. Short tracks are left alone.
    pub fn announce(&mut self, title: &str, author: &str, track_duration: Duration) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.lock_mixer().stop();

        if !self.enabled || track_duration < MIN_ANNOUNCE_TRACK_DURATION {
            return;
        }
        let Some(model_path) = self.model_path.clone() else {
            return;
        };
        let text = announcement_text(title, author);
        if text.is_empty() {
            return;
        }

        let generation = self.generation;
        let request = RenderRequest {
            generation,
            text: text.clone(),
            model_path,
            voice: self.voice.clone(),
            language: self.language.clone(),
            speed: self.speed,
        };
        if self.request_tx.send(request).is_err() {
            self.record_error("The DJ render thread is not running.".to_string());
            return;
        }
        self.last_announce = Some(text);

        self.pending = Some(PendingAnnouncement {
            generation,
            clip: None,
            preview: false,
        });
    }

    /// Renders and speaks the fixed Settings test sentence with the selected
    /// voice. Unlike a track announcement this does not need the DJ to be
    /// enabled and plays even while the player is paused.
    pub fn test_voice(&mut self) {
        let Some(model_path) = self.model_path.clone() else {
            self.record_error("Choose a Kokoro model folder before testing a voice.".to_string());
            return;
        };

        self.stop();
        let generation = self.generation;
        let request = RenderRequest {
            generation,
            text: VOICE_TEST_TEXT.to_string(),
            model_path,
            voice: self.voice.clone(),
            language: self.language.clone(),
            speed: self.speed,
        };
        if self.request_tx.send(request).is_err() {
            self.record_error("The DJ render thread is not running.".to_string());
            return;
        }

        self.pending_status = Some("Testing DJ voice…".to_string());
        self.pending = Some(PendingAnnouncement {
            generation,
            clip: None,
            preview: true,
        });
    }

    /// Stops the current announcement and ignores any render still in flight.
    pub fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.lock_mixer().stop();
    }

    /// Drains finished renders and starts the voice as soon as it is ready.
    ///
    /// `playback_active` is false while the player is paused or seeking. The
    /// finished clip is kept until playback resumes, so a pause never cuts the
    /// announcement off halfway through. Settings voice tests start immediately
    /// even while the player is paused.
    pub fn poll(&mut self, playback_active: bool) {
        loop {
            match self.result_rx.try_recv() {
                Ok(RenderResult::Ready {
                    generation,
                    sample_rate,
                    samples,
                }) => {
                    if let Some(pending) = &mut self.pending
                        && pending.generation == generation
                    {
                        let clip = resample_linear(&samples, sample_rate, self.device_sample_rate);
                        if !clip.is_empty() {
                            pending.clip = Some(clip);
                        }
                    }
                }
                Ok(RenderResult::Error {
                    generation,
                    message,
                }) => {
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.generation == generation)
                    {
                        self.pending = None;
                        self.record_error(message);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }

        let preview = self.pending.as_ref().is_some_and(|pending| pending.preview);
        if !playback_active && !preview {
            return;
        }
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        if let Some(clip) = pending.clip.take() {
            if preview {
                self.lock_mixer().start_preview(clip);
            } else {
                self.lock_mixer().start(clip);
            }
            self.pending = None;
        }
    }

    fn lock_mixer(&self) -> std::sync::MutexGuard<'_, DjMixer> {
        self.mixer.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn record_error(&mut self, message: String) {
        if self.last_error.as_deref() != Some(message.as_str()) {
            self.last_error = Some(message.clone());
            self.pending_status = Some(format!("DJ: {message}"));
        }
    }
}

/// Lists the supported `.pt` voice files in a model folder, sorted by name.
fn discover_voices(model_path: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(model_path.join("voices")) else {
        return Vec::new();
    };
    let mut voices = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".pt") else {
            continue;
        };
        let lower = stem.to_ascii_lowercase();
        if !VOICE_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        {
            continue;
        }
        voices.push(stem.to_string());
    }
    voices.sort();
    voices.dedup();
    voices
}

/// Spawns the worker that loads Kokoro once and renders requests in order.
fn spawn_worker() -> (Sender<RenderRequest>, Receiver<RenderResult>) {
    let (request_tx, request_rx) = mpsc::channel::<RenderRequest>();
    let (result_tx, result_rx) = mpsc::channel::<RenderResult>();

    let _ = thread::Builder::new()
        .name("sidcraft-kokoro".to_string())
        .spawn(move || {
            let mut model: Option<Box<dyn TtsModel>> = None;
            let mut loaded_path: Option<PathBuf> = None;

            loop {
                let Ok(mut request) = request_rx.recv() else {
                    break;
                };
                // Skip requests that were superseded while this one was queued.
                while let Ok(newer) = request_rx.try_recv() {
                    request = newer;
                }

                if loaded_path.as_deref() != Some(request.model_path.as_path()) {
                    model = None;
                    loaded_path = None;
                    let config = TtsConfig::new(ModelType::Kokoro)
                        .with_model_path(request.model_path.to_string_lossy().into_owned());
                    match load_model(config) {
                        Ok(loaded) => {
                            loaded_path = Some(request.model_path.clone());
                            model = Some(loaded);
                        }
                        Err(error) => {
                            let _ = result_tx.send(RenderResult::Error {
                                generation: request.generation,
                                message: format!(
                                    "Kokoro model could not be loaded from {}: {error}",
                                    request.model_path.display()
                                ),
                            });
                            continue;
                        }
                    }
                }

                let Some(model) = model.as_ref() else {
                    continue;
                };
                let speech_text = separate_embedded_numbers(&request.text);
                let synthesis = SynthesisRequest::new(speech_text)
                    .with_language(request.language)
                    .with_voice(request.voice)
                    .with_speed(request.speed as f64);

                let mut samples = Vec::new();
                let mut sample_rate = model.sample_rate();
                let result = model.synthesize_stream(&synthesis, &mut |chunk| {
                    if chunk.sample_rate > 0 {
                        sample_rate = chunk.sample_rate;
                    }
                    samples.extend_from_slice(&chunk.samples);
                    Ok(())
                });

                let response = match result {
                    Ok(()) if !samples.is_empty() => RenderResult::Ready {
                        generation: request.generation,
                        sample_rate,
                        samples,
                    },
                    Ok(()) => RenderResult::Error {
                        generation: request.generation,
                        message: "Kokoro returned no audio for the announcement.".to_string(),
                    },
                    Err(error) => RenderResult::Error {
                        generation: request.generation,
                        message: format!("Kokoro synthesis failed: {error}"),
                    },
                };
                if result_tx.send(response).is_err() {
                    break;
                }
            }
        });

    (request_tx, result_rx)
}

/// Builds the short DJ sentence from the SID header.
pub fn announcement_text(title: &str, author: &str) -> String {
    let title = limit_words(&clean_header(title), MAX_TITLE_WORDS);
    let author = limit_words(&clean_header(author), MAX_AUTHOR_WORDS);

    let core = match (title.is_empty(), author.is_empty()) {
        (true, true) => return String::new(),
        (false, true) => pick(ANNOUNCE_TITLE_ONLY).replace("{title}", &title),
        (true, false) => pick(ANNOUNCE_AUTHOR_ONLY).replace("{author}", &author),
        (false, false) => pick(ANNOUNCE_BOTH)
            .replace("{title}", &title)
            .replace("{author}", &author),
    };

    // Rastgele olarak ya başa ya sona bir DJ cümlesi eklenir.
    if random_u64() % 2 == 0 {
        format!("{} {core}", pick(PREFIXES))
    } else {
        format!("{core} {}", pick(SUFFIXES))
    }
}

/// Collapses whitespace and drops control characters from PSID header fields.
fn clean_header(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_space = false;
    for ch in value.chars() {
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if !out.is_empty() && !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

fn separate_embedded_numbers(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());

    for (index, &ch) in chars.iter().enumerate() {
        if index > 0 {
            let previous = chars[index - 1];
            let ordinal_suffix = previous.is_numeric()
                && matches!(
                    chars.get(index..),
                    Some(['s' | 'S', 't' | 'T', ..])
                        | Some(['n' | 'N', 'd' | 'D', ..])
                        | Some(['r' | 'R', 'd' | 'D', ..])
                        | Some(['t' | 'T', 'h' | 'H', ..])
                )
                && chars
                    .get(index + 2)
                    .is_none_or(|next| !next.is_alphabetic());
            if !ordinal_suffix
                && (previous.is_alphabetic() && ch.is_numeric()
                    || previous.is_numeric() && ch.is_alphabetic())
                && !output.ends_with(' ')
            {
                output.push(' ');
            }
        }
        output.push(ch);
    }

    output
}

/// Resamples mono PCM with linear interpolation.
fn resample_linear(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if input.is_empty() {
        return Vec::new();
    }
    if from == 0 || to == 0 || from == to {
        return input.to_vec();
    }

    let ratio = from as f64 / to as f64;
    let output_len = ((input.len() as f64) / ratio).round() as usize;
    let mut output = Vec::with_capacity(output_len.max(1));
    for index in 0..output_len {
        let source = index as f64 * ratio;
        let base = source.floor() as usize;
        let fraction = (source - base as f64) as f32;
        let a = input[base.min(input.len() - 1)];
        let b = input[(base + 1).min(input.len() - 1)];
        output.push(a + (b - a) * fraction);
    }
    output
}

/// State of the Kokoro model download shown in the Settings dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelDownloadProgress {
    /// No download is active and no result is waiting to be acknowledged.
    Idle,
    /// Files are being fetched from the Hugging Face repository.
    Running {
        done_files: usize,
        total_files: usize,
        current_file: String,
        current_url: String,
        failed: usize,
        bytes_done: u64,
        bytes_total: Option<u64>,
    },
    /// The download ended; the dialog stays open until acknowledged.
    Finished { total_files: usize, failed: usize },
    /// The download could not start or the repository listing failed.
    Error(String),
}

/// One file in the Hugging Face tree, with the size advertised by the API.
struct ModelFile {
    path: String,
    size: Option<u64>,
}

/// Human-readable size for the download dialog.
pub fn format_download_bytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

#[derive(Deserialize)]
struct HfTreeEntry {
    path: String,
    #[serde(rename = "type")]
    kind: String,
    size: Option<u64>,
}

/// Appends a repository path to one of the Hugging Face base URLs.
fn model_url(base: &str, path: &str) -> Result<String, String> {
    if !base.starts_with("http://") && !base.starts_with("https://") {
        return Err(format!("Invalid model URL: {base}"));
    }
    let mut url = base.trim_end_matches('/').to_string();
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        url.push('/');
        url.push_str(segment);
    }
    Ok(url)
}

/// Reads a Hugging Face tree listing as JSON.
fn list_model_dir(agent: &ureq::Agent, subpath: &str) -> Result<Vec<HfTreeEntry>, String> {
    let url = model_url(MODEL_API_BASE, subpath)?;
    let response = agent
        .get(&url)
        .call()
        .map_err(|error| format!("Could not list {MODEL_REPO}: {error}"))?;
    serde_json::from_reader(response.into_body().into_reader())
        .map_err(|error| format!("Could not parse the Hugging Face listing: {error}"))
}

/// Recursively collects every file of the model repository.
fn collect_model_files(
    agent: &ureq::Agent,
    subpath: &str,
    files: &mut Vec<ModelFile>,
) -> Result<(), String> {
    for item in list_model_dir(agent, subpath)? {
        match item.kind.as_str() {
            "directory" => collect_model_files(agent, &item.path, files)?,
            "file" => files.push(ModelFile {
                path: item.path,
                size: item.size,
            }),
            _ => {}
        }
    }
    Ok(())
}

/// Maps a repository path onto `root` without allowing traversal outside it.
fn safe_download_path(root: &Path, repo_path: &str) -> Result<PathBuf, String> {
    let mut path = root.to_path_buf();
    for component in Path::new(repo_path).components() {
        match component {
            Component::Normal(part) => path.push(part),
            _ => return Err(format!("Refusing unsafe model path: {repo_path}")),
        }
    }
    Ok(path)
}

/// Downloads one file to a `.part` temporary file and then renames it.
///
/// Returns `true` when an already complete local copy was skipped. Progress is
/// reported at most once per percent (or per MB when the size is unknown).
fn download_model_file(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    mut report: impl FnMut(u64, Option<u64>),
) -> Result<bool, String> {
    if let (Some(expected), Ok(meta)) = (expected_size, fs::metadata(dest))
        && meta.len() == expected
    {
        report(expected, Some(expected));
        return Ok(true);
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    }

    let response = agent
        .get(url)
        .call()
        .map_err(|error| format!("Download request failed: {error}"))?;
    let total = expected_size.or_else(|| {
        response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
    });
    let mut reader = response.into_body().into_reader();
    let tmp = PathBuf::from(format!("{}.part", dest.display()));

    let result = (|| -> Result<u64, String> {
        let mut file = File::create(&tmp)
            .map_err(|error| format!("Could not create {}: {error}", tmp.display()))?;
        let mut buffer = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        let mut last_step: Option<u64> = None;
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| format!("Could not read the download: {error}"))?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])
                .map_err(|error| format!("Could not write {}: {error}", tmp.display()))?;
            done += read as u64;
            let step = match total {
                Some(size) if size > 0 => done.saturating_mul(100) / size,
                _ => done / 1_048_576,
            };
            if Some(step) != last_step {
                last_step = Some(step);
                report(done, total);
            }
        }
        file.flush()
            .map_err(|error| format!("Could not flush {}: {error}", tmp.display()))?;
        Ok(done)
    })();

    let done = match result {
        Ok(done) => done,
        Err(error) => {
            let _ = fs::remove_file(&tmp);
            return Err(error);
        }
    };
    fs::rename(&tmp, dest)
        .map_err(|error| format!("Could not save {}: {error}", dest.display()))?;
    report(done, total);
    Ok(false)
}

/// Checks that the selected folder exists and can be written to.
///
/// A tiny uniquely named probe file is created and removed; this catches a
/// missing or read-only folder before a download is started.
pub fn validate_model_folder(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(format!(
            "The selected model folder does not exist: {}",
            path.display()
        ));
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let probe = path.join(format!(
        ".sidcraft-write-test-{}-{nonce}",
        std::process::id()
    ));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(error) => Err(format!(
            "The selected model folder is not writable: {} ({error})",
            path.display()
        )),
    }
}

/// Downloads the whole Kokoro-82M repository into the selected model folder.
///
/// This is called from a worker thread; every file and byte-progress change is
/// delivered through `report` so the Settings dialog can show a live bar. A
/// missing or unwritable destination is rejected before any request is made.
pub fn download_model_folder(
    dest: &Path,
    mut report: impl FnMut(ModelDownloadProgress),
) -> Result<(), String> {
    validate_model_folder(dest)?;

    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .user_agent(concat!("SidCraft/", env!("CARGO_PKG_VERSION")))
            .build(),
    );

    let mut files = Vec::new();
    collect_model_files(&agent, "", &mut files)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let total_files = files.len();
    report(ModelDownloadProgress::Running {
        done_files: 0,
        total_files,
        current_file: String::new(),
        current_url: MODEL_SOURCE_URL.to_string(),
        failed: 0,
        bytes_done: 0,
        bytes_total: None,
    });

    let mut failed = 0usize;
    for (index, file) in files.iter().enumerate() {
        let url = model_url(MODEL_RESOLVE_BASE, &file.path)?;
        report(ModelDownloadProgress::Running {
            done_files: index,
            total_files,
            current_file: file.path.clone(),
            current_url: url.clone(),
            failed,
            bytes_done: 0,
            bytes_total: file.size,
        });

        let destination = safe_download_path(dest, &file.path)?;
        let path = file.path.clone();
        let source = url.clone();
        let size = file.size;
        let mut last_step: Option<u64> = None;
        let result = download_model_file(
            &agent,
            &url,
            &destination,
            file.size,
            |bytes_done, total| {
                let step = match total {
                    Some(bytes) if bytes > 0 => bytes_done.saturating_mul(100) / bytes,
                    _ => bytes_done / 1_048_576,
                };
                if Some(step) != last_step {
                    last_step = Some(step);
                    report(ModelDownloadProgress::Running {
                        done_files: index,
                        total_files,
                        current_file: path.clone(),
                        current_url: source.clone(),
                        failed,
                        bytes_done,
                        bytes_total: total,
                    });
                }
            },
        );

        if let Err(_error) = result {
            failed += 1;
            report(ModelDownloadProgress::Running {
                done_files: index + 1,
                total_files,
                current_file: path,
                current_url: source,
                failed,
                bytes_done: 0,
                bytes_total: size,
            });
            // eprintln!("Kokoro download failed for {}: {_error}", file.path);
        } else {
            report(ModelDownloadProgress::Running {
                done_files: index + 1,
                total_files,
                current_file: path,
                current_url: source,
                failed,
                bytes_done: size.unwrap_or(0),
                bytes_total: size,
            });
        }
    }

    report(ModelDownloadProgress::Finished {
        total_files,
        failed,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_controller() -> DjController {
        DjController::new(
            48_000,
            true,
            None,
            DEFAULT_VOICE.to_string(),
            DEFAULT_SPEED,
            DEFAULT_MUSIC_VOLUME_DURING_TALK,
            DEFAULT_LANGUAGE.to_string(),
        )
    }

    #[test]
    fn announcement_uses_title_and_author() {
        let text = announcement_text("Wizball", "Martin Galway");
        assert!(text.contains("Wizball"), "{text}");
        assert!(text.contains("Martin Galway"), "{text}");
        assert!(text.ends_with('.') || text.ends_with('!'), "{text}");
    }

    #[test]
    fn announcement_handles_missing_fields() {
        let author_only = announcement_text("", "Rob Hubbard");
        assert!(author_only.contains("Rob Hubbard"), "{author_only}");

        let title_only = announcement_text("Sanxion", "");
        assert!(title_only.contains("Sanxion"), "{title_only}");

        assert_eq!(announcement_text("  ", "  "), "");
    }

    #[test]
    fn header_whitespace_is_collapsed() {
        assert_eq!(clean_header("  Delta \t  tune\n"), "Delta tune");
    }

    #[test]
    fn tts_separates_numbers_embedded_in_track_names() {
        assert_eq!(
            separate_embedded_numbers("Lektion1 by Fredrik Zetterlund"),
            "Lektion 1 by Fredrik Zetterlund"
        );
        assert_eq!(separate_embedded_numbers("R2D2"), "R 2 D 2");
        assert_eq!(separate_embedded_numbers("1st"), "1st");
        assert_eq!(separate_embedded_numbers("1988"), "1988");
    }

    #[test]
    fn tonight_window_is_18_to_23() {
        for hour in 0..18 {
            assert!(!is_tonight_hour(hour), "hour {hour} should not be tonight");
        }
        for hour in 18..24 {
            assert!(is_tonight_hour(hour), "hour {hour} should be tonight");
        }
    }

    #[test]
    fn tonight_phrases_are_detected() {
        assert!(contains_tonight("On the speakers tonight, {title}."));
        assert!(contains_tonight("We're keeping the eighties alive tonight."));
        assert!(!contains_tonight("Coming up next, {title}."));
    }

    #[test]
    fn resampling_preserves_duration() {
        let input = vec![0.0; 24_000];
        let output = resample_linear(&input, 24_000, 48_000);
        assert_eq!(output.len(), 48_000);
    }

    #[test]
    fn mixer_ducks_music_and_adds_voice() {
        let mut mixer = DjMixer::new();
        mixer.start(vec![0.5, 0.5, 0.5, 0.5]);
        let mut buffer = [1.0f32, 1.0, 1.0, 1.0];
        mixer.mix(&mut buffer, false);
        for sample in buffer {
            assert!((sample - (DEFAULT_MUSIC_VOLUME_DURING_TALK + 0.5 * VOICE_GAIN)).abs() < 1e-5);
        }
        assert!(!mixer.is_speaking());
    }

    #[test]
    fn mixer_honours_configured_ducking_level() {
        let mut mixer = DjMixer::new();
        mixer.set_music_volume(0.2);
        mixer.start(vec![0.0]);
        let mut buffer = [1.0f32];
        mixer.mix(&mut buffer, false);
        assert!((buffer[0] - 0.2).abs() < 1e-5);
    }

    #[test]
    fn paused_mixer_does_not_advance() {
        let mut mixer = DjMixer::new();
        mixer.start(vec![0.5, 0.5]);
        let mut buffer = [1.0f32, 1.0];
        mixer.mix(&mut buffer, true);
        assert!(mixer.is_speaking());
        assert_eq!(buffer, [1.0, 1.0]);
    }

    #[test]
    fn ready_clip_waits_for_active_playback() {
        let mut dj = test_controller();
        dj.pending = Some(PendingAnnouncement {
            generation: 1,
            clip: Some(vec![0.5; 4]),
            preview: false,
        });

        dj.poll(false);
        assert!(dj.pending.is_some());
        assert!(!dj.mixer().lock().unwrap().is_speaking());

        dj.poll(true);
        assert!(dj.pending.is_none());
        assert!(dj.mixer().lock().unwrap().is_speaking());
    }

    #[test]
    fn voice_preview_plays_while_paused() {
        let mut dj = test_controller();
        dj.pending = Some(PendingAnnouncement {
            generation: 1,
            clip: Some(vec![0.5; 4]),
            preview: true,
        });

        dj.poll(false);
        assert!(dj.pending.is_none());
        assert!(dj.mixer().lock().unwrap().is_speaking());

        let mixer = dj.mixer();
        let mut mixer = mixer.lock().unwrap();
        let mut buffer = [1.0f32; 4];
        mixer.mix(&mut buffer, true);
        assert!(buffer.iter().all(|sample| *sample > 0.0));
    }

    #[test]
    fn voice_test_works_without_dj_enabled_and_keeps_last_announce() {
        let mut dj = test_controller();
        dj.set_enabled(false);
        dj.test_voice();
        assert!(
            dj.last_error()
                .is_some_and(|error| error.contains("model folder"))
        );

        dj.set_model_path(Some(std::env::temp_dir().join("sidcraft-dj-voice-test")));
        dj.set_enabled(true);
        dj.announce("Delta", "Martin Galway", Duration::from_secs(31));
        let announced = dj.last_announce().unwrap().to_string();

        dj.set_enabled(false);
        dj.test_voice();
        let pending = dj.pending.as_ref().expect("voice test is queued");
        assert!(pending.preview);
        assert_eq!(dj.last_announce(), Some(announced.as_str()));
    }

    #[test]
    fn model_urls_keep_repository_paths() {
        let url = model_url(MODEL_RESOLVE_BASE, "voices/am_santa.pt").unwrap();
        assert_eq!(
            url.as_str(),
            "https://huggingface.co/hexgrad/Kokoro-82M/resolve/main/voices/am_santa.pt"
        );
        assert_eq!(format_download_bytes(1_048_576), "1.0 MB");
    }

    #[test]
    fn model_download_paths_cannot_escape_the_selected_folder() {
        let root = Path::new("C:/Kokoro-82M");
        assert_eq!(
            safe_download_path(root, "voices/am_santa.pt").unwrap(),
            root.join("voices").join("am_santa.pt")
        );
        assert!(safe_download_path(root, "../escape.pt").is_err());
        assert!(safe_download_path(root, "/absolute.pt").is_err());
    }

    #[test]
    fn short_tracks_are_not_announced() {
        let mut dj = test_controller();
        dj.announce("Short", "Someone", Duration::from_secs(29));
        assert!(dj.pending.is_none());
        assert!(!dj.mixer().lock().unwrap().is_speaking());
    }

    #[test]
    fn long_track_announcement_is_queued_immediately() {
        let mut dj = test_controller();
        dj.set_model_path(Some(
            std::env::temp_dir().join("sidcraft-dj-immediate-test"),
        ));
        dj.announce("Delta", "Martin Galway", Duration::from_secs(31));

        let pending = dj.pending.as_ref().expect("long track is announced");
        assert!(pending.clip.is_none());
        assert!(!dj.mixer().lock().unwrap().is_speaking());
    }

    #[test]
    fn last_announce_holds_the_full_sentence_only_when_queued() {
        let mut dj = test_controller();
        dj.announce("Short", "Someone", Duration::from_secs(29));
        assert!(dj.last_announce().is_none());

        dj.set_model_path(Some(
            std::env::temp_dir().join("sidcraft-dj-last-announce-test"),
        ));
        dj.announce("Delta", "Martin Galway", Duration::from_secs(31));

        let text = dj.last_announce().expect("queued announcement").to_string();
        assert!(text.contains("Delta"), "{text}");
        assert!(text.ends_with('.') || text.ends_with('!'), "{text}");
    }

    #[test]
    fn writable_model_folder_is_accepted_without_leaving_a_probe_file() {
        let dir =
            std::env::temp_dir().join(format!("sidcraft-model-folder-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        assert!(validate_model_folder(&dir).is_ok());
        assert!(fs::read_dir(&dir).unwrap().next().is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_rejects_an_invalid_folder_before_reporting_progress() {
        let missing =
            std::env::temp_dir().join(format!("sidcraft-missing-model-{}", std::process::id()));
        let _ = fs::remove_dir_all(&missing);
        let mut events = Vec::new();

        let error = download_model_folder(&missing, |event| events.push(event)).unwrap_err();
        assert!(error.contains("does not exist"), "{error}");
        assert!(events.is_empty());
    }

    #[test]
    fn voice_discovery_uses_known_prefixes() {
        let root = std::env::temp_dir().join(format!("sidcraft-voices-{}", std::process::id()));
        let voices = root.join("voices");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&voices).unwrap();
        for name in [
            "af_sarah.pt",
            "jm_kumo.pt",
            "bf_emma.pt",
            "bm_george.pt",
            "af_bella.pth",
            "zz_unknown.pt",
        ] {
            fs::write(voices.join(name), b"").unwrap();
        }

        assert_eq!(
            discover_voices(&root),
            vec![
                "af_sarah".to_string(),
                "bf_emma".to_string(),
                "bm_george".to_string(),
                "jm_kumo".to_string(),
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }
}

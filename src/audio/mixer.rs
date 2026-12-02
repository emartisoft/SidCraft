// SPDX-License-Identifier: GPL-3.0-only

//! Audio mixer broadcaster.
//!
//! Captures mixed `f32` samples from the `cpal` audio callback, converts them
//! to 44100 Hz stereo 16-bit signed little-endian PCM (`Bytes`), and publishes
//! each block to a `tokio::sync::broadcast` channel without blocking the audio
//! thread.

use bytes::{BufMut, Bytes, BytesMut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::broadcast;

/// Target stream sample rate required by `/stream` and `/pcm`.
pub const STREAM_SAMPLE_RATE: u32 = 44_100;
/// Stereo channels.
pub const STREAM_CHANNELS: u16 = 2;
/// Broadcast ring buffer capacity (~64 audio blocks).
pub const BROADCAST_CAPACITY: usize = 64;

/// Shared handle used by the stream server to subscribe to PCM blocks and track
/// active listener count.
#[derive(Clone)]
pub struct AudioBroadcast {
    tx: broadcast::Sender<Bytes>,
    listeners: Arc<AtomicUsize>,
}

impl AudioBroadcast {
    /// Creates a new broadcast channel without binding a sample rate yet.
    pub fn channel() -> Self {
        let (tx, _rx) = broadcast::channel(BROADCAST_CAPACITY);
        let listeners = Arc::new(AtomicUsize::new(0));
        Self { tx, listeners }
    }

    /// Creates a `PcmMixer` for the given `cpal` device sample rate.
    pub fn create_mixer(&self, source_sample_rate: u32) -> PcmMixer {
        PcmMixer::new(source_sample_rate, self.tx.clone())
    }

    /// Creates a new broadcast channel and returns `(AudioBroadcast, PcmMixer)`.
    pub fn new(source_sample_rate: u32) -> (Self, PcmMixer) {
        let broadcast = Self::channel();
        let mixer = broadcast.create_mixer(source_sample_rate);
        (broadcast, mixer)
    }

    /// Subscribes to live `i16` stereo PCM blocks.
    pub fn subscribe(&self) -> broadcast::Receiver<Bytes> {
        self.tx.subscribe()
    }

    /// Returns the shared active listener counter.
    pub fn listeners(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.listeners)
    }

    /// Current number of active stream listeners.
    pub fn listener_count(&self) -> usize {
        self.listeners.load(Ordering::Relaxed)
    }
}

/// Owned by the `cpal` audio callback. Converts mixed mono `f32` audio into
/// 44100 Hz stereo `i16` little-endian `Bytes` and sends it non-blockingly.
pub struct PcmMixer {
    source_sample_rate: u32,
    tx: broadcast::Sender<Bytes>,
    phase: f64,
    prev_sample: f32,
}

impl PcmMixer {
    fn new(source_sample_rate: u32, tx: broadcast::Sender<Bytes>) -> Self {
        Self {
            source_sample_rate: source_sample_rate.max(1),
            tx,
            phase: 0.0,
            prev_sample: 0.0,
        }
    }

    /// Converts the mixed mono `f32` buffer to 44100 Hz stereo `i16` LE PCM
    /// and broadcasts it. Never blocks.
    pub fn push_mono(&mut self, mono: &[f32]) {
        if mono.is_empty() {
            return;
        }

        // Fast skip when nobody is listening, while keeping resampler state
        // consistent if a client connects mid-track.
        if self.tx.receiver_count() == 0 {
            self.prev_sample = *mono.last().unwrap_or(&0.0);
            self.phase = 0.0;
            return;
        }

        let bytes = if self.source_sample_rate == STREAM_SAMPLE_RATE {
            encode_stereo_i16_direct(mono)
        } else {
            self.encode_stereo_i16_resampled(mono)
        };

        if !bytes.is_empty() {
            // `broadcast::Sender::send` never blocks; slow receivers lag instead.
            let _ = self.tx.send(bytes);
        }
    }

    fn encode_stereo_i16_resampled(&mut self, mono: &[f32]) -> Bytes {
        let ratio = self.source_sample_rate as f64 / STREAM_SAMPLE_RATE as f64;
        let est_frames = ((mono.len() as f64) / ratio).ceil() as usize + 2;
        let mut buf = BytesMut::with_capacity(est_frames * 4);

        let len = mono.len() as f64;
        while self.phase < len {
            let idx = self.phase.floor() as isize;
            let frac = (self.phase - idx as f64) as f32;
            let s0 = if idx < 0 {
                self.prev_sample
            } else {
                mono[idx as usize]
            };
            let s1 = if idx + 1 < mono.len() as isize {
                mono[(idx + 1) as usize]
            } else {
                mono[mono.len() - 1]
            };
            let interp = s0 + (s1 - s0) * frac;
            let pcm = f32_to_i16(interp);
            let le = pcm.to_le_bytes();
            buf.put_slice(&le);
            buf.put_slice(&le);
            self.phase += ratio;
        }

        self.phase -= len;
        self.prev_sample = mono[mono.len() - 1];
        buf.freeze()
    }
}

#[inline]
fn encode_stereo_i16_direct(mono: &[f32]) -> Bytes {
    let mut buf = BytesMut::with_capacity(mono.len() * 4);
    for &sample in mono {
        let pcm = f32_to_i16(sample);
        let le = pcm.to_le_bytes();
        buf.put_slice(&le);
        buf.put_slice(&le);
    }
    buf.freeze()
}

/// Clamps `f32` audio in `[-1.0, 1.0]` and converts to `i16`.
#[inline]
pub fn f32_to_i16(sample: f32) -> i16 {
    if sample.is_nan() {
        return 0;
    }
    let clamped = sample.clamp(-1.0, 1.0);
    (clamped * i16::MAX as f32).round() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f32_to_i16_clamps_overflow_and_nan() {
        assert_eq!(f32_to_i16(0.0), 0);
        assert_eq!(f32_to_i16(1.0), i16::MAX);
        assert_eq!(f32_to_i16(2.5), i16::MAX);
        assert_eq!(f32_to_i16(-1.0), -i16::MAX);
        assert_eq!(f32_to_i16(-3.0), -i16::MAX);
        assert_eq!(f32_to_i16(f32::NAN), 0);
    }

    #[test]
    fn mixer_broadcasts_stereo_s16le_bytes() {
        let (broadcast, mut mixer) = AudioBroadcast::new(44_100);
        let mut rx = broadcast.subscribe();

        mixer.push_mono(&[0.0, 0.5, -0.5]);
        let bytes = rx.try_recv().expect("expected pcm block");
        // 3 mono frames -> 3 stereo frames -> 12 bytes
        assert_eq!(bytes.len(), 12);
    }

    #[test]
    fn mixer_resamples_48k_to_44100() {
        let (broadcast, mut mixer) = AudioBroadcast::new(48_000);
        let mut rx = broadcast.subscribe();

        let input = vec![0.25f32; 480];
        mixer.push_mono(&input);
        let bytes = rx.try_recv().expect("expected resampled block");
        let frames = bytes.len() / 4;
        // 480 samples at 48kHz = 10ms -> ~441 frames at 44.1kHz
        assert!((440..=442).contains(&frames), "got {frames} frames");
    }
}

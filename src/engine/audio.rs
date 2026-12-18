// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Mikael Lund

//! Audio output via cpal. The default device's preferred sample rate and
//! channel layout are used so the player's resampler matches the device exactly.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SampleRate, SizedSample, Stream, StreamConfig};
use std::error::Error;
use std::sync::{Arc, Mutex};

pub type SharedAudioFill = Arc<Mutex<Box<dyn FnMut(&mut [f32], &mut [f32]) + Send>>>;

/// Configuration probed from the default output device, used to construct
/// the player at the right sample rate before the audio stream is started.
pub struct AudioOutput {
    device: cpal::Device,
    device_id: String,
    config: StreamConfig,
    sample_format: SampleFormat,
    /// Device-native sample rate; pass to `Player::new`.
    pub sample_rate: u32,
}

impl AudioOutput {
    /// Probes the system default output device.
    pub fn probe() -> Result<Self, Box<dyn Error>> {
        Self::probe_with_sample_rate(None)
    }

    /// Probes the system default output device while preserving the player's sample rate.
    pub fn probe_at(sample_rate: u32) -> Result<Self, Box<dyn Error>> {
        Self::probe_with_sample_rate(Some(sample_rate))
    }

    /// Returns the ID of the current system default output device.
    pub fn default_device_id() -> Result<String, Box<dyn Error>> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("no default audio output device")?;
        Ok(device.id()?.to_string())
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    fn probe_with_sample_rate(sample_rate: Option<u32>) -> Result<Self, Box<dyn Error>> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("no default audio output device")?;
        let supported = if let Some(sample_rate) = sample_rate {
            device
                .supported_output_configs()?
                .filter(|config| {
                    config.min_sample_rate() <= sample_rate
                        && config.max_sample_rate() >= sample_rate
                })
                .max_by_key(|config| {
                    (
                        config.sample_format() == SampleFormat::F32,
                        config.channels() == 2,
                    )
                })
                .ok_or_else(|| format!("default output device does not support {sample_rate} Hz"))?
                .with_sample_rate(sample_rate)
        } else {
            device.default_output_config()?
        };
        let device_id = device.id()?.to_string();
        let sample_rate: SampleRate = supported.sample_rate();
        let config = StreamConfig {
            channels: supported.channels(),
            sample_rate,
            // Default lets the platform pick a buffer size it actually supports
            // (CoreAudio in particular dislikes Fixed sizes).
            buffer_size: cpal::BufferSize::Default,
        };
        Ok(Self {
            device,
            device_id,
            config,
            sample_format: supported.sample_format(),
            sample_rate,
        })
    }

    /// Starts the audio stream. The callback fills a stereo `f32` pair; the
    /// samples are written to the device's channel layout (mono devices get
    /// the average of both channels).
    pub fn start<F>(self, fill: F) -> Result<Stream, Box<dyn Error>>
    where
        F: FnMut(&mut [f32], &mut [f32]) + Send + 'static,
    {
        let stream = match self.sample_format {
            SampleFormat::F32 => build_stream::<f32, _>(&self.device, &self.config, fill)?,
            SampleFormat::I16 => build_stream::<i16, _>(&self.device, &self.config, fill)?,
            SampleFormat::U16 => build_stream::<u16, _>(&self.device, &self.config, fill)?,
            other => return Err(format!("unsupported audio sample format: {other:?}").into()),
        };
        stream.play()?;
        Ok(stream)
    }

    pub fn start_shared(self, fill: SharedAudioFill) -> Result<Stream, Box<dyn Error>> {
        self.start(move |left, right| {
            let mut fill = fill.lock().unwrap_or_else(|error| error.into_inner());
            fill(left, right);
        })
    }
}

fn build_stream<T, F>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut fill: F,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
    F: FnMut(&mut [f32], &mut [f32]) + Send + 'static,
{
    let channels = config.channels as usize;
    let mut left = Vec::<f32>::new();
    let mut right = Vec::<f32>::new();
    device.build_output_stream(
        config,
        move |output: &mut [T], _: &cpal::OutputCallbackInfo| {
            let frames = output.len() / channels;
            left.resize(frames, 0.0);
            right.resize(frames, 0.0);
            fill(&mut left, &mut right);
            if channels == 2 {
                for (frame_idx, frame) in output.chunks_exact_mut(2).enumerate() {
                    frame[0] = T::from_sample(left[frame_idx]);
                    frame[1] = T::from_sample(right[frame_idx]);
                }
            } else {
                for (frame_idx, frame) in output.chunks_mut(channels).enumerate() {
                    let l = left[frame_idx];
                    let r = right[frame_idx];
                    for (channel, sample) in frame.iter_mut().enumerate() {
                        let value = match channel {
                            0 => l,
                            1 => r,
                            _ => (l + r) * 0.5,
                        };
                        *sample = T::from_sample(value);
                    }
                }
            }
        },
        |_err| {
            // eprintln!("audio stream error: {_err}");
        },
        None,
    )
}

//! Audio spectrum for audio-reactive wallpapers.
//!
//! The engine gives wallpapers the spectrum of the sound the computer plays, in 16, 32 or 64
//! bands per channel, values about 0 to 1 (shader uniforms `g_AudioSpectrum16Left` …, script
//! `engine.registerAudioBuffers`). Here: the system sound is captured (PipeWire/PulseAudio
//! monitor of the default output, or a file for tests), the latest 2048 samples are analysed
//! with a Hann window and an FFT, bands are log-spaced from 30 Hz to 16 kHz, each band's level is
//! its peak amplitude (1 = a full-scale sine), then smoothed (fast rise, slower fall).
//!
//! The engine's exact band layout is not reproduced yet. The scale is: wallpapers' own scripts
//! expect small values (a bass band about 0.15, the 16 bands adding up to more than 1 while music
//! plays, exactly 0 in silence), which linear amplitude gives on real music; decibels mapped to
//! 0..1 kept every band near 1 and pushed audio-driven sizes to their maximum.

pub mod output;

use rustfft::{num_complex::Complex32, FftPlanner};
use std::collections::VecDeque;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

pub const RATE: u32 = 44_100;
const WINDOW: usize = 2048;
const LOW_HZ: f32 = 30.0;
const HIGH_HZ: f32 = 16_000.0;
/// Levels under this (about -60 dB) count as silence: exactly 0, as scripts test `!!sum`.
const GATE: f32 = 0.001;
/// Time for a band to fall halfway back.
const RELEASE_HALF_LIFE: f32 = 0.08;

/// Spectrum of one moment, per channel, in the three resolutions the engine offers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bands {
    pub left: [Vec<f32>; 3],
    pub right: [Vec<f32>; 3],
}

impl Bands {
    pub const RESOLUTIONS: [usize; 3] = [16, 32, 64];

    pub fn silent() -> Self {
        let z = || Self::RESOLUTIONS.map(|n| vec![0.0; n]);
        Self { left: z(), right: z() }
    }

    fn index(resolution: usize) -> Option<usize> {
        Self::RESOLUTIONS.iter().position(|&r| r == resolution)
    }

    pub fn left(&self, resolution: usize) -> &[f32] {
        Self::index(resolution).map(|i| self.left[i].as_slice()).unwrap_or(&[])
    }

    pub fn right(&self, resolution: usize) -> &[f32] {
        Self::index(resolution).map(|i| self.right[i].as_slice()).unwrap_or(&[])
    }

    /// Shader uniforms: `g_AudioSpectrum{16,32,64}{Left,Right}`.
    pub fn uniforms(&self) -> Vec<(String, Vec<f32>)> {
        let mut out = Vec::new();
        for (i, n) in Self::RESOLUTIONS.iter().enumerate() {
            out.push((format!("g_AudioSpectrum{n}Left"), self.left[i].clone()));
            out.push((format!("g_AudioSpectrum{n}Right"), self.right[i].clone()));
        }
        out
    }
}

/// Turns stereo samples into smoothed bands.
pub struct Analyzer {
    /// Latest samples per channel.
    history: [VecDeque<f32>; 2],
    window: Vec<f32>,
    fft: Arc<dyn rustfft::Fft<f32>>,
    /// FFT bin ranges of the 64 bands (lower resolutions merge them).
    edges: Vec<(usize, usize)>,
    smooth: [Vec<f32>; 2],
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        let window = (0..WINDOW).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (WINDOW - 1) as f32).cos()).collect();
        let fft = FftPlanner::new().plan_fft_forward(WINDOW);
        let bin_hz = RATE as f32 / WINDOW as f32;
        let n = 64;
        let mut edges = Vec::with_capacity(n);
        let mut last = 0usize;
        for b in 0..n {
            let f0 = LOW_HZ * (HIGH_HZ / LOW_HZ).powf(b as f32 / n as f32);
            let f1 = LOW_HZ * (HIGH_HZ / LOW_HZ).powf((b + 1) as f32 / n as f32);
            // At least one bin per band, never going back.
            let lo = ((f0 / bin_hz).floor() as usize).max(last).max(1);
            let hi = ((f1 / bin_hz).ceil() as usize).max(lo + 1).min(WINDOW / 2);
            edges.push((lo, hi));
            last = lo;
        }
        Self { history: [VecDeque::with_capacity(WINDOW * 2), VecDeque::with_capacity(WINDOW * 2)], window, fft, edges, smooth: [vec![0.0; n], vec![0.0; n]] }
    }

    /// Adds interleaved stereo samples (left, right, left, …).
    pub fn push(&mut self, interleaved: &[f32]) {
        for frame in interleaved.as_chunks::<2>().0 {
            for (c, h) in self.history.iter_mut().enumerate() {
                h.push_back(frame[c]);
                if h.len() > WINDOW {
                    h.pop_front();
                }
            }
        }
    }

    /// Bands now, smoothed over the `dt` seconds since the last call.
    pub fn bands(&mut self, dt: f32) -> Bands {
        let fall = 0.5f32.powf(dt.max(0.0) / RELEASE_HALF_LIFE);
        let mut out = Bands::silent();
        for c in 0..2 {
            let h = &self.history[c];
            let mut buf: Vec<Complex32> = (0..WINDOW)
                .map(|i| {
                    let s = if h.len() == WINDOW { h[i] } else { i.checked_sub(WINDOW - h.len()).map_or(0.0, |j| h[j]) };
                    Complex32::new(s * self.window[i], 0.0)
                })
                .collect();
            self.fft.process(&mut buf);
            // Amplitude of a full-scale sine with a Hann window: WINDOW / 4.
            let full = WINDOW as f32 / 4.0;
            for (b, &(lo, hi)) in self.edges.iter().enumerate() {
                let peak = buf[lo..hi].iter().map(|z| z.norm()).fold(0.0f32, f32::max) / full;
                let level = if peak < GATE { 0.0 } else { peak.min(1.0) };
                let s = &mut self.smooth[c][b];
                *s = if level > *s { level } else { level.max(*s * fall) };
                if *s < GATE {
                    *s = 0.0;
                }
            }
            let side = if c == 0 { &mut out.left } else { &mut out.right };
            side[2].copy_from_slice(&self.smooth[c]);
            for (i, n) in [(0usize, 16usize), (1, 32)] {
                let k = 64 / n;
                for (j, v) in side[i].iter_mut().enumerate() {
                    *v = self.smooth[c][j * k..(j + 1) * k].iter().copied().fold(0.0, f32::max);
                }
            }
        }
        out
    }
}

/// Sound the computer plays, captured continuously (monitor of the default output).
pub struct Capture {
    child: Child,
    samples: Arc<Mutex<Vec<f32>>>,
}

impl Capture {
    /// Starts `parec` on the default output's monitor (PipeWire or PulseAudio).
    pub fn system() -> Result<Self, String> {
        let child = Command::new("parec")
            .args(["-d", "@DEFAULT_MONITOR@", "--format=float32le", "--channels=2", "--raw", "--latency-msec=20"])
            .arg(format!("--rate={RATE}"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("parec not available: {e}"))?;
        Self::reading(child)
    }

    /// A sound file decoded by ffmpeg at playback speed (tests, recordings).
    pub fn file(path: &std::path::Path) -> Result<Self, String> {
        let child = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-re", "-stream_loop", "-1", "-i"])
            .arg(path)
            .args(["-f", "f32le", "-ac", "2", "-ar", &RATE.to_string(), "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("ffmpeg not available: {e}"))?;
        Self::reading(child)
    }

    fn reading(mut child: Child) -> Result<Self, String> {
        let mut out = child.stdout.take().ok_or("no audio output")?;
        let samples = Arc::new(Mutex::new(Vec::new()));
        let shared = samples.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                let n = match out.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n - n % 4,
                };
                let Ok(mut s) = shared.lock() else { break };
                s.extend(buf[..n].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
                // Never more than a second waiting.
                let excess = s.len().saturating_sub(RATE as usize * 2);
                s.drain(..excess);
            }
        });
        Ok(Self { child, samples })
    }

    /// Samples received since the last call (interleaved stereo).
    pub fn take(&self) -> Vec<f32> {
        self.samples.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Bands of a whole sound file at fixed steps, decoded at once (offline rendering).
pub fn offline(path: &std::path::Path, fps: f32, seconds: f32) -> Result<Vec<Bands>, String> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-t", &seconds.to_string(), "-f", "f32le", "-ac", "2", "-ar", &RATE.to_string(), "-"])
        .output()
        .map_err(|e| format!("ffmpeg not available: {e}"))?;
    let samples: Vec<f32> = out.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let mut a = Analyzer::new();
    let step = (RATE as f32 / fps).round() as usize * 2;
    let frames = (seconds * fps).round().max(1.0) as usize;
    let mut result = Vec::with_capacity(frames);
    for f in 0..frames {
        let (from, to) = ((f * step).min(samples.len()), ((f + 1) * step).min(samples.len()));
        a.push(&samples[from..to]);
        result.push(a.bands(1.0 / fps));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n).flat_map(|i| {
            let s = amp * (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin();
            [s, s * 0.1]
        }).collect()
    }

    #[test]
    fn a_tone_lights_its_band_only() {
        let mut a = Analyzer::new();
        a.push(&sine(1000.0, 0.5, WINDOW));
        let b = a.bands(1.0 / 30.0);
        let left = b.left(64);
        let top = (0..64).max_by(|&i, &j| left[i].total_cmp(&left[j])).unwrap();
        let (lo, hi) = a.edges[top];
        let bin_hz = RATE as f32 / WINDOW as f32;
        assert!((lo as f32 * bin_hz) <= 1000.0 + bin_hz && (hi as f32 * bin_hz) >= 1000.0 - bin_hz, "band {top}");
        assert!((left[top] - 0.5).abs() < 0.1, "a sine of amplitude 0.5 reads about 0.5: {}", left[top]);
        assert!(left[2] < 0.2 && left[63] < 0.2);
        assert!(b.right(64)[top] < left[top]);
        // Lower resolutions keep the peak.
        assert!(b.left(16).iter().copied().fold(0.0, f32::max) >= left[top] - 1e-6);
    }

    #[test]
    fn silence_falls_back_to_zero() {
        let mut a = Analyzer::new();
        a.push(&sine(200.0, 0.8, WINDOW));
        let loud = a.bands(1.0 / 30.0).left(16).iter().copied().fold(0.0, f32::max);
        a.push(&vec![0.0; WINDOW * 2]);
        let one = a.bands(1.0 / 30.0).left(16).iter().copied().fold(0.0, f32::max);
        assert!(one < loud && one > 0.0, "falls gradually: {loud} → {one}");
        for _ in 0..30 {
            a.bands(1.0 / 30.0);
        }
        assert!(a.bands(1.0 / 30.0).left(16).iter().all(|&v| v == 0.0), "silence is exactly 0");
    }
}

//! libwebrtc AEC3 (via `webrtc-audio-processing`, bundled) — macOS software
//! echo cancellation for the single-clock capture path.
//!
//! `Aec3` is a persistent streaming wrapper around a single `Processor`: one
//! instance lives for the duration of a live session, and `process_frame`
//! feeds it fixed 10 ms render(system)+capture(mic) pairs. The reference
//! (non-streaming) implementation lives in `apps/desktop/aec-spike`, which
//! validated the same `EchoCanceller::Full` config against real recordings.

use anyhow::Result;
use webrtc_audio_processing::config::EchoCanceller;
use webrtc_audio_processing::{Config, Processor};

/// Persistent streaming AEC3 for the live capture path. One instance per
/// session; `process_frame` feeds fixed 10 ms render(system)+capture(mic)
/// pairs to the adaptive canceller. Fail-open: never drops the founder's mic.
pub struct Aec3 {
    processor: Processor,
    sub: usize,
    render: Vec<Vec<f32>>,
    capture: Vec<Vec<f32>>,
}

impl Aec3 {
    pub fn new(sample_rate: u32) -> Result<Aec3> {
        let sub = (sample_rate as usize) / 100;
        anyhow::ensure!(sub > 0, "sample_rate too low for 10ms frames");
        let processor = Processor::new(sample_rate)
            .map_err(|e| anyhow::anyhow!("webrtc AudioProcessing init failed: {e:?}"))?;
        processor.set_config(Config {
            echo_canceller: Some(EchoCanceller::Full { stream_delay_ms: None }),
            ..Default::default()
        });
        Ok(Aec3 {
            processor,
            sub,
            render: vec![vec![0.0; sub]],
            capture: vec![vec![0.0; sub]],
        })
    }

    /// Echo-cancel one 10 ms mic frame using the paired system frame as the
    /// far-end reference. On any size mismatch or processor error, returns the
    /// raw mic unchanged (fail-open — founder audio is never dropped).
    pub fn process_frame(&mut self, mic: &[f32], sys: &[f32]) -> Vec<f32> {
        if mic.len() != self.sub || sys.len() != self.sub {
            return mic.to_vec();
        }
        self.render[0].copy_from_slice(sys);
        self.capture[0].copy_from_slice(mic);
        if self.processor.process_render_frame(&mut self.render).is_err()
            || self.processor.process_capture_frame(&mut self.capture).is_err()
        {
            return mic.to_vec();
        }
        self.capture[0].clone()
    }
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() { return 0.0; }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    ((sum / samples.len() as f64).sqrt()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_frame_reduces_synthetic_echo_over_time() {
        let sr = 16_000u32;
        let sub = (sr / 100) as usize; // 160
        let mut aec = Aec3::new(sr).unwrap();
        // Feed 1s of: mic = founder tone + delayed echo of far; far = its own tone.
        let n = sr as usize;
        let far: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
        let founder: Vec<f32> = (0..n).map(|i| 0.2 * (i as f32 * 0.11).sin()).collect();
        let mut mic = founder.clone();
        for i in 40..n { mic[i] += 0.5 * far[i - 40]; }

        let mut cleaned = Vec::with_capacity(n);
        let mut i = 0;
        while i + sub <= n {
            cleaned.extend(aec.process_frame(&mic[i..i + sub], &far[i..i + sub]));
            i += sub;
        }
        // After the adaptive filter converges, the back half should be quieter
        // than the same span of the raw mic.
        let raw_back = crate::audio::aec3::rms(&mic[n / 2..i]);
        let cln_back = crate::audio::aec3::rms(&cleaned[n / 2..]);
        assert!(cln_back < raw_back, "AEC should reduce echo after convergence: {cln_back} !< {raw_back}");
    }

    #[test]
    fn process_frame_fails_open_on_bad_length() {
        let mut aec = Aec3::new(16_000).unwrap();
        let mic = vec![0.1f32; 100]; // not a multiple of 160
        assert_eq!(aec.process_frame(&mic, &vec![0.0; 100]), mic);
    }
}

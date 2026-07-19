//! Echo cancellation behind a single function so the harness/metrics stay
//! testable independent of which AEC binding backs it -- swapping AEC3 impls
//! (sonora <-> webrtc-audio-processing <-> speex) is then a one-file change.
//!
//! Binding: webrtc-audio-processing (`bundled` feature -- compiles libwebrtc's
//! own AudioProcessing module from source via meson/ninja rather than
//! requiring a system-installed libwebrtc-audio-processing-dev). Replaces
//! sonora (pure-Rust AEC3 port), which panics on real audio -- "slice index
//! starts at 13 but ends at 12" -- inside its adaptive filter. This is the
//! mature, battle-tested C++ implementation instead of a young reimplementation.

use webrtc_audio_processing::config::EchoCanceller;
use webrtc_audio_processing::{Config, Processor};

/// Echo-cancel `mic` using `sys` as the far-end reference. Feeds fixed 10 ms
/// mono sub-frames (render then capture) -- the frame size the underlying
/// C++ AudioProcessing module hard-requires (`Processor::num_samples_per_frame`
/// == `sample_rate_hz / 100`; it panics on any other length). The trailing
/// remainder (< one sub-frame, e.g. a Ctrl-C-stopped capture whose length is
/// not a multiple of 160) is passed through unchanged rather than fail-opening
/// the whole signal. Fail-open only on a true channel-length mismatch.
pub fn cancel(mic: &[f32], sys: &[f32], sample_rate: u32, delay_ms: i32) -> Vec<f32> {
    let sub = (sample_rate as usize) / 100; // 10ms
    if mic.len() != sys.len() || sub == 0 {
        return mic.to_vec();
    }

    let processor = Processor::new(sample_rate)
        .expect("webrtc AudioProcessing failed to initialize for the given sample rate");

    // AEC3 ("Full") runs its own internal delay estimation and is inherently
    // delay-agnostic -- unlike the mobile AECM variant, this binding has no
    // separate delay-agnostic toggle for it. `stream_delay_ms` is just a
    // hint fed to that estimator: pass the swept candidate when the caller
    // has one, or None (let AEC3 estimate it from the signal itself) for the
    // negative sentinel.
    let stream_delay_ms = if delay_ms >= 0 { Some(delay_ms as u16) } else { None };
    let config = Config {
        echo_canceller: Some(EchoCanceller::Full { stream_delay_ms }),
        ..Default::default()
    };
    processor.set_config(config);

    // Seed with the raw mic so the trailing remainder (< sub) passes through
    // unchanged; the loop overwrites every full frame.
    let mut out = mic.to_vec();
    // Single-channel (mono) frames: Vec<Vec<f32>> with one inner channel Vec,
    // matching the crate's non-interleaved multichannel frame shape.
    let mut render_frame: Vec<Vec<f32>> = vec![vec![0.0f32; sub]];
    let mut capture_frame: Vec<Vec<f32>> = vec![vec![0.0f32; sub]];
    let mut i = 0;
    while i + sub <= mic.len() {
        render_frame[0].copy_from_slice(&sys[i..i + sub]);
        processor.process_render_frame(&mut render_frame).expect("process_render_frame");

        capture_frame[0].copy_from_slice(&mic[i..i + sub]);
        processor.process_capture_frame(&mut capture_frame).expect("process_capture_frame");

        out[i..i + sub].copy_from_slice(&capture_frame[0]);
        i += sub;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // A synthetic near-end (founder tone) plus an echo of the far-end should,
    // after cancellation with a matched reference, drop closer to the founder
    // tone alone than the uncancelled mic did.
    #[test]
    fn reduces_synthetic_echo() {
        let sr = 16_000u32;
        let n = sr as usize; // 1s
        let far: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
        let founder: Vec<f32> = (0..n).map(|i| 0.2 * (i as f32 * 0.11).sin()).collect();
        // mic = founder + attenuated, delayed echo of far
        let mut mic = founder.clone();
        for i in 40..n {
            mic[i] += 0.5 * far[i - 40];
        }

        let cleaned = cancel(&mic, &far, sr, 0);
        // Residual energy above the founder-only baseline should shrink.
        let before = crate::analysis::rms(&mic);
        let after = crate::analysis::rms(&cleaned);
        assert!(after < before, "AEC should reduce total mic energy: {after} !< {before}");
        assert_eq!(cleaned.len(), mic.len());
    }
}

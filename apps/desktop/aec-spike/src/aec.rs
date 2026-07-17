//! Echo cancellation behind a single function so the harness/metrics stay
//! testable independent of which AEC binding backs it -- swapping AEC3 impls
//! (sonora <-> webrtc-audio-processing <-> speex) is then a one-file change.
//!
//! Binding: sonora (pure-Rust WebRTC AEC3 port), the same crate already
//! proven to compile in `src-tauri/src/audio/aec.rs`. Fixed 10ms sub-framing
//! (render-then-capture) is deliberate: sonora 0.1's adaptive filter has a
//! known off-by-one panic on some frame sizes/signals in the live path, and
//! this controlled, always-10ms-multiple offline framing is what avoids that
//! trigger here.

use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};

/// Echo-cancel `mic` using `sys` as the far-end reference. Feeds fixed 10 ms
/// sub-frames (render then capture) -- the controlled framing that avoids the
/// live frame-size panic the May integration hit. Fail-open: on any size
/// mismatch, returns the mic unchanged.
pub fn cancel(mic: &[f32], sys: &[f32], sample_rate: u32, delay_ms: i32) -> Vec<f32> {
    let sub = (sample_rate as usize) / 100; // 10ms
    if mic.len() != sys.len() || sub == 0 || mic.len() % sub != 0 {
        return mic.to_vec();
    }
    let config = Config { echo_canceller: Some(EchoCanceller::default()), ..Default::default() };
    let mut apm = AudioProcessing::builder()
        .config(config)
        .capture_config(StreamConfig::new(sample_rate, 1))
        .render_config(StreamConfig::new(sample_rate, 1))
        .build();
    if delay_ms >= 0 {
        let _ = apm.set_stream_delay_ms(delay_ms);
    }

    let mut out = vec![0.0f32; mic.len()];
    let mut render_out = vec![0.0f32; sub];
    let mut cap_out = vec![0.0f32; sub];
    let mut i = 0;
    while i + sub <= mic.len() {
        let _ = apm.process_render_f32(&[&sys[i..i + sub]], &mut [render_out.as_mut_slice()]);
        let _ = apm.process_capture_f32(&[&mic[i..i + sub]], &mut [cap_out.as_mut_slice()]);
        out[i..i + sub].copy_from_slice(&cap_out);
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

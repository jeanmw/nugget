//! macOS software acoustic echo cancellation (WebRTC AEC3 via the pure-Rust
//! `sonora` crate).
//!
//! On macOS with no headphones, the prospect's voice plays out the speakers and
//! bleeds into the mic, where the RMS echo gate cannot separate it from the
//! founder's own voice -- so the prospect gets transcribed on the founder
//! channel. AEC3 subtracts the known far-end (system) signal from the near-end
//! (mic) adaptively, which the gate fundamentally cannot do.
//!
//! macOS-only: Windows captures the mic through the eCommunications WASAPI
//! endpoint, which already applies driver-level hardware AEC.
//!
//! The forwarder feeds paired 100ms frames (mic = near-end, system = far-end)
//! at 16 kHz. The WebRTC APM works in 10ms sub-frames, so we split each 100ms
//! frame into 10x160-sample chunks and run render-then-capture per chunk,
//! returning the cleaned mic.

use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};

pub struct EchoCanceller3 {
    apm: AudioProcessing,
    /// Samples per 10ms APM sub-frame (sample_rate / 100).
    sub: usize,
    /// Scratch buffers (the APM requires a dest slice for both streams).
    render_out: Vec<f32>,
    cap_out: Vec<f32>,
}

impl EchoCanceller3 {
    /// Build an AEC3 processor for mono audio at `sample_rate` Hz.
    pub fn new(sample_rate: u32) -> Self {
        let config = Config {
            echo_canceller: Some(EchoCanceller::default()), // AEC3
            ..Default::default()
        };
        let apm = AudioProcessing::builder()
            .config(config)
            .capture_config(StreamConfig::new(sample_rate, 1))
            .render_config(StreamConfig::new(sample_rate, 1))
            .build();
        let sub = (sample_rate as usize) / 100; // 10ms
        Self {
            apm,
            sub,
            render_out: vec![0.0; sub],
            cap_out: vec![0.0; sub],
        }
    }

    /// Echo-cancel one forwarder frame. `mic` (near-end) and `sys` (far-end)
    /// must be the same length and a multiple of the 10ms sub-frame. Returns
    /// the echo-cancelled mic. On any APM error or size mismatch, returns the
    /// mic unmodified (fail-open -- never drop the founder's audio).
    pub fn process(&mut self, mic: &[f32], sys: &[f32]) -> Vec<f32> {
        let n = mic.len();
        if n == 0 || n != sys.len() || n % self.sub != 0 {
            return mic.to_vec();
        }
        let mut out = vec![0.0f32; n];
        let sub = self.sub;
        let mut i = 0;
        while i + sub <= n {
            let sys_chunk = &sys[i..i + sub];
            let mic_chunk = &mic[i..i + sub];

            // Far-end first so the canceller has the reference for this chunk.
            if self
                .apm
                .process_render_f32(&[sys_chunk], &mut [self.render_out.as_mut_slice()])
                .is_err()
            {
                out[i..i + sub].copy_from_slice(mic_chunk);
                i += sub;
                continue;
            }
            if self
                .apm
                .process_capture_f32(&[mic_chunk], &mut [self.cap_out.as_mut_slice()])
                .is_err()
            {
                out[i..i + sub].copy_from_slice(mic_chunk);
                i += sub;
                continue;
            }
            out[i..i + sub].copy_from_slice(&self.cap_out);
            i += sub;
        }
        out
    }
}

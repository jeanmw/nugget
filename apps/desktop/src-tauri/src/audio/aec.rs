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
    /// Once the underlying APM panics (sonora 0.1.0 has off-by-one bugs in its
    /// adaptive filter that fire on certain signals), its internal state is
    /// unsound — so we permanently disable AEC for the rest of the session and
    /// pass the mic through untouched, rather than risk a corrupt object or a
    /// repeat panic. A crash in a third-party DSP crate must never take down
    /// audio capture.
    disabled: bool,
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
            disabled: false,
        }
    }

    /// Echo-cancel one forwarder frame. `mic` (near-end) and `sys` (far-end)
    /// must be the same length and a multiple of the 10ms sub-frame. Returns
    /// the echo-cancelled mic. On any APM error or size mismatch, returns the
    /// mic unmodified (fail-open -- never drop the founder's audio).
    pub fn process(&mut self, mic: &[f32], sys: &[f32]) -> Vec<f32> {
        let n = mic.len();
        // Disabled (after a prior panic) or unusable frame -> raw mic.
        if self.disabled || n == 0 || n != sys.len() || n % self.sub != 0 {
            return mic.to_vec();
        }
        let sub = self.sub;

        // sonora 0.1.0's AEC3 can panic (e.g. `slice index starts at 13 but
        // ends at 12` in adaptive_fir_filter) on certain signals. A panic in
        // this forwarder task would tear down the whole audio pipeline (kills
        // the Deepgram stream mid-call), so run the per-chunk processing inside
        // catch_unwind. On any panic we fail open: return the raw mic for this
        // frame and disable AEC for the rest of the session (the APM's internal
        // state is unsound after a panic).
        let apm = &mut self.apm;
        let render_out = &mut self.render_out;
        let cap_out = &mut self.cap_out;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut out = vec![0.0f32; n];
            let mut i = 0;
            while i + sub <= n {
                let sys_chunk = &sys[i..i + sub];
                let mic_chunk = &mic[i..i + sub];

                // Far-end first so the canceller has the reference for this chunk.
                if apm
                    .process_render_f32(&[sys_chunk], &mut [render_out.as_mut_slice()])
                    .is_err()
                    || apm
                        .process_capture_f32(&[mic_chunk], &mut [cap_out.as_mut_slice()])
                        .is_err()
                {
                    out[i..i + sub].copy_from_slice(mic_chunk);
                    i += sub;
                    continue;
                }
                out[i..i + sub].copy_from_slice(cap_out);
                i += sub;
            }
            out
        }));

        match result {
            Ok(out) => out,
            Err(_) => {
                tracing::error!(
                    "AEC3 panicked; disabling echo cancellation for this session (raw mic passthrough)"
                );
                self.disabled = true;
                mic.to_vec()
            }
        }
    }

    /// True once AEC has been disabled by a panic (diagnostics).
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }
}

//! libwebrtc AEC3 (via `webrtc-audio-processing`, bundled) — macOS software
//! echo cancellation for the single-clock capture path.
//!
//! Currently a shippability probe only: `selftest` constructs a `Processor` so
//! the bundled C++ AudioProcessing library actually links into the signed app
//! binary, letting CI prove it survives the universal build + notarization
//! before the real forwarder integration lands. The reference-based cancel()
//! itself is validated in `apps/desktop/aec-spike` and moves here next.

use webrtc_audio_processing::Processor;

/// Construct an AEC3 processor and report success. Exists so the bundled
/// libwebrtc symbols are linked into the release binary (the thing
/// notarization actually inspects) — a dep that is never referenced could be
/// dropped by dead-code elimination and would not prove shippability.
pub fn selftest() -> bool {
    Processor::new(16_000).is_ok()
}

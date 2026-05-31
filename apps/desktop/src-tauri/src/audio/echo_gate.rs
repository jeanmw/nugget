//! Echo-gate decision for the stereo (mic + system) capture path.
//!
//! On the L=mic / R=system layout, the forwarder zeroes the mic for a frame
//! when what the mic is picking up is the remote party's speaker bleed rather
//! than the founder talking — otherwise, on machines without hardware echo
//! cancellation (macOS on laptop speakers), the prospect's voice is captured on
//! the founder channel and transcribed as the founder.
//!
//! This one decision has caused multiple attribution regressions:
//!   - too low a `LOOPBACK_ACTIVE_RMS` sat on the system-channel noise floor and
//!     held the gate open forever, silencing the founder's whole side;
//!   - too permissive a `FOUNDER_DOMINANCE` (0.5) let echo at ~40-60% of the
//!     system level pass through as founder speech.
//!
//! Because it's the crux and isn't otherwise unit-testable (it sits in a live
//! audio loop), the logic lives here as a pure function with tests.

/// Smoothed system-audio level above which we consider the remote party to be
/// actively producing sound (so echo into the mic is possible). Set above the
/// system-channel noise floor.
pub const LOOPBACK_ACTIVE_RMS: f32 = 0.04;

/// The mic is trusted as "founder actually talking" (never gated) only when its
/// level exceeds the smoothed system level by this factor. Acoustic echo is
/// always attenuated relative to its loopback source, so genuine founder speech
/// is the louder case. >1.0 means the mic must clearly dominate.
pub const FOUNDER_DOMINANCE: f32 = 1.3;

/// After macOS AEC has already reduced far-end audio, the remaining mic signal
/// is lower overall. Reusing the raw gate's >1.0 dominance rule here can clip
/// real founder speech during overlap, especially on laptop speakers.
pub const POST_AEC_FOUNDER_DOMINANCE: f32 = 0.65;

/// Outcome of the echo-gate decision for one frame. `gate_open == true` means
/// the mic frame should be zeroed (suppressed) for echo. The other two fields
/// are exposed for diagnostic logging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EchoGateDecision {
    pub gate_open: bool,
    pub system_active: bool,
    pub founder_speaking: bool,
}

/// Pure echo-gate decision. `mic_rms` is the current mic-frame RMS; `sys_rms_ema`
/// is the smoothed (EMA) system-audio RMS. Gate opens (mic suppressed) when the
/// system is active AND the mic doesn't clearly dominate it.
pub fn decide(mic_rms: f32, sys_rms_ema: f32) -> EchoGateDecision {
    decide_with_dominance(mic_rms, sys_rms_ema, FOUNDER_DOMINANCE)
}

/// Echo-gate decision for the already-cleaned macOS mic path. AEC has done the
/// heavy attenuation step, so this gate only catches low-level residual far-end
/// bleed instead of demanding that the cleaned local speaker dominate the
/// uncleaned system channel.
pub fn decide_post_aec(mic_rms: f32, sys_rms_ema: f32) -> EchoGateDecision {
    decide_with_dominance(mic_rms, sys_rms_ema, POST_AEC_FOUNDER_DOMINANCE)
}

fn decide_with_dominance(
    mic_rms: f32,
    sys_rms_ema: f32,
    founder_dominance: f32,
) -> EchoGateDecision {
    let system_active = sys_rms_ema > LOOPBACK_ACTIVE_RMS;
    let founder_speaking = mic_rms > sys_rms_ema * founder_dominance;
    EchoGateDecision {
        gate_open: system_active && !founder_speaking,
        system_active,
        founder_speaking,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // macOS speakers, no headphones: the prospect's voice plays out the speakers
    // and bleeds into the mic at a fraction of the system level. mic_rms is
    // below sys * FOUNDER_DOMINANCE → gate OPEN (mic suppressed). This is the
    // regression that mislabeled the prospect as the founder; 0.5 used to let it
    // through, 1.3 catches it.
    #[test]
    fn speaker_echo_only_gates_the_mic() {
        let d = decide(0.04, 0.08); // mic is ~50% of system → echo, not founder
        assert!(d.system_active);
        assert!(!d.founder_speaking);
        assert!(
            d.gate_open,
            "prospect speaker-bleed must be gated, not sent as founder"
        );
    }

    // Founder genuinely talking (even while the prospect is also audible): mic
    // clearly dominates the system level → gate CLOSED (mic passes through).
    #[test]
    fn founder_clearly_speaking_passes() {
        let d = decide(0.10, 0.06); // mic well above sys * 1.3 = 0.078
        assert!(d.founder_speaking);
        assert!(!d.gate_open, "real founder speech must never be gated");
    }

    // Founder talking with no remote audio at all (system below the active
    // threshold): gate CLOSED regardless of mic level.
    #[test]
    fn no_system_audio_never_gates() {
        let d = decide(0.10, 0.001); // system inactive
        assert!(!d.system_active);
        assert!(!d.gate_open);
        // and even silence on both sides doesn't gate
        assert!(!decide(0.0005, 0.0005).gate_open);
    }

    // Headphones: the remote party goes to the ears, not the speakers, so it
    // never bleeds into the mic — sys_rms_ema stays near zero. The gate stays
    // closed and the founder's mic always passes. (This is why headphone users
    // never saw the attribution bug.)
    #[test]
    fn headphones_no_bleed_keeps_mic_open() {
        // Founder speaking, no system bleed reaching the mic.
        assert!(!decide(0.09, 0.002).gate_open);
        // Founder silent between turns, still no bleed → nothing to gate.
        assert!(!decide(0.001, 0.002).gate_open);
    }

    // Boundary: mic exactly at the dominance threshold is NOT "clearly
    // dominating" (strict >), so with the system active it gates.
    #[test]
    fn at_dominance_threshold_gates() {
        let sys = 0.06;
        let at_threshold = sys * FOUNDER_DOMINANCE; // not strictly greater
        let d = decide(at_threshold, sys);
        assert!(!d.founder_speaking);
        assert!(d.gate_open);
    }

    #[test]
    fn post_aec_residual_echo_only_still_gates() {
        let d = decide_post_aec(0.02, 0.08);
        assert!(d.system_active);
        assert!(!d.founder_speaking);
        assert!(d.gate_open, "quiet post-AEC residual echo should be gated");
    }

    #[test]
    fn post_aec_local_speaker_does_not_need_raw_dominance() {
        let d = decide_post_aec(0.06, 0.08);
        assert!(d.system_active);
        assert!(d.founder_speaking);
        assert!(
            !d.gate_open,
            "cleaned local speech should pass even when it no longer dominates raw system audio"
        );

        assert!(
            decide(0.06, 0.08).gate_open,
            "raw echo gate remains strict before AEC"
        );
    }
}

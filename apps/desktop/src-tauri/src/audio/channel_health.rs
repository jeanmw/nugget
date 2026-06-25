//! Per-channel capture health for the stereo (mic + system) path.
//!
//! The macOS capture pipeline declares a session "stereo, both sides healthy"
//! the moment the ScreenCaptureKit helper reports a sample rate — which only
//! proves the tap *started*, not that the system-audio channel (the remote
//! party) ever produces a non-silent frame. When the tap is silently dead
//! (denied permission that still reads as granted, a routing/Space quirk, an
//! activation-policy regression in the helper) the prospect's channel is pure
//! silence for the whole call and they vanish from the transcript, while
//! telemetry still reports a clean `stereo_mic_system` session.
//!
//! This module watches the forwarded RMS of each channel so we can (a) log the
//! condition once at warn level when the other side has produced no audio at
//! all, and (b) record a content-free verdict in `session_ended` telemetry so
//! it's visible on the dashboard instead of living only in a local log file.
//! Both are observability — surfacing it to the user / recovering the call is a
//! deferred follow-up.

use std::sync::atomic::{AtomicU64, Ordering};

/// RMS above which a 100 ms frame counts as carrying real audio. A truly dead
/// ScreenCaptureKit tap delivers digital silence (RMS 0), so this sits well
/// above zero yet below the echo-gate's "actively producing sound" threshold
/// (`echo_gate::LOOPBACK_ACTIVE_RMS = 0.04`) to catch quiet-but-present speech.
pub const ACTIVE_RMS_FLOOR: f32 = 0.01;

/// Forwarder cadence is one frame per 100 ms, so frame counts map to time as
/// `frames / 10 = seconds`.
const FRAMES_PER_SEC: u64 = 10;

/// Grace period before the live "other side is silent" warning can fire. A real
/// remote party is essentially always audible within 25 s of the founder
/// talking; waiting this long avoids warning on a slow-to-start call.
pub const WARN_AFTER_FRAMES: u64 = 25 * FRAMES_PER_SEC;

/// The founder must have produced at least this much cumulative audio before we
/// treat a silent system channel as a fault rather than dead air on both sides.
pub const MIN_MIC_ACTIVE_FRAMES: u64 = 3 * FRAMES_PER_SEC;

/// Minimum forwarded audio before we emit a telemetry verdict at session end —
/// keeps accidental few-second sessions out of the signal.
pub const MIN_FRAMES_FOR_VERDICT: u64 = 10 * FRAMES_PER_SEC;

/// Whether a frame's RMS clears the active-audio floor.
pub fn channel_active(rms: f32) -> bool {
    rms > ACTIVE_RMS_FLOOR
}

/// Live decision: the founder has clearly been talking for a while, yet the
/// system channel has produced literally no audio. Strict (`== 0`) so the
/// warn-level log only fires on an unmistakably dead channel.
pub fn should_warn_other_side_silent(
    frames: u64,
    mic_active_frames: u64,
    sys_active_frames: u64,
) -> bool {
    frames >= WARN_AFTER_FRAMES
        && sys_active_frames == 0
        && mic_active_frames >= MIN_MIC_ACTIVE_FRAMES
}

/// End-of-session verdict for telemetry. `None` when there isn't enough audio
/// (or the founder never spoke) to draw a conclusion. `Some((silent, pct))`
/// otherwise, where `silent` means the system channel never carried audio while
/// the founder did, and `pct` is the share of frames the system channel was
/// active (0–100), a coarse health proxy.
pub fn verdict(frames: u64, mic_active_frames: u64, sys_active_frames: u64) -> Option<(bool, u8)> {
    if frames < MIN_FRAMES_FOR_VERDICT || mic_active_frames < MIN_MIC_ACTIVE_FRAMES {
        return None;
    }
    let pct = ((sys_active_frames.saturating_mul(100)) / frames).min(100) as u8;
    Some((sys_active_frames == 0, pct))
}

/// Shared, lock-free tally written from the audio forwarder (hot loop) and read
/// from the session-stop path. Only the stereo branch records into it; mono
/// sessions leave it at zero, which yields a `None` verdict.
#[derive(Debug, Default)]
pub struct AudioChannelHealth {
    frames: AtomicU64,
    mic_active_frames: AtomicU64,
    sys_active_frames: AtomicU64,
}

impl AudioChannelHealth {
    /// Tally one forwarded frame from its raw per-channel RMS.
    pub fn record_frame(&self, mic_rms: f32, sys_rms: f32) {
        self.frames.fetch_add(1, Ordering::Relaxed);
        if channel_active(mic_rms) {
            self.mic_active_frames.fetch_add(1, Ordering::Relaxed);
        }
        if channel_active(sys_rms) {
            self.sys_active_frames.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn snapshot(&self) -> (u64, u64, u64) {
        (
            self.frames.load(Ordering::Relaxed),
            self.mic_active_frames.load(Ordering::Relaxed),
            self.sys_active_frames.load(Ordering::Relaxed),
        )
    }

    /// Live check used once per second by the forwarder.
    pub fn should_warn_other_side_silent(&self) -> bool {
        let (frames, mic, sys) = self.snapshot();
        should_warn_other_side_silent(frames, mic, sys)
    }

    /// End-of-session verdict for telemetry.
    pub fn verdict(&self) -> Option<(bool, u8)> {
        let (frames, mic, sys) = self.snapshot();
        verdict(frames, mic, sys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_floor_rejects_digital_silence() {
        assert!(!channel_active(0.0));
        assert!(!channel_active(ACTIVE_RMS_FLOOR));
        assert!(channel_active(ACTIVE_RMS_FLOOR + 0.001));
    }

    #[test]
    fn warns_when_prospect_channel_dead_and_founder_talking() {
        // 30 s in, founder spoke 5 s, system channel never produced a frame.
        assert!(should_warn_other_side_silent(300, 50, 0));
    }

    #[test]
    fn no_warning_before_grace_period() {
        assert!(!should_warn_other_side_silent(
            WARN_AFTER_FRAMES - 1,
            100,
            0
        ));
    }

    #[test]
    fn no_warning_when_founder_silent_too() {
        // Dead air on both sides (e.g. waiting in an empty meeting) must not warn.
        assert!(!should_warn_other_side_silent(600, 5, 0));
    }

    #[test]
    fn no_warning_when_system_has_any_audio() {
        assert!(!should_warn_other_side_silent(600, 200, 1));
    }

    #[test]
    fn verdict_none_until_enough_audio() {
        assert_eq!(verdict(MIN_FRAMES_FOR_VERDICT - 1, 100, 0), None);
    }

    #[test]
    fn verdict_none_when_founder_never_spoke() {
        assert_eq!(verdict(600, MIN_MIC_ACTIVE_FRAMES - 1, 0), None);
    }

    #[test]
    fn verdict_flags_silent_system_channel() {
        assert_eq!(verdict(600, 200, 0), Some((true, 0)));
    }

    #[test]
    fn verdict_reports_active_percentage() {
        // 300/600 frames active → 50%, not flagged silent.
        assert_eq!(verdict(600, 200, 300), Some((false, 50)));
    }

    #[test]
    fn struct_tally_matches_pure_fns() {
        let h = AudioChannelHealth::default();
        for _ in 0..600 {
            h.record_frame(0.2, 0.0); // founder talking, prospect dead
        }
        assert!(h.should_warn_other_side_silent());
        assert_eq!(h.verdict(), Some((true, 0)));
    }
}

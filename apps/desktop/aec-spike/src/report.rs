use crate::analysis::{classify_window, rms, windows, Phase};

pub struct Metrics {
    pub best_delay_ms: i32,
    pub echo_reduction_db: f32,
    pub founder_preservation_db: f32,
    pub remote_leak_windows: usize,
}

/// Positive dB when `after` is quieter than `before`. Guards log(0).
pub fn db_drop(before: f32, after: f32) -> f32 {
    let b = before.max(1e-9);
    let a = after.max(1e-9);
    20.0 * (b / a).log10()
}

const FLOOR: f32 = 0.01;
const WIN_MS: u32 = 100;

/// Evaluate one delay: run AEC, then compare per-phase RMS before/after.
pub fn evaluate(mic: &[f32], sys: &[f32], sample_rate: u32, delay_ms: i32) -> Metrics {
    let cleaned = crate::aec::cancel(mic, sys, sample_rate, delay_ms);
    let wins = windows(mic, sample_rate, WIN_MS);

    let (mut echo_before, mut echo_after, mut echo_n) = (0.0f32, 0.0f32, 0u32);
    let (mut f_before, mut f_after, mut f_n) = (0.0f32, 0.0f32, 0u32);
    let mut leak = 0usize;

    for (s, e) in wins {
        let mrms = rms(&mic[s..e]);
        let srms = rms(&sys[s..e]);
        let crms = rms(&cleaned[s..e]);
        match classify_window(mrms, srms, FLOOR) {
            Phase::SystemOnly => {
                echo_before += mrms; echo_after += crms; echo_n += 1;
                if crms >= FLOOR { leak += 1; } // remote still audible on founder ch after AEC
            }
            Phase::FounderOnly => { f_before += mrms; f_after += crms; f_n += 1; }
            _ => {}
        }
    }

    let echo_reduction_db = if echo_n > 0 {
        db_drop(echo_before / echo_n as f32, echo_after / echo_n as f32)
    } else { 0.0 };
    // For founder preservation, a DROP is bad, so report the (signed) dB change.
    let founder_preservation_db = if f_n > 0 {
        -db_drop(f_before / f_n as f32, f_after / f_n as f32)
    } else { 0.0 };

    Metrics { best_delay_ms: delay_ms, echo_reduction_db, founder_preservation_db, remote_leak_windows: leak }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_reduction_is_positive_when_cleaned_is_quieter() {
        // 10x quieter ≈ 20 dB
        assert!((db_drop(0.10, 0.01) - 20.0).abs() < 0.5);
        // no change ≈ 0 dB
        assert!(db_drop(0.10, 0.10).abs() < 0.01);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    SystemOnly,
    FounderOnly,
    Overlap,
    Silent,
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    ((sum / samples.len() as f64).sqrt()) as f32
}

pub fn windows(samples: &[f32], sample_rate: u32, win_ms: u32) -> Vec<(usize, usize)> {
    let win = (sample_rate as usize * win_ms as usize) / 1000;
    if win == 0 {
        return vec![];
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i + win <= samples.len() {
        out.push((i, i + win));
        i += win;
    }
    out
}

/// A window is founder/system "active" when its RMS clears the floor. The two
/// activities are independent, so all four combinations are meaningful.
pub fn classify_window(mic_rms: f32, sys_rms: f32, floor: f32) -> Phase {
    let founder = mic_rms >= floor;
    let system = sys_rms >= floor;
    match (founder, system) {
        (false, false) => Phase::Silent,
        (false, true) => Phase::SystemOnly,
        (true, false) => Phase::FounderOnly,
        (true, true) => Phase::Overlap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_of_constant() {
        assert!((rms(&[0.5, 0.5, 0.5]) - 0.5).abs() < 1e-6);
        assert_eq!(rms(&[]), 0.0);
    }

    #[test]
    fn classify_uses_relative_activity() {
        let floor = 0.01;
        assert_eq!(classify_window(0.001, 0.001, floor), Phase::Silent);
        assert_eq!(classify_window(0.001, 0.20, floor), Phase::SystemOnly);
        assert_eq!(classify_window(0.30, 0.001, floor), Phase::FounderOnly);
        assert_eq!(classify_window(0.30, 0.20, floor), Phase::Overlap);
    }

    #[test]
    fn windows_cover_the_signal() {
        let w = windows(&vec![0.0; 16_000], 16_000, 100);
        assert_eq!(w.len(), 10); // 1s / 100ms
        assert_eq!(w[0], (0, 1_600));
    }
}

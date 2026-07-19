use anyhow::{Context, Result};
use std::path::Path;

pub struct StereoPcm {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

pub struct MonoPcm {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

const I16_MAX_F: f32 = 32768.0;

pub fn read_stereo(path: &Path) -> Result<StereoPcm> {
    let mut reader = hound::WavReader::open(path).with_context(|| format!("open {path:?}"))?;
    let spec = reader.spec();
    anyhow::ensure!(spec.channels == 2, "expected 2 channels, got {}", spec.channels);
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| s.map(|v| v as f32 / I16_MAX_F))
        .collect::<Result<_, _>>()?;
    let mut left = Vec::with_capacity(samples.len() / 2);
    let mut right = Vec::with_capacity(samples.len() / 2);
    for pair in samples.chunks_exact(2) {
        left.push(pair[0]);
        right.push(pair[1]);
    }
    Ok(StereoPcm { sample_rate: spec.sample_rate, left, right })
}

pub fn read_mono(path: &Path) -> Result<MonoPcm> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| s.map(|v| v as f32 / I16_MAX_F))
        .collect::<Result<_, _>>()?;
    Ok(MonoPcm { sample_rate: spec.sample_rate, samples })
}

fn spec(channels: u16, sample_rate: u32) -> hound::WavSpec {
    hound::WavSpec { channels, sample_rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }
}

pub fn write_mono(path: &Path, sample_rate: u32, samples: &[f32]) -> Result<()> {
    let mut w = hound::WavWriter::create(path, spec(1, sample_rate))?;
    for &s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * (I16_MAX_F - 1.0)) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

#[cfg(test)]
pub fn write_interleaved_stereo(path: &Path, sample_rate: u32, interleaved: &[f32]) -> Result<()> {
    let mut w = hound::WavWriter::create(path, spec(2, sample_rate))?;
    for &s in interleaved {
        w.write_sample((s.clamp(-1.0, 1.0) * (I16_MAX_F - 1.0)) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_mono_then_reads_as_left() {
        let dir = std::env::temp_dir();
        let mono = dir.join("aec_spike_mono.wav");
        write_mono(&mono, 16_000, &[0.0, 0.5, -0.5, 0.25]).unwrap();
        // Written as a 1-channel WAV; reading it as "stereo" is invalid, so
        // read it back with a mono reader helper for the assertion.
        let back = read_mono(&mono).unwrap();
        assert_eq!(back.sample_rate, 16_000);
        assert_eq!(back.samples.len(), 4);
        assert!((back.samples[1] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn splits_interleaved_stereo_into_left_right() {
        let dir = std::env::temp_dir();
        let stereo = dir.join("aec_spike_stereo.wav");
        write_interleaved_stereo(&stereo, 16_000, &[0.1, 0.9, 0.2, 0.8]).unwrap();
        let s = read_stereo(&stereo).unwrap();
        // i16 WAV roundtrip doesn't reproduce these floats exactly, so both
        // sides go through the same 3dp rounding before comparing.
        assert_eq!(vec_close(&s.left), vec_close(&[0.1, 0.2]));
        assert_eq!(vec_close(&s.right), vec_close(&[0.9, 0.8]));
    }

    fn vec_close(v: &[f32]) -> Vec<f32> {
        // helper: round to 3dp for stable asserts
        v.iter().map(|x| (x * 1000.0).round() / 1000.0).collect()
    }
}

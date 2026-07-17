mod aec;
mod analysis;
mod report;
mod wav;

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    /// Stereo WAV from the debug capture (L = raw mic, R = system reference).
    #[arg(long)]
    wav: PathBuf,
    /// Where to write the cleaned mono mic WAV.
    #[arg(long, default_value = "cleaned-mic.wav")]
    out: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let stereo = wav::read_stereo(&args.wav)?;
    println!(
        "loaded {} samples @ {} Hz ({:.1}s)",
        stereo.left.len(), stereo.sample_rate,
        stereo.left.len() as f32 / stereo.sample_rate as f32
    );

    // Sweep a small delay range; pick the delay with the best echo reduction
    // that still preserves the founder.
    let mut best: Option<report::Metrics> = None;
    for delay_ms in [0, 20, 40, 60, 80, 100, 150, 200] {
        let m = report::evaluate(&stereo.left, &stereo.right, stereo.sample_rate, delay_ms);
        println!(
            "delay {:>4}ms | echo -{:>5.1} dB | founder {:>+5.1} dB | leak windows {}",
            delay_ms, m.echo_reduction_db, m.founder_preservation_db, m.remote_leak_windows
        );
        if best.as_ref().map_or(true, |b| m.echo_reduction_db > b.echo_reduction_db) {
            best = Some(m);
        }
    }

    let best = best.expect("at least one delay evaluated");
    let cleaned = aec::cancel(&stereo.left, &stereo.right, stereo.sample_rate, best.best_delay_ms);
    wav::write_mono(&args.out, stereo.sample_rate, &cleaned)?;

    println!("\n=== GO/NO-GO (best delay {}ms) ===", best.best_delay_ms);
    println!("echo reduction:        {:.1} dB   (target >= 20)", best.echo_reduction_db);
    println!("founder preservation:  {:+.1} dB   (target near 0)", best.founder_preservation_db);
    println!("remote-leak windows:   {}   (target 0)", best.remote_leak_windows);
    println!("cleaned mic written to {:?} — listen / transcribe to confirm attribution", args.out);
    Ok(())
}

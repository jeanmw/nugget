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

// A delay that drops the founder by more than ~3 dB is attenuating real
// speech, not just echo — such a delay must lose to one that preserves the
// founder even if its echo reduction is lower.
const FOUNDER_PRESERVE_FLOOR_DB: f32 = -3.0;

fn main() -> Result<()> {
    let args = Args::parse();
    let stereo = wav::read_stereo(&args.wav)?;
    println!(
        "loaded {} samples @ {} Hz ({:.1}s)",
        stereo.left.len(), stereo.sample_rate,
        stereo.left.len() as f32 / stereo.sample_rate as f32
    );

    // Sweep a small delay range and print every candidate's metrics, then
    // select: among delays whose founder_preservation_db is at or above
    // FOUNDER_PRESERVE_FLOOR_DB, pick the max echo_reduction_db; if none
    // preserve the founder, fall back to the max echo_reduction_db overall
    // (so we always pick something) and warn loudly that the pick attenuates
    // the founder.
    let mut candidates: Vec<report::Metrics> = Vec::new();
    for delay_ms in [0, 20, 40, 60, 80, 100, 150, 200] {
        let m = report::evaluate(&stereo.left, &stereo.right, stereo.sample_rate, delay_ms);
        println!(
            "delay {:>4}ms | echo reduction {:>+6.1} dB | founder {:>+5.1} dB | leak windows {}",
            delay_ms, m.echo_reduction_db, m.founder_preservation_db, m.remote_leak_windows
        );
        candidates.push(m);
    }

    let best_preserving = candidates
        .iter()
        .filter(|m| m.founder_preservation_db >= FOUNDER_PRESERVE_FLOOR_DB)
        .max_by(|a, b| a.echo_reduction_db.total_cmp(&b.echo_reduction_db));

    let best = if let Some(m) = best_preserving {
        report::Metrics {
            best_delay_ms: m.best_delay_ms,
            echo_reduction_db: m.echo_reduction_db,
            founder_preservation_db: m.founder_preservation_db,
            remote_leak_windows: m.remote_leak_windows,
        }
    } else {
        println!(
            "\nWARNING: no swept delay kept founder preservation >= {:.1} dB — \
             falling back to the delay with the best echo reduction, which will \
             attenuate real founder speech.",
            FOUNDER_PRESERVE_FLOOR_DB
        );
        let m = candidates
            .iter()
            .max_by(|a, b| a.echo_reduction_db.total_cmp(&b.echo_reduction_db))
            .expect("at least one delay evaluated");
        report::Metrics {
            best_delay_ms: m.best_delay_ms,
            echo_reduction_db: m.echo_reduction_db,
            founder_preservation_db: m.founder_preservation_db,
            remote_leak_windows: m.remote_leak_windows,
        }
    };

    let cleaned = aec::cancel(&stereo.left, &stereo.right, stereo.sample_rate, best.best_delay_ms);
    wav::write_mono(&args.out, stereo.sample_rate, &cleaned)?;

    println!("\n=== GO/NO-GO (best delay {}ms) ===", best.best_delay_ms);
    println!("echo reduction:        {:.1} dB   (target >= 20)", best.echo_reduction_db);
    println!("founder preservation:  {:+.1} dB   (target near 0)", best.founder_preservation_db);
    println!("remote-leak windows:   {}   (target 0)", best.remote_leak_windows);
    println!("cleaned mic written to {:?} — listen / transcribe to confirm attribution", args.out);
    Ok(())
}

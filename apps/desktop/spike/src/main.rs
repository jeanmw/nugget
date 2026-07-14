mod audio;
mod deepgram;
mod report;
mod speechmatics;

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pace {
    /// 100 ms chunks on a 100 ms clock — required for meaningful latency
    /// numbers, and the shape the live app actually produces.
    Realtime,
    /// Unpaced — for quick transcript-quality iteration on long files.
    Fast,
}

struct Args {
    file: PathBuf,
    providers: Vec<String>,
    sm_mode: String,
    pace: Pace,
    out_dir: Option<PathBuf>,
    max_speakers: Option<u32>,
    sm_op: String,
    sm_max_delay: f64,
    dg_model: String,
    dg_diarize_model: Option<String>,
}

const USAGE: &str = "\
diar-spike — diarization provider spike harness (docs/DIARIZATION_RESEARCH.md)

USAGE:
  cargo run -p nugget-diar-spike -- --file <audio> [options]

OPTIONS:
  --file <path>            audio file (wav/mp3/m4a); stereo required for --sm-mode channels
  --provider <p>           speechmatics | deepgram | both   (default: both)
  --sm-mode <m>            mono | channels                  (default: mono)
                           channels = channel_and_speaker: L=mic(YOU), R=system(diarized)
  --pace <p>               realtime | fast                  (default: realtime)
  --out <dir>              output dir                       (default: spike-out/<file-stem>)
  --max-speakers <n>       Speechmatics speaker cap hint
  --sm-op <op>             Speechmatics operating point: standard | enhanced (default: enhanced)
  --sm-max-delay <s>       Speechmatics max_delay seconds (default: 2.0; their server default ~4s
                           dominates final-transcript latency)
  --dg-model <m>           Deepgram model                   (default: nova-3)
  --dg-diarize-model <m>   Deepgram diarize_model param (e.g. latest); off by default

KEYS (env, or a gitignored .env at repo root, apps/desktop/, apps/desktop/spike/, or services/backend/):
  SPEECHMATICS_API_KEY, DEEPGRAM_API_KEY (or DEEPGRAM_GRANT_KEY — the backend .env name)

OUTPUT: per run, <name>.jsonl (turns), <name>.txt (readable transcript),
        <name>.summary.json (speakers, switches, talk time, latency p50/p95).
";

fn parse_args() -> Result<Args> {
    let mut args = Args {
        file: PathBuf::new(),
        providers: vec!["speechmatics".into(), "deepgram".into()],
        sm_mode: "mono".into(),
        pace: Pace::Realtime,
        out_dir: None,
        max_speakers: None,
        sm_op: "enhanced".into(),
        sm_max_delay: 2.0,
        dg_model: "nova-3".into(),
        dg_diarize_model: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = |name: &str| -> Result<String> {
            it.next().with_context(|| format!("{name} needs a value"))
        };
        match flag.as_str() {
            "--file" => args.file = PathBuf::from(val("--file")?),
            "--provider" => {
                let p = val("--provider")?;
                args.providers = match p.as_str() {
                    "both" => vec!["speechmatics".into(), "deepgram".into()],
                    "speechmatics" | "deepgram" => vec![p],
                    other => bail!("unknown provider: {other}"),
                };
            }
            "--sm-mode" => {
                let m = val("--sm-mode")?;
                if m != "mono" && m != "channels" {
                    bail!("--sm-mode must be mono or channels");
                }
                args.sm_mode = m;
            }
            "--pace" => {
                args.pace = match val("--pace")?.as_str() {
                    "realtime" => Pace::Realtime,
                    "fast" => Pace::Fast,
                    other => bail!("unknown pace: {other}"),
                };
            }
            "--out" => args.out_dir = Some(PathBuf::from(val("--out")?)),
            "--max-speakers" => args.max_speakers = Some(val("--max-speakers")?.parse()?),
            "--sm-op" => args.sm_op = val("--sm-op")?,
            "--sm-max-delay" => args.sm_max_delay = val("--sm-max-delay")?.parse()?,
            "--dg-model" => args.dg_model = val("--dg-model")?,
            "--dg-diarize-model" => args.dg_diarize_model = Some(val("--dg-diarize-model")?),
            "--help" | "-h" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            other => bail!("unknown flag: {other}\n\n{USAGE}"),
        }
    }
    if args.file.as_os_str().is_empty() {
        bail!("--file is required\n\n{USAGE}");
    }
    Ok(args)
}

/// Minimal .env loader — real env vars win over file entries.
fn load_dotenv() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        manifest_dir.join(".env"),                                  // apps/desktop/spike/.env
        manifest_dir.join("../.env"),                               // apps/desktop/.env
        manifest_dir.join("../../../.env"),                         // repo root .env
        manifest_dir.join("../../../services/backend/.env"),        // backend .env (dogfood habit)
        PathBuf::from(".env"),
    ];
    for path in candidates {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let (k, v) = (k.trim(), v.trim().trim_matches('"'));
                if !v.is_empty() && std::env::var(k).is_err() {
                    std::env::set_var(k, v);
                }
            }
        }
    }
}

fn key(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| {
        format!("{name} not set — export it or add it to a .env (see --help)")
    })
}

/// The backend .env calls its Deepgram key DEEPGRAM_GRANT_KEY (the token-mint
/// key — a plain Member-or-higher API key, so it authenticates the WebSocket
/// directly too). Accept it so dogfooders don't need a duplicate entry.
fn deepgram_key() -> Result<String> {
    key("DEEPGRAM_API_KEY").or_else(|_| {
        std::env::var("DEEPGRAM_GRANT_KEY")
            .context("neither DEEPGRAM_API_KEY nor DEEPGRAM_GRANT_KEY is set (see --help)")
    })
}


/// Latency = wall-arrival minus stream-time, which is only meaningful when
/// audio is paced at realtime — in fast mode it's a large negative artifact.
fn strip_latency_unless_realtime(turns: &mut [report::Utt], pace: Pace) {
    if pace != Pace::Realtime {
        for t in turns.iter_mut() {
            t.latency_s = None;
        }
    }
}

async fn run_provider(
    provider: &str,
    args: &Args,
    decoded: &audio::DecodedAudio,
    duration: f64,
    out_dir: &Path,
) -> Result<report::Summary> {
    match provider {
            "speechmatics" => {
                let cfg = speechmatics::SmConfig {
                    api_key: key("SPEECHMATICS_API_KEY")?,
                    operating_point: args.sm_op.clone(),
                    max_speakers: args.max_speakers,
                    max_delay: Some(args.sm_max_delay),
                };
                let (words, wall, run_name, config) = if args.sm_mode == "channels" {
                    if decoded.channels.len() < 2 {
                        bail!(
                            "--sm-mode channels needs a stereo file (L=mic, R=system); \
                             {} is mono",
                            args.file.display()
                        );
                    }
                    println!("running speechmatics channel_and_speaker…");
                    let (w, wall) = speechmatics::run_channels(
                        &cfg,
                        &decoded.channels[0],
                        &decoded.channels[1],
                        args.pace,
                    )
                    .await?;
                    (
                        w,
                        wall,
                        "speechmatics-channels",
                        format!(
                            "channel_and_speaker op={} max_delay={}",
                            args.sm_op, args.sm_max_delay
                        ),
                    )
                } else {
                    println!("running speechmatics mono diarization…");
                    let mono = decoded.mono_mix();
                    let (w, wall) = speechmatics::run_mono(&cfg, &mono, args.pace).await?;
                    (
                        w,
                        wall,
                        "speechmatics-mono",
                        format!(
                            "diarization=speaker op={} max_delay={}",
                            args.sm_op, args.sm_max_delay
                        ),
                    )
                };
                let mut turns = report::group_turns(&words);
                strip_latency_unless_realtime(&mut turns, args.pace);
                let summary = report::summarize("speechmatics", &config, &turns, duration, wall);
                report::write_outputs(out_dir, run_name, &turns, &summary)?;
                Ok(summary)
            }
            "deepgram" => {
                let cfg = deepgram::DgConfig {
                    api_key: deepgram_key()?,
                    model: args.dg_model.clone(),
                    diarize_model: args.dg_diarize_model.clone(),
                };
                println!("running deepgram mono diarization (baseline)…");
                let mono = decoded.mono_mix();
                let (words, wall) = deepgram::run_mono(&cfg, &mono, args.pace).await?;
                let mut turns = report::group_turns(&words);
                strip_latency_unless_realtime(&mut turns, args.pace);
                let config = format!(
                    "model={} diarize=true{}",
                    args.dg_model,
                    args.dg_diarize_model
                        .as_deref()
                        .map(|m| format!(" diarize_model={m}"))
                        .unwrap_or_default()
                );
                let summary = report::summarize("deepgram", &config, &turns, duration, wall);
                report::write_outputs(out_dir, "deepgram-mono", &turns, &summary)?;
                Ok(summary)
            }
        other => bail!("unknown provider: {other}"),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    load_dotenv();
    let args = parse_args()?;

    let decoded = audio::decode(&args.file)?;
    let duration = decoded.duration_secs();
    println!(
        "decoded {} — {:.1}s, {} channel(s), source rate {} Hz",
        args.file.display(),
        duration,
        decoded.channels.len(),
        decoded.source_rate
    );
    if matches!(args.pace, Pace::Realtime) {
        println!(
            "pace=realtime: each provider run will take ~{:.0} minutes of wall clock",
            duration / 60.0
        );
    }

    let stem = args
        .file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("run");
    let out_dir = args
        .out_dir
        .clone()
        .unwrap_or_else(|| Path::new("spike-out").join(stem));

    let mut summaries = Vec::new();
    let mut failures: Vec<String> = Vec::new();

    for provider in &args.providers {
        let result = run_provider(provider, &args, &decoded, duration, &out_dir).await;
        match result {
            Ok(summary) => summaries.push(summary),
            // One provider failing must not eat the other's results.
            Err(e) => {
                eprintln!("{provider} run FAILED: {e:#}");
                failures.push(provider.clone());
            }
        }
    }

    println!("\n=== results → {} ===", out_dir.display());
    for s in &summaries {
        println!(
            "{:14} {:40} utterances={:4} words={:5} speakers={:?} switches={} \
             latency p50={} p95={}",
            s.provider,
            s.config,
            s.utterances,
            s.words,
            s.speakers,
            s.speaker_switches,
            s.latency_p50_s
                .map(|v| format!("{v:.2}s"))
                .unwrap_or_else(|| "-".into()),
            s.latency_p95_s
                .map(|v| format!("{v:.2}s"))
                .unwrap_or_else(|| "-".into()),
        );
        for (spk, secs) in &s.talk_time_s {
            println!("    {spk}: {:.0}s talk time", secs);
        }
    }
    if !failures.is_empty() {
        println!("\nFAILED (results above are still valid): {}", failures.join(", "));
    }
    println!(
        "\nspike protocol reminders (docs/DIARIZATION_RESEARCH.md): check label \
         stability (does S2 stay S2?), speaker count vs reality, echo behavior, \
         and eyeball WER between the .txt transcripts on the same audio."
    );
    Ok(())
}

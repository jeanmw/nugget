//! nugget-eval — dev-only eval harness for live coach auto-selection
//! (Pass 3). Classifies prefixes of real past calls from the dogfood
//! SQLite DB against the full-transcript reference verdict (Study 1),
//! measures custom-mode matcher precision (Study 1b), and replays whole
//! calls through curated vs generated coach prompts (Study 2).
//!
//! Reuses the production prompt builders / parsers / routing / replay
//! windowing from `nugget_lib`; only the transport (direct Anthropic
//! API via ANTHROPIC_API_KEY) differs from the runtime.

mod backend;
mod corpus;
mod model;
mod report;
mod study1;
mod study2;
mod study3;
mod study4;

use std::path::PathBuf;

use anyhow::{Context, Result};

use nugget_lib::audit::classify::{CLASSIFY_SYSTEM_PROMPT, CLASSIFY_MAX_TOKENS};
use nugget_lib::coach::coach_loop::SYSTEM_PROMPT as DISCOVERY_COACH_PROMPT;
use nugget_lib::coach::custom_mode::CustomMode;
use nugget_lib::coach::selector::{candidates_from, MODE_MATCH_SYSTEM_PROMPT};
use nugget_lib::store::UtteranceRow;

use corpus::{SessionMeta, StoredClassification};

const HELP: &str = r#"nugget-eval — live coach auto-selection eval harness (dev only)

USAGE:
  nugget-eval --db <path> --out <dir> [options]
  nugget-eval --study 3 --from-csv <study1.csv> --out <dir>
  nugget-eval --study 4 --join --db <path> --out <dir> [--seeds <dir>]
  nugget-eval --study 4 --baseline --db <path> --out <dir> [--labels <path>]
  nugget-eval --study 4 --db <path> --out <dir> [--labels <path>]   (replay)

REQUIRED:
  --db <path>                  Path to a COPY of the local nugget SQLite DB
                               (not needed for --study 3 with --from-csv)
  --out <dir>                  Output directory (report, CSVs, caches)

OPTIONS:
  --study 1|2|3|4|all          Which studies to run (default: all).
                               Study 3 (revision-policy simulation) is a
                               pure replay of Study 1 verdicts — zero API
                               calls; standalone it needs --from-csv, and
                               "all" feeds it Study 1's in-memory results.
                               Study 4 (labeled nudge regression) is
                               standalone-only — never part of "all"
  --from-csv <path>            A prior run's study1.csv to re-simulate
                               (Study 3 only)
  --machine <name>             Study 4 --join: which machine's DB this is
                               (default: aylon). Seed entries hinted for
                               other machines are kept unresolved.
  --join                       Study 4: join the label seed files against
                               the DB, write <seeds>/labels.json, print
                               match/miss stats (zero API calls)
  --baseline                   Study 4: score the ORIGINAL persisted
                               nudges/cards straight from the DB against
                               the labels (zero API calls). Without --join
                               or --baseline, Study 4 REPLAYS the labeled
                               sessions through the current production
                               coach prompt (burns API tokens)
  --seeds <dir>                Study 4: seed-file directory (default:
                               <home>\Discovery\nudge-labels)
  --labels <path>              Study 4: merged labels JSON (default:
                               <seeds>\labels.json)
  --sessions id1,id2,...       Comma-separated session-id prefixes (8+ chars
                               recommended); default: auto-select
  --min-final-utterances N     Auto-select floor on finalized utterances
                               (default: 40)
  --min-duration-sec N         Auto-select floor on MAX(t_end) (default: 180)
  --max-sessions N             Auto-select cap (default: 40)
  --cutoffs a,b,c              Elapsed-seconds cutoffs (default:
                               30,60,90,120,180,300,420,600,900,1200);
                               the full transcript is always evaluated too
  --modes <path>               custom_modes.json (default:
                               <app-data>/com.nugget.app/custom_modes.json)
  --fetch-modes                Fetch saved modes from the backend using the
                               installed app's credentials instead of the
                               --modes file; caches to <out>/modes.json
  --model <id>                 Classify/matcher/replay model
                               (default: claude-haiku-4-5 — runtime parity)
  --concurrency N              Max in-flight API calls (default: 4)
  --study2-sessions N          Sessions to compare in Study 2 (default: 4)
  --compiled-dir <dir>         Cache dir for compiled generated modes
                               (default: <out>/compiled)
  --dry-run                    Print planned call counts + rough cost, then
                               exit without any API calls

ENVIRONMENT:
  ANTHROPIC_API_KEY            Required for real (non --dry-run) runs
  NUGGET_EVAL_BACKEND_URL      Backend base for compile / --fetch-modes
                               (default: https://api.nugget.rocks)
"#;

#[derive(Clone, Copy, PartialEq)]
enum Study {
    One,
    Two,
    Three,
    Four,
    All,
}

struct Config {
    db: Option<PathBuf>,
    out: PathBuf,
    study: Study,
    from_csv: Option<PathBuf>,
    join: bool,
    baseline: bool,
    machine: String,
    seeds: Option<PathBuf>,
    labels: Option<PathBuf>,
    sessions: Vec<String>,
    min_final_utterances: usize,
    min_duration_sec: f64,
    max_sessions: usize,
    cutoffs: Vec<u64>,
    modes_path: PathBuf,
    fetch_modes: bool,
    model: String,
    concurrency: usize,
    study2_sessions: usize,
    compiled_dir: Option<PathBuf>,
    dry_run: bool,
}

fn default_seeds_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    #[cfg(not(target_os = "windows"))]
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.unwrap_or_else(|| PathBuf::from("."))
        .join("Discovery")
        .join("nudge-labels")
}

fn default_modes_path() -> PathBuf {
    const APP_ID: &str = "com.nugget.app";
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local").join("share"))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(APP_ID).join("custom_modes.json")
}

fn parse_args() -> Result<Config> {
    let mut db = None;
    let mut out = None;
    let mut study = Study::All;
    let mut from_csv = None;
    let mut join = false;
    let mut baseline = false;
    let mut machine = "aylon".to_string();
    let mut seeds = None;
    let mut labels = None;
    let mut sessions = Vec::new();
    let mut min_final_utterances = 40usize;
    let mut min_duration_sec = 180.0f64;
    let mut max_sessions = 40usize;
    let mut cutoffs: Vec<u64> = vec![30, 60, 90, 120, 180, 300, 420, 600, 900, 1200];
    let mut modes_path = default_modes_path();
    let mut fetch_modes = false;
    let mut model = "claude-haiku-4-5".to_string();
    let mut concurrency = 4usize;
    let mut study2_sessions = 4usize;
    let mut compiled_dir = None;
    let mut dry_run = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| -> Result<String> {
            args.next()
                .with_context(|| format!("{name} requires a value"))
        };
        match arg.as_str() {
            "--help" | "-h" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "--db" => db = Some(PathBuf::from(value("--db")?)),
            "--out" => out = Some(PathBuf::from(value("--out")?)),
            "--study" => {
                study = match value("--study")?.as_str() {
                    "1" => Study::One,
                    "2" => Study::Two,
                    "3" => Study::Three,
                    "4" => Study::Four,
                    "all" => Study::All,
                    other => anyhow::bail!("--study must be 1, 2, 3, 4, or all (got '{other}')"),
                }
            }
            "--from-csv" => from_csv = Some(PathBuf::from(value("--from-csv")?)),
            "--join" => join = true,
            "--machine" => machine = value("--machine")?,
            "--baseline" => baseline = true,
            "--seeds" => seeds = Some(PathBuf::from(value("--seeds")?)),
            "--labels" => labels = Some(PathBuf::from(value("--labels")?)),
            "--sessions" => {
                sessions = value("--sessions")?
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            }
            "--min-final-utterances" => {
                min_final_utterances = value("--min-final-utterances")?
                    .parse()
                    .context("--min-final-utterances must be an integer")?
            }
            "--min-duration-sec" => {
                min_duration_sec = value("--min-duration-sec")?
                    .parse()
                    .context("--min-duration-sec must be a number")?
            }
            "--max-sessions" => {
                max_sessions = value("--max-sessions")?
                    .parse()
                    .context("--max-sessions must be an integer")?
            }
            "--cutoffs" => {
                cutoffs = value("--cutoffs")?
                    .split(',')
                    .map(|s| s.trim().parse::<u64>())
                    .collect::<Result<Vec<_>, _>>()
                    .context("--cutoffs must be comma-separated integers (seconds)")?;
            }
            "--modes" => modes_path = PathBuf::from(value("--modes")?),
            "--fetch-modes" => fetch_modes = true,
            "--model" => model = value("--model")?,
            "--concurrency" => {
                concurrency = value("--concurrency")?
                    .parse()
                    .context("--concurrency must be an integer")?
            }
            "--study2-sessions" => {
                study2_sessions = value("--study2-sessions")?
                    .parse()
                    .context("--study2-sessions must be an integer")?
            }
            "--compiled-dir" => compiled_dir = Some(PathBuf::from(value("--compiled-dir")?)),
            "--dry-run" => dry_run = true,
            other => anyhow::bail!("unknown argument '{other}' (see --help)"),
        }
    }

    cutoffs.sort_unstable();
    cutoffs.dedup();

    Ok(Config {
        db,
        out: out.context("--out is required (see --help)")?,
        study,
        from_csv,
        join,
        baseline,
        machine,
        seeds,
        labels,
        sessions,
        min_final_utterances,
        min_duration_sec,
        max_sessions,
        cutoffs,
        modes_path,
        fetch_modes,
        model,
        concurrency,
        study2_sessions,
        compiled_dir,
        dry_run,
    })
}

type CorpusEntry = (SessionMeta, Vec<UtteranceRow>, Option<StoredClassification>);

fn load_corpus(cfg: &Config, db: &std::path::Path) -> Result<Vec<CorpusEntry>> {
    let conn = corpus::open_readonly(db)?;
    let metas = if cfg.sessions.is_empty() {
        corpus::select_sessions(
            &conn,
            cfg.min_final_utterances,
            cfg.min_duration_sec,
            cfg.max_sessions,
        )?
    } else {
        corpus::sessions_by_prefixes(&conn, &cfg.sessions)?
    };
    let mut out = Vec::with_capacity(metas.len());
    for meta in metas {
        let rows = corpus::load_utterances(&conn, &meta.id)?;
        if rows.is_empty() {
            continue;
        }
        let p2 = corpus::stored_classification(&conn, &meta.id).unwrap_or(None);
        out.push((meta, rows, p2));
    }
    Ok(out)
}

/// Resolve the custom-mode list. `--fetch-modes` pulls from the backend
/// with the installed app's credentials and caches the MODE METADATA
/// (never credentials) to `<out>/modes.json`; otherwise the local file
/// is read. Failures degrade to an empty list with a report warning.
async fn load_modes(cfg: &Config, warnings: &mut Vec<String>) -> (Vec<CustomMode>, String) {
    if cfg.fetch_modes {
        match backend::load_creds() {
            Ok(creds) => match backend::fetch_custom_modes(&creds).await {
                Ok(modes) => {
                    let cache = cfg.out.join("modes.json");
                    let doc = serde_json::json!({ "modes": modes });
                    match serde_json::to_string_pretty(&doc)
                        .map_err(anyhow::Error::from)
                        .and_then(|s| std::fs::write(&cache, s).map_err(Into::into))
                    {
                        Ok(()) => {}
                        Err(e) => warnings
                            .push(format!("couldn't cache fetched modes to {}: {e}", cache.display())),
                    }
                    let note = format!(
                        "{} mode(s) fetched from backend (cached to {})",
                        modes.len(),
                        cache.display()
                    );
                    return (modes, note);
                }
                Err(e) => warnings.push(format!(
                    "--fetch-modes: backend fetch failed ({e:#}); falling back to {}",
                    cfg.modes_path.display()
                )),
            },
            Err(e) => warnings.push(format!(
                "--fetch-modes: installed-app credentials unavailable ({e:#}); \
                 falling back to {}",
                cfg.modes_path.display()
            )),
        }
    }
    match corpus::load_custom_modes(&cfg.modes_path) {
        Ok(modes) => {
            if modes.is_empty() {
                warnings.push(format!(
                    "no custom modes at {} — Study 1b (matcher precision) will not run",
                    cfg.modes_path.display()
                ));
            }
            let note = format!("{} mode(s) from {}", modes.len(), cfg.modes_path.display());
            (modes, note)
        }
        Err(e) => {
            warnings.push(format!("couldn't read modes file: {e:#} — continuing with none"));
            (Vec::new(), "0 modes (file unreadable)".to_string())
        }
    }
}

/// Very rough tokenizer stand-in for the dry-run estimate.
fn est_tokens(chars: usize) -> u64 {
    (chars / 4) as u64
}

async fn dry_run(cfg: &Config, sessions: &[CorpusEntry], modes_count: usize) -> Result<()> {
    println!("nugget-eval DRY RUN — no API calls will be made\n");
    println!("Sessions selected ({}):", sessions.len());
    for (meta, _, _) in sessions {
        println!(
            "  {}  {:<40}  mode={:<12} {}s transcript ({}s recorded), {} finals",
            &meta.id[..meta.id.len().min(8)],
            meta.title.chars().take(40).collect::<String>(),
            meta.mode,
            meta.last_t as u64,
            meta.duration_sec,
            meta.final_count,
        );
    }

    let mut classify_calls = 0u64;
    let mut classify_in = 0u64;
    let sys_toks = est_tokens(CLASSIFY_SYSTEM_PROMPT.len());
    if matches!(cfg.study, Study::One | Study::All) {
        for (meta, rows, _) in sessions {
            let mut datapoints = vec![rows.clone()];
            for c in study1::eligible_cutoffs(&cfg.cutoffs, rows, meta.last_t) {
                datapoints.push(study1::prefix_rows(rows, c));
            }
            for dp in datapoints {
                classify_calls += 1;
                classify_in += sys_toks
                    + est_tokens(
                        nugget_lib::audit::classify::build_classify_prompt(&dp).len(),
                    );
            }
        }
    }
    let classify_out = classify_calls * (CLASSIFY_MAX_TOKENS as u64 / 3);

    // Matcher calls only fire on Other@High verdicts, unknowable without
    // classifying — bound with the worst case.
    let matcher_max = if modes_count > 0 { classify_calls } else { 0 };
    let matcher_in = matcher_max * (est_tokens(MODE_MATCH_SYSTEM_PROMPT.len()) + 700);
    let matcher_out = matcher_max * 80;

    // Study 2: exact tick counts via a dry replay drive (no API calls);
    // which sessions get picked depends on verdicts, so estimate with the
    // longest ones.
    let mut replay_calls = 0u64;
    let mut s2_compiles = 0u64;
    if matches!(cfg.study, Study::Two | Study::All) {
        let mut by_len: Vec<&CorpusEntry> = sessions.iter().collect();
        by_len.sort_by(|a, b| b.0.final_count.cmp(&a.0.final_count));
        for (_, rows, _) in by_len.iter().take(cfg.study2_sessions) {
            let ticks = study2::count_ticks(rows).await as u64;
            replay_calls += ticks * 2; // both arms
            s2_compiles += 1;
        }
    }
    let replay_in = replay_calls * (est_tokens(DISCOVERY_COACH_PROMPT.len()) + 800);
    let replay_out = replay_calls * 100;

    let total_in = classify_in + matcher_in + replay_in;
    let total_out = classify_out + matcher_out + replay_out;
    // Haiku $1/MTok in, $5/MTok out; Opus compile ~$0.30 each.
    let haiku_cost = total_in as f64 / 1e6 + total_out as f64 * 5.0 / 1e6;
    let compile_cost = s2_compiles as f64 * 0.30;

    println!("\nPlanned calls:");
    if matches!(cfg.study, Study::One | Study::All) {
        println!(
            "  Study 1 : {classify_calls} classify call(s) (+ up to {matcher_max} matcher call(s) — only Other@High verdicts fire the matcher)"
        );
    }
    if matches!(cfg.study, Study::Two | Study::All) {
        println!(
            "  Study 2 : ~{replay_calls} replay tick call(s) across 2 arms x {} session(s) (estimated on the longest sessions; actual picks depend on verdicts), {s2_compiles} backend compile(s) (cached compiles are free on re-runs)",
            cfg.study2_sessions.min(sessions.len()),
        );
    }
    if cfg.study == Study::All {
        println!("  Study 3 : 0 API calls (pure revision-policy simulation over Study 1's verdicts)");
    }
    println!("\nRough cost (Haiku $1/MTok in, $5/MTok out; Opus compile ~$0.30 each):");
    println!("  ~{total_in} input tokens + ~{total_out} output tokens ≈ ${haiku_cost:.2}");
    if s2_compiles > 0 {
        println!("  + up to ${compile_cost:.2} in compiles");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    // Lib code logs via `tracing`; surface warnings on stderr so stdout
    // stays clean for the run summary.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let cfg = parse_args()?;

    // Study 4 is standalone-only (never part of "all"): --join and
    // --baseline are zero-API-call modes; the default replay mode burns
    // real tokens over the labeled sessions.
    if cfg.study == Study::Four {
        let db = cfg.db.clone().context("--db is required (see --help)")?;
        let seeds = cfg.seeds.clone().unwrap_or_else(default_seeds_dir);
        let labels = cfg.labels.clone().unwrap_or_else(|| seeds.join("labels.json"));
        // Replay resolves custom-mode prompts from a modes file; a dogfood
        // DB copy usually references modes that only exist on the backend,
        // so --fetch-modes is honored here too (fetched metadata cached to
        // <out>/modes.json). Unlike the other studies' load_modes, a fetch
        // failure is FATAL rather than degrading to the local file: a
        // replay against the wrong rulebook silently skips sessions and
        // burns real tokens producing a misleading diff.
        let mut modes_path = cfg.modes_path.clone();
        if cfg.fetch_modes {
            let creds = backend::load_creds()?;
            let modes = backend::fetch_custom_modes(&creds).await?;
            std::fs::create_dir_all(&cfg.out)?;
            let cache = cfg.out.join("modes.json");
            std::fs::write(&cache, serde_json::to_string_pretty(&serde_json::json!({ "modes": modes }))?)
                .with_context(|| format!("cache fetched modes to {}", cache.display()))?;
            println!("[study4] fetched {} mode(s) from backend (cached to {})", modes.len(), cache.display());
            modes_path = cache;
        }
        return study4::run(study4::S4Config {
            db,
            out: cfg.out.clone(),
            seeds,
            labels,
            join: cfg.join,
            baseline: cfg.baseline,
            machine: cfg.machine.clone(),
            sessions: cfg.sessions.clone(),
            modes_path,
            model: cfg.model.clone(),
            concurrency: cfg.concurrency,
            dry_run: cfg.dry_run,
        })
        .await;
    }

    // Standalone Study 3: a pure simulation over a prior run's verdicts —
    // no DB, no API key, zero API calls.
    if cfg.study == Study::Three {
        let Some(csv) = &cfg.from_csv else {
            anyhow::bail!(
                "--study 3 needs Study 1 verdicts to simulate over: either pass \
                 --from-csv <path to a prior run's study1.csv>, or run --study all \
                 so Study 3 consumes Study 1's in-memory results"
            );
        };
        if cfg.dry_run {
            println!("nugget-eval DRY RUN — Study 3 is a pure simulation: 0 API calls, no cost.");
            return Ok(());
        }
        return run_study3_standalone(&cfg, csv);
    }

    let db = cfg
        .db
        .clone()
        .context("--db is required (see --help)")?;
    let sessions = load_corpus(&cfg, &db)?;
    if sessions.is_empty() {
        anyhow::bail!(
            "no sessions matched the corpus filters (min-final-utterances {}, min-duration-sec {})",
            cfg.min_final_utterances,
            cfg.min_duration_sec
        );
    }

    if cfg.dry_run {
        // Modes affect only the matcher-call bound; read locally, never fetch.
        let modes_count = corpus::load_custom_modes(&cfg.modes_path)
            .map(|m| m.len())
            .unwrap_or(0);
        return dry_run(&cfg, &sessions, modes_count).await;
    }

    let api_key = std::env::var("ANTHROPIC_API_KEY").map_err(|_| {
        anyhow::anyhow!(
            "ANTHROPIC_API_KEY is not set. Real runs call the Anthropic API directly; \
             export the key or use --dry-run to preview call counts and cost."
        )
    })?;

    std::fs::create_dir_all(&cfg.out)
        .with_context(|| format!("create out dir {}", cfg.out.display()))?;
    let compiled_dir = cfg
        .compiled_dir
        .clone()
        .unwrap_or_else(|| cfg.out.join("compiled"));

    let mut warnings: Vec<String> = Vec::new();
    let (modes, modes_note) = load_modes(&cfg, &mut warnings).await;
    let candidates = candidates_from(&modes);

    let client = model::AnthropicClient::new(api_key, cfg.concurrency)?;

    let study1_evals = if matches!(cfg.study, Study::One | Study::All) {
        eprintln!(
            "[study1] classifying {} session(s) at {} cutoff(s) + full…",
            sessions.len(),
            cfg.cutoffs.len()
        );
        let evals = study1::run(&client, &cfg.model, &sessions, &candidates, &cfg.cutoffs).await;
        let csv_path = cfg.out.join("study1.csv");
        let n = report::write_study1_csv(&csv_path, &evals)?;
        eprintln!("[study1] wrote {n} datapoint row(s) to {}", csv_path.display());
        Some(evals)
    } else {
        None
    };

    let study2_sessions = if matches!(cfg.study, Study::Two | Study::All) {
        eprintln!("[study2] selecting up to {} curated@high session(s)…", cfg.study2_sessions);
        let results = study2::run(
            &client,
            &cfg.model,
            &sessions,
            study1_evals.as_deref(),
            &cfg.cutoffs,
            cfg.study2_sessions,
            &compiled_dir,
            &cfg.out,
        )
        .await;
        Some(results)
    } else {
        None
    };

    // Study 3 in an "all" run consumes Study 1's in-memory verdicts.
    let study3_out = if cfg.study == Study::All {
        study1_evals.as_deref().map(|evals| {
            let verdicts = study3::from_evals(evals);
            eprintln!(
                "[study3] simulating revision policies over {} session(s) (0 API calls)…",
                verdicts.len()
            );
            let out = study3::run(
                &verdicts,
                format!("in-memory Study 1 verdicts from this run ({} sessions)", verdicts.len()),
            );
            match report::write_study3_csv(&cfg.out.join("study3.csv"), &out) {
                Ok(n) => eprintln!("[study3] wrote {n} session x policy row(s) to study3.csv"),
                Err(e) => eprintln!("[study3] failed to write study3.csv: {e:#}"),
            }
            out
        })
    } else {
        None
    };

    let input_note = format!("sqlite db {}", db.display());
    let report_path = cfg.out.join("eval_report.md");
    report::write_report(
        &report_path,
        &report::ReportCtx {
            input_note: &input_note,
            model: &cfg.model,
            cutoffs: &cfg.cutoffs,
            sessions: &sessions,
            modes_note: &modes_note,
            modes_count: modes.len(),
            study1: study1_evals.as_deref(),
            study2: study2_sessions.as_deref(),
            study3: study3_out.as_ref(),
            warnings: &warnings,
            usage: client.usage_totals(),
        },
    )?;

    let (calls, tin, tout, retries) = client.usage_totals();
    println!("done — {calls} API call(s), {tin} in / {tout} out tokens, {retries} retried attempt(s)");
    println!("report: {}", report_path.display());
    if matches!(cfg.study, Study::One | Study::All) {
        println!("csv:    {}", cfg.out.join("study1.csv").display());
    }
    if study3_out.is_some() {
        println!("csv:    {}", cfg.out.join("study3.csv").display());
    }
    Ok(())
}

/// `--study 3 --from-csv …`: re-simulate a prior run's verdict sequences.
/// Deliberately synchronous and offline — no DB, no credentials, no API.
fn run_study3_standalone(cfg: &Config, csv: &std::path::Path) -> Result<()> {
    std::fs::create_dir_all(&cfg.out)
        .with_context(|| format!("create out dir {}", cfg.out.display()))?;

    let verdicts = study3::from_csv(csv)?;
    if verdicts.is_empty() {
        anyhow::bail!(
            "no usable verdict sequences in {} (no sessions with a parseable reference)",
            csv.display()
        );
    }
    eprintln!(
        "[study3] simulating revision policies over {} session(s) from {} (0 API calls)…",
        verdicts.len(),
        csv.display()
    );
    let out = study3::run(
        &verdicts,
        format!("replayed study1.csv at {} ({} sessions)", csv.display(), verdicts.len()),
    );

    let csv_path = cfg.out.join("study3.csv");
    let n = report::write_study3_csv(&csv_path, &out)?;

    let input_note = format!("study1.csv replay: {}", csv.display());
    let report_path = cfg.out.join("eval_report.md");
    report::write_report(
        &report_path,
        &report::ReportCtx {
            input_note: &input_note,
            model: &cfg.model,
            cutoffs: &cfg.cutoffs,
            sessions: &[],
            modes_note: "n/a (study 3 replay)",
            modes_count: 0,
            study1: None,
            study2: None,
            study3: Some(&out),
            warnings: &[],
            usage: (0, 0, 0, 0),
        },
    )?;

    println!("done — 0 API call(s) (pure simulation), {n} session x policy row(s)");
    println!("report: {}", report_path.display());
    println!("csv:    {}", csv_path.display());
    Ok(())
}

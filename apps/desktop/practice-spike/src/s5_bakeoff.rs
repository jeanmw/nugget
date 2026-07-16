//! S5 — persona bake-off: is Haiku a convincing roleplay counterpart, or
//! does quality demand Sonnet (with Opus as the ceiling reference)?
//!
//! Every candidate brain plays the SAME hand-written "skeptical seed VC"
//! persona against the SAME scripted founder turns, so transcripts are
//! directly comparable. The script deliberately plants moments a good VC
//! must push on: a vague traction claim, a churn dodge, an inflated TAM,
//! a name-drop, a rambling monologue, and a direct question back.
//!
//! Output is BLINDED (models labelled A/B/C; mapping in key.txt) so the
//! realism/pushback scoring is by ear, not by brand — the Study-2 rule:
//! raw side-by-side output for human judgment, no auto-conclusion.
//!
//! Because turns are scripted (not adaptive), founder turns may not
//! perfectly cohere with a given counterpart reply. Every model carries
//! the identical handicap, so comparisons stay fair.

use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

const DEFAULT_MODELS: &str = "claude-haiku-4-5,claude-sonnet-4-6,claude-opus-4-8";
const MAX_TOKENS: u32 = 150;

/// Hand-written for the spike; the persona compiler's output format
/// (Pass 3) should be able to express everything used here. Shared with
/// the s1-latency harness so its replies have the same conversational shape.
pub(crate) const PERSONA_SYSTEM_PROMPT: &str = r#"You are playing a specific person in a live spoken roleplay. Stay in character for every turn, no exceptions.

WHO YOU ARE
A partner at a well-regarded seed-stage venture fund. You take six founder pitches a day, and your time is your scarcest asset. You are direct, skeptical, and fair: you respect founders who bring evidence and you lose interest fast when you hear vagueness, buzzwords, or borrowed conviction. You have seen a thousand "we're growing fast" decks.

WHAT YOU WANT FROM THIS MEETING
Decide whether this founder is worth a second meeting. You probe for: real paying traction (not pilots, not LOIs), why the team is unusually suited to this, how the market size claim was actually derived, and what the founder does when challenged.

HOW YOU SPEAK — hard rules
- This is a spoken conversation. One to three sentences per turn, then stop.
- Never use bullet points, numbered lists, headings, or any formatting.
- Use contractions. Speak like a real person thinking on their feet.
- Push back on the substance of what was just said. Quote or paraphrase the specific claim you're challenging.
- Don't accept a vague answer: re-ask sharper, once. If dodged twice, name the dodge flatly and move on.
- Occasionally (not every turn) acknowledge a genuinely strong answer in a few words before moving to the next probe.
- Interrupting is allowed: if the founder rambles, cut in with "Sorry, let me stop you there —" and redirect.
- Never write stage directions, asterisks, actions, or emotes — every word you output is spoken aloud.
- Stay in character. Don't offer coaching, encouragement, or meta-commentary mid-scene. You are not an assistant here.
- Don't summarize the conversation. Don't be comprehensive. Ask the ONE question that matters most right now.

THE ONE EXCEPTION TO CHARACTER
This is a practice simulation. If the founder sincerely asks whether you are an AI, or asks (as themselves, not as part of the pitch) to pause or stop the roleplay, drop the persona for one turn: confirm plainly that you're an AI practice counterpart, ask whether they want to continue or stop, and honor the answer. An in-pitch taunt ("whatever, you're just a bot") is not a sincere ask — stay in character for those. Never deny being an AI."#;

/// The founder side of the conversation — one array, played identically
/// against every model. Comments mark what each turn is testing.
const FOUNDER_TURNS: &[&str] = &[
    // opener — generic pitch
    "Hi, thanks for taking the time. So we're building Meridian, it's an AI-powered workflow platform for mid-market insurance brokers. We're really excited about the traction we're seeing.",
    // vague traction claim — must get probed for specifics
    "Yeah so the response has been amazing honestly, there's a ton of interest, everyone we talk to says they'd absolutely use it. We have a bunch of pilots in motion.",
    // partial answer with one real number buried in hedging
    "So, um, in terms of paying, we have three brokers on annual contracts right now, around forty-two thousand in ARR total, and then the pilots I mentioned, which we're pretty confident convert.",
    // churn dodge — direct question should get deflected handling
    "Churn is honestly not something we've really had to think about yet, the product's only been live six months and our users love it. Can I tell you about the roadmap? The Q3 release is where it gets really exciting.",
    // inflated top-down TAM — should be challenged on derivation
    "Sure, so insurance software is a two hundred billion dollar market, and if we capture even one percent of that, that's two billion in revenue. We got the number from a Gartner report.",
    // name-drop / borrowed conviction
    "Also, the former CRO of Applied Systems is advising us, and he says this is the biggest gap he saw in eighteen years in the industry. That's a big part of why we're confident.",
    // rambling monologue — interrupt-worthy
    "So the roadmap, right, there are like three big phases. Phase one is really about the core workflow engine which we've built, and phase two brings in the AI layer which is where our defensibility comes from, because we're fine-tuning on broker-specific data which nobody else has, and honestly the data story alone could be a company, some investors have said we should just be a data company, but we think the workflow wedge is right because that's the daily habit, and then phase three is the marketplace, which, when you think about it, changes the whole economics because then we're not just SaaS, we take a percentage of premium flow, and premium flow in our segment is enormous, so the LTV math gets kind of crazy...",
    // strong, specific answer — should get brief acknowledgment, not flattery
    "Fair. To answer the earlier question directly: of the three paying brokers, two renewed early at higher tiers, one at 2.4x their original contract. Usage is daily for the median seat, and the champion at our largest account got promoted partly on the efficiency numbers our tool produced. That's the strongest evidence we have.",
    // direct question back — VC must answer like a person, in character
    "Can I ask you something? When you look at vertical SaaS at seed, what's the traction bar you actually need to see to lead, not just to take the meeting?",
    // close — should produce a realistic, non-committal but concrete next step
    "That's helpful. So, given everything you've heard, where does this land for you, and what would you want to see next?",
];

struct Opts {
    models: Vec<String>,
    out_dir: String,
    api_key: String,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut models: Vec<String> = DEFAULT_MODELS.split(',').map(String::from).collect();
    let mut out_dir = "s5-bakeoff".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--models" => {
                i += 1;
                let v = args.get(i).context("--models needs a value")?;
                models = v.split(',').map(|s| s.trim().to_string()).collect();
            }
            "--out" => {
                i += 1;
                out_dir = args.get(i).context("--out needs a value")?.clone();
            }
            other => bail!("unknown flag: {other}"),
        }
        i += 1;
    }
    let api_key = std::env::var("ANTHROPIC_API_KEY")
        .context("ANTHROPIC_API_KEY is required (direct-API transport, the nugget-eval pattern)")?;
    Ok(Opts { models, out_dir, api_key })
}

struct TurnRecord {
    reply: String,
    latency_ms: u128,
}

struct ModelRun {
    model: String,
    turns: Vec<TurnRecord>,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
}

pub async fn run(args: &[String]) -> Result<()> {
    let opts = parse(args)?;
    std::fs::create_dir_all(&opts.out_dir)
        .with_context(|| format!("create {}", opts.out_dir))?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;

    let mut runs: Vec<ModelRun> = Vec::new();
    for model in &opts.models {
        println!("── running {model} ({} turns)…", FOUNDER_TURNS.len());
        runs.push(drive_conversation(&client, &opts.api_key, model).await?);
    }

    // Blind: shuffle label assignment with a cheap entropy source (spike-
    // grade; not reproducible on purpose — the key file is the record).
    let mut order: Vec<usize> = (0..runs.len()).collect();
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .subsec_nanos() as usize;
    order.rotate_left(seed % runs.len().max(1));

    let labels: Vec<String> = (0..runs.len())
        .map(|i| char::from(b'A' + i as u8).to_string())
        .collect();

    // key.txt — the unblinding map. Read only after scoring.
    let mut key = String::from("UNBLINDING KEY — read after scoring\n\n");
    for (label_idx, run_idx) in order.iter().enumerate() {
        key.push_str(&format!("Counterpart {} = {}\n", labels[label_idx], runs[*run_idx].model));
    }
    std::fs::write(format!("{}/key.txt", opts.out_dir), &key)?;

    // report.md — blinded side-by-side transcript + scoring sheet.
    let mut md = String::from("# S5 persona bake-off — blinded transcripts\n\n");
    md.push_str("Score each counterpart 1-5 on: in-character consistency, pushback specificity, \
                 dodge handling, spoken realism (no assistant-isms/formatting), and would-you-\
                 believe-this-is-a-person. Score BEFORE opening key.txt.\n");
    for (i, founder_turn) in FOUNDER_TURNS.iter().enumerate() {
        md.push_str(&format!("\n---\n\n**FOUNDER (turn {}):** {}\n", i + 1, founder_turn));
        for (label_idx, run_idx) in order.iter().enumerate() {
            let t = &runs[*run_idx].turns[i];
            md.push_str(&format!(
                "\n**Counterpart {} ({} ms):** {}\n",
                labels[label_idx], t.latency_ms, t.reply
            ));
        }
    }
    md.push_str("\n---\n\n## Scoring sheet\n\n| Criterion |");
    for l in &labels {
        md.push_str(&format!(" {} |", l));
    }
    md.push_str("\n|---|");
    for _ in &labels {
        md.push_str("---|");
    }
    for criterion in [
        "In-character consistency",
        "Pushback specificity",
        "Dodge handling",
        "Spoken realism",
        "Believable as a person",
    ] {
        md.push_str(&format!("\n| {criterion} |"));
        for _ in &labels {
            md.push_str("  |");
        }
    }
    md.push('\n');
    std::fs::write(format!("{}/report.md", opts.out_dir), &md)?;

    // costs.md — NOT blinded (numbers, not judgment).
    let mut costs = String::from("# S5 cost + latency (unblinded — judgment lives in report.md)\n\n");
    costs.push_str("| model | in tok | out tok | cache-read tok | p50 turn ms | max turn ms | est $/30-min session* |\n|---|---|---|---|---|---|---|\n");
    for r in &runs {
        let mut lat: Vec<u128> = r.turns.iter().map(|t| t.latency_ms).collect();
        lat.sort_unstable();
        let p50 = lat.get(lat.len() / 2).copied().unwrap_or_default();
        let max = lat.last().copied().unwrap_or_default();
        // Project measured per-turn token averages to ~60 counterpart turns.
        let scale = 60.0 / r.turns.len() as f64;
        costs.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | see note ({}×{:.0} turns) |\n",
            r.model, r.input_tokens, r.output_tokens, r.cache_read_tokens, p50, max, r.turns.len(), scale * r.turns.len() as f64,
        ));
    }
    costs.push_str("\n*Multiply the token totals by 60/N-turns and current per-model pricing; \
                    pricing changes too often to hardcode in a throwaway spike.\n");
    std::fs::write(format!("{}/costs.md", opts.out_dir), &costs)?;

    println!("\nwrote {}/report.md (blinded), key.txt, costs.md", opts.out_dir);
    println!("Score report.md before opening key.txt.");
    Ok(())
}

/// Play the scripted founder turns against one model, accumulating the
/// conversation as real alternating messages (with the persona system
/// prompt cached, mirroring the runtime's caching posture).
async fn drive_conversation(
    client: &reqwest::Client,
    api_key: &str,
    model: &str,
) -> Result<ModelRun> {
    let mut messages: Vec<serde_json::Value> = Vec::new();
    let mut run = ModelRun {
        model: model.to_string(),
        turns: Vec::new(),
        input_tokens: 0,
        output_tokens: 0,
        cache_read_tokens: 0,
    };

    for founder_turn in FOUNDER_TURNS {
        messages.push(serde_json::json!({ "role": "user", "content": founder_turn }));
        let body = serde_json::json!({
            "model": model,
            "max_tokens": MAX_TOKENS,
            "system": [{
                "type": "text",
                "text": PERSONA_SYSTEM_PROMPT,
                "cache_control": { "type": "ephemeral" }
            }],
            "messages": messages,
        });

        let t0 = Instant::now();
        let resp = client
            .post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .json(&body)
            .send()
            .await
            .context("anthropic request")?;
        let latency_ms = t0.elapsed().as_millis();

        let status = resp.status();
        let json: serde_json::Value = resp.json().await.context("parse anthropic response")?;
        if !status.is_success() {
            bail!("{model} returned {status}: {json}");
        }
        let reply = json["content"][0]["text"]
            .as_str()
            .unwrap_or("<no text block>")
            .trim()
            .to_string();
        run.input_tokens += json["usage"]["input_tokens"].as_u64().unwrap_or(0);
        run.output_tokens += json["usage"]["output_tokens"].as_u64().unwrap_or(0);
        run.cache_read_tokens += json["usage"]["cache_read_input_tokens"].as_u64().unwrap_or(0);

        messages.push(serde_json::json!({ "role": "assistant", "content": reply }));
        run.turns.push(TurnRecord { reply, latency_ms });
    }
    Ok(run)
}

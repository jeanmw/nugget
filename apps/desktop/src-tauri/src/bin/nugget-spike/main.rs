//! nugget-spike — dev-only Practice Mode Pass-0 spike harness.
//!
//! Each subcommand answers one go/no-go question from the Practice Mode
//! plan before any pass is built. Throwaway by design (the `nugget-eval`
//! precedent): feature-gated out of every default build/test/bundle.

mod common;
mod s1_latency;
mod s2_tts;
mod s5_bakeoff;

use anyhow::Result;

const HELP: &str = r#"nugget-spike — Practice Mode Pass-0 spike harness (dev only)

USAGE:
  nugget-spike s1-latency [options]   Live cascade latency + endpointing harness (S1/S4)
  nugget-spike s2-tts [options]       Deepgram grant-token scope + Aura-2 TTS probe
  nugget-spike s5-bakeoff [options]   Blind persona bake-off across candidate brains

s1-latency — the full mic → Deepgram → LLM → Aura-2 → speakers loop with
every stage boundary timestamped. Speak; the counterpart answers; barge in
by talking over it. Ctrl+C prints p50/p95 commit→first-audio (gate: p50
≤800ms). Every Deepgram event lands in a CSV — run with --events-only at
several --endpointing values for the S4 false-split analysis. Running on
speakers doubles as S3a evidence (echo transcripts during playback = the
platform AEC did NOT cancel our own output).

  --endpointing <ms>           Deepgram endpointing (default 300)
  --utterance-end-ms <ms>      Deepgram utterance_end_ms (default 1000)
  --grace-ms <ms>              Commit grace when the turn LOOKS FINISHED
                               (terminal punctuation, default 600)
  --incomplete-grace-ms <ms>   Commit grace when it doesn't — mid-thought
                               pauses get room to continue (default 2500)
  --model <id>                 Counterpart brain (default claude-haiku-4-5)
  --llm-backend <url>          Route the LLM through <url>/v1/proxy/anthropic
                               (the TRUE latency path; use the Mode B local
                               stack). Without it: direct Anthropic via
                               ANTHROPIC_API_KEY, proxy hop NOT measured.
  --dg-token / --dg-backend / --install-id / --voice   As s2-tts
  --events-only                No LLM/TTS/playback; just log Deepgram events
  --no-barge-in                Disable barge-in (clean latency measurement)
  --csv <file>                 Event log path (default s1-events.csv)

Echo handling (learned from dogfood run 1 on speakers): SpeechStarted is
never a barge signal (speaker echo trips VAD constantly); mic transcripts
matching recently played counterpart text are dropped (echo_drop_* events)
so the counterpart can neither barge itself nor leak into your turns.
Barge-in = a ≥2-word NON-echo transcript while audio is in the ring, with
recent mic energy ≥ half the playback level (RMS dominance).

Turn-taking (learned from run 4, the pitch-practice run): a speech_final
that reads unfinished (no terminal punctuation / trailing connective)
waits --incomplete-grace-ms before committing, so thinking pauses aren't
turned into fragments; and the counterpart may answer any turn with
[PASS] (silence — logged as counterpart_pass), the correct mid-pitch
move for a real investor. Pure listening noises ("yeah", "mhm") during
playback are dropped; short real reactions ("Why?") are not.

s5-bakeoff — answers: is Haiku a convincing counterpart, or does quality
demand Sonnet (Opus = ceiling reference)? Plays a fixed scripted founder
pitch (vague traction, churn dodge, inflated TAM, name-drop, rambling
monologue, direct question back) against each model with the same
hand-written "skeptical seed VC" persona. Emits a BLINDED side-by-side
transcript + scoring sheet (report.md), the unblinding map (key.txt), and
per-model token/latency numbers (costs.md). Score before unblinding.

  --models a,b,c               Candidate model ids (default:
                               claude-haiku-4-5,claude-sonnet-4-6,claude-opus-4-8)
  --out <dir>                  Output directory (default: s5-bakeoff)
  ANTHROPIC_API_KEY            Required (direct-API transport, the
                               nugget-eval pattern)

s2-tts — answers: does the short-lived Deepgram grant token (the same
token-based auth the STT WebSocket uses) authenticate the Aura-2 TTS
WebSocket, and what is its time-to-first-audio? Also writes the synthesized
audio to a WAV so voice quality can be judged by ear.

  --token <access_token>       Use a pre-minted grant token directly
  --backend <url>              Mint a token via <url>/v1/deepgram/token
                               (works against `pnpm backend:dev` at
                               http://localhost:8787 when the install
                               allowlist gate is empty/disabled)
  --install-id <uuid>          X-Install-Id for --backend (default: random)
  --voice <model>              TTS voice model (default: aura-2-thalia-en)
  --text <sentence>            Sentence to synthesize (default: a fixed
                               ~12-word line so TTFB numbers are comparable)
  --out <file.wav>             Where to write the audio (default: s2-tts.wav)
  --listen-probe               Also open /v1/listen with the same token —
                               isolates "token invalid" from "token valid
                               but not scoped for /v1/speak"
  --rest-probe                 Also probe the REST POST /v1/speak endpoint

ENVIRONMENT:
  DEEPGRAM_API_KEY             Fallback when neither --token nor --backend
                               is given: mints a grant token directly via
                               POST /v1/auth/grant (requires Member+ key)

Exactly one auth source is used, priority: --token > --backend > env.

INSTALL AUTH: when minting via --backend / --dg-backend / --llm-backend,
requests default to the well-known spike install id
d0d6f00d-5e1f-4a11-8a55-9a9e00000001 (override with --install-id). The
backend 403s ids that aren't on its install_allowlist whenever that table
is non-empty (an empty allowlist IS the "auth disabled" dev state), so
allowlist the spike id once per environment:
  PUT /admin/installs/<id>  with  Authorization: Bearer $ADMIN_TOKEN
"#;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("s1-latency") => s1_latency::run(&args[1..]).await,
        Some("s2-tts") => s2_tts::run(&args[1..]).await,
        Some("s5-bakeoff") => s5_bakeoff::run(&args[1..]).await,
        Some("--help") | Some("-h") | None => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => {
            eprintln!("unknown subcommand: {other}\n");
            print!("{HELP}");
            std::process::exit(2);
        }
    }
}

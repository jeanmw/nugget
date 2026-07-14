//! nugget-spike — dev-only Practice Mode Pass-0 spike harness.
//!
//! Each subcommand answers one go/no-go question from the Practice Mode
//! plan before any pass is built. Throwaway by design (the `nugget-eval`
//! precedent): feature-gated out of every default build/test/bundle.

mod s2_tts;
mod s5_bakeoff;

use anyhow::Result;

const HELP: &str = r#"nugget-spike — Practice Mode Pass-0 spike harness (dev only)

USAGE:
  nugget-spike s2-tts [options]       Deepgram grant-token scope + Aura-2 TTS probe
  nugget-spike s5-bakeoff [options]   Blind persona bake-off across candidate brains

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
"#;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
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

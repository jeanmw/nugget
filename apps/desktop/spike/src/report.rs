use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

/// One speaker turn, normalized across providers.
#[derive(Debug, Clone, Serialize)]
pub struct Utt {
    pub speaker: String,
    pub text: String,
    pub t_start: f64,
    pub t_end: f64,
    /// Wall-clock seconds from "word was audible" (t_end in stream time) to
    /// "final transcript arrived". Only meaningful with --pace realtime.
    pub latency_s: Option<f64>,
}

/// Streaming word as parsed off the wire, before turn-grouping.
#[derive(Debug, Clone)]
pub struct Word {
    pub speaker: String,
    pub text: String,
    pub is_punctuation: bool,
    pub t_start: f64,
    pub t_end: f64,
    pub latency_s: Option<f64>,
}

/// Group words into speaker turns: split on speaker change or a >2s gap.
pub fn group_turns(words: &[Word]) -> Vec<Utt> {
    const GAP_SPLIT_S: f64 = 2.0;
    let mut turns: Vec<Utt> = Vec::new();
    for w in words {
        let split = match turns.last() {
            Some(t) => t.speaker != w.speaker || w.t_start - t.t_end > GAP_SPLIT_S,
            None => true,
        };
        // Punctuation belongs to whoever spoke last — never opens a turn.
        if split && !w.is_punctuation {
            turns.push(Utt {
                speaker: w.speaker.clone(),
                text: w.text.clone(),
                t_start: w.t_start,
                t_end: w.t_end,
                latency_s: w.latency_s,
            });
        } else if let Some(t) = turns.last_mut() {
            if w.is_punctuation {
                t.text.push_str(&w.text);
            } else {
                t.text.push(' ');
                t.text.push_str(&w.text);
            }
            t.t_end = t.t_end.max(w.t_end);
            t.latency_s = w.latency_s.or(t.latency_s);
        }
    }
    turns
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub provider: String,
    pub config: String,
    pub audio_duration_s: f64,
    pub wall_clock_s: f64,
    pub utterances: usize,
    pub words: usize,
    pub speakers: Vec<String>,
    pub speaker_switches: usize,
    pub talk_time_s: BTreeMap<String, f64>,
    pub latency_p50_s: Option<f64>,
    pub latency_p95_s: Option<f64>,
}

pub fn summarize(
    provider: &str,
    config: &str,
    turns: &[Utt],
    audio_duration_s: f64,
    wall_clock_s: f64,
) -> Summary {
    let mut talk_time: BTreeMap<String, f64> = BTreeMap::new();
    let mut speakers: Vec<String> = Vec::new();
    let mut switches = 0usize;
    for (i, t) in turns.iter().enumerate() {
        *talk_time.entry(t.speaker.clone()).or_default() += t.t_end - t.t_start;
        if !speakers.contains(&t.speaker) {
            speakers.push(t.speaker.clone());
        }
        if i > 0 && turns[i - 1].speaker != t.speaker {
            switches += 1;
        }
    }
    let mut latencies: Vec<f64> = turns.iter().filter_map(|t| t.latency_s).collect();
    latencies.sort_by(|a, b| a.total_cmp(b));
    let pct = |p: f64| -> Option<f64> {
        if latencies.is_empty() {
            None
        } else {
            let idx = ((latencies.len() as f64 - 1.0) * p).round() as usize;
            Some(latencies[idx])
        }
    };
    Summary {
        provider: provider.to_string(),
        config: config.to_string(),
        audio_duration_s,
        wall_clock_s,
        utterances: turns.len(),
        words: turns
            .iter()
            .map(|t| t.text.split_whitespace().count())
            .sum(),
        speakers,
        speaker_switches: switches,
        talk_time_s: talk_time,
        latency_p50_s: pct(0.5),
        latency_p95_s: pct(0.95),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(speaker: &str, text: &str, t: f64, punct: bool) -> Word {
        Word {
            speaker: speaker.into(),
            text: text.into(),
            is_punctuation: punct,
            t_start: t,
            t_end: t + 0.3,
            latency_s: None,
        }
    }

    #[test]
    fn groups_by_speaker_gap_and_punctuation() {
        let words = vec![
            w("S1", "hello", 0.0, false),
            w("S1", "there", 0.4, false),
            w("S1", ".", 0.7, true),
            w("S2", "hi", 1.0, false),
            // same speaker but a >2s gap → new turn
            w("S2", "anyway", 5.0, false),
        ];
        let turns = group_turns(&words);
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[0].text, "hello there.");
        assert_eq!(turns[1].speaker, "S2");
        assert_eq!(turns[2].text, "anyway");
    }

    #[test]
    fn leading_punctuation_never_opens_a_turn() {
        let words = vec![w("S1", ",", 0.0, true), w("S1", "so", 0.2, false)];
        let turns = group_turns(&words);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].text, "so");
    }
}

pub fn write_outputs(out_dir: &Path, name: &str, turns: &[Utt], summary: &Summary) -> Result<()> {
    std::fs::create_dir_all(out_dir)?;

    let mut jsonl = std::fs::File::create(out_dir.join(format!("{name}.jsonl")))?;
    for t in turns {
        writeln!(jsonl, "{}", serde_json::to_string(t)?)?;
    }

    let mut txt = std::fs::File::create(out_dir.join(format!("{name}.txt")))?;
    for t in turns {
        let m = (t.t_start / 60.0) as u64;
        let s = t.t_start % 60.0;
        writeln!(txt, "[{m:02}:{s:04.1}] {}: {}", t.speaker, t.text)?;
    }

    std::fs::write(
        out_dir.join(format!("{name}.summary.json")),
        serde_json::to_string_pretty(summary)?,
    )?;
    Ok(())
}

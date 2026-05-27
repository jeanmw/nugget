//! Per-install local storage for user-defined `CustomMode` payloads.
//!
//! Schema: `<app_data_dir>/custom_modes.json` containing a single
//! `{ "modes": [CustomMode, ...] }` object. Atomic write (tmp + rename)
//! so a crashed write can't leave a zero-byte file behind. No SQLite —
//! a JSON file is plenty here: O(low dozens) modes per install, full
//! list re-read on every mode-picker open, no concurrent writers.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::coach::custom_mode::CustomMode;

const FILENAME: &str = "custom_modes.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    modes: Vec<CustomMode>,
}

pub fn file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILENAME)
}

pub fn load_all(data_dir: &Path) -> Result<Vec<CustomMode>> {
    let path = file_path(data_dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(&path)
        .with_context(|| format!("reading {}", path.display()))?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_slice::<File>(&bytes) {
        Ok(f) => Ok(f.modes),
        Err(e) => {
            tracing::warn!(
                "{} exists but couldn't parse ({e}) — treating as empty. \
                 Any saved modes will be overwritten on the next save.",
                path.display()
            );
            Ok(Vec::new())
        }
    }
}

pub fn save_all(data_dir: &Path, modes: &[CustomMode]) -> Result<()> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("creating {}", data_dir.display()))?;
    let final_path = file_path(data_dir);
    let tmp_path = final_path.with_extension("json.tmp");
    let file = File {
        modes: modes.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&file).context("serializing custom modes")?;
    std::fs::write(&tmp_path, &bytes)
        .with_context(|| format!("writing {}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, &final_path).with_context(|| {
        format!(
            "renaming {} -> {}",
            tmp_path.display(),
            final_path.display()
        )
    })?;
    Ok(())
}

pub fn load_by_id(data_dir: &Path, id: &str) -> Result<Option<CustomMode>> {
    let all = load_all(data_dir)?;
    Ok(all.into_iter().find(|m| m.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coach::custom_mode::{
        IngestedUrl, MethodologyRule, ModeSource, RuleExample, RuleFamily, SharedTrigger,
    };

    fn fixture(id: &str, slug: &str) -> CustomMode {
        CustomMode {
            id: id.into(),
            slug: slug.into(),
            label: "VC Pitch Coach".into(),
            emoji: "💸".into(),
            accent_color: "#7c3aed".into(),
            persona: "Seed VC".into(),
            one_liner: "Catch hype, fuzzy TAM, FMF handwaving".into(),
            coach_rules: vec![MethodologyRule {
                id: "VC-01".into(),
                name: "TAM handwaving".into(),
                family: RuleFamily::PinToPast,
                trigger: "FOUNDER cites a TAM figure without source.".into(),
                examples: vec![RuleExample {
                    utterance: "market is $40B".into(),
                    why_flagged: "no source".into(),
                }],
                nudge_action: "Ask where the number comes from.".into(),
                emoji_default: "🔍".into(),
            }],
            guidance_focus: vec!["traction".into(), "team".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
            source: ModeSource {
                free_form_description: "...".into(),
                ingested_urls: vec![IngestedUrl {
                    url: "https://example.com".into(),
                    title: "ex".into(),
                    summary: "x".into(),
                    key_concepts: vec![],
                    fetched_at: 1_700_000_000_000,
                }],
                compiled_at: 1_700_000_000_000,
                compiler_model: "claude-sonnet-4-6".into(),
            },
            version: 1,
        }
    }

    #[test]
    fn load_all_on_missing_returns_empty() {
        let dir = tempfile::tempdir().unwrap();
        let got = load_all(dir.path()).unwrap();
        assert!(got.is_empty());
    }

    #[test]
    fn round_trip_save_load() {
        let dir = tempfile::tempdir().unwrap();
        let modes = vec![fixture("01HK1", "a"), fixture("01HK2", "b")];
        save_all(dir.path(), &modes).unwrap();
        let got = load_all(dir.path()).unwrap();
        assert_eq!(got, modes);
    }

    #[test]
    fn load_by_id_finds_existing() {
        let dir = tempfile::tempdir().unwrap();
        let modes = vec![fixture("01HK1", "a"), fixture("01HK2", "b")];
        save_all(dir.path(), &modes).unwrap();
        let got = load_by_id(dir.path(), "01HK2").unwrap().unwrap();
        assert_eq!(got.slug, "b");
    }

    #[test]
    fn load_by_id_missing_is_none() {
        let dir = tempfile::tempdir().unwrap();
        save_all(dir.path(), &[fixture("01HK1", "a")]).unwrap();
        assert!(load_by_id(dir.path(), "nope").unwrap().is_none());
    }

    #[test]
    fn save_is_atomic_via_tmpfile() {
        // Confirms the tmpfile is gone after a successful rename — the
        // user can't end up with both `custom_modes.json` and a stale
        // `custom_modes.json.tmp` lying around.
        let dir = tempfile::tempdir().unwrap();
        save_all(dir.path(), &[fixture("01HK1", "a")]).unwrap();
        let tmp = file_path(dir.path()).with_extension("json.tmp");
        assert!(!tmp.exists(), "tmp file should be gone after rename");
        assert!(file_path(dir.path()).exists());
    }

    #[test]
    fn corrupt_file_treated_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(file_path(dir.path()), b"not json").unwrap();
        let got = load_all(dir.path()).unwrap();
        assert!(got.is_empty());
    }
}

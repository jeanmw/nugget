//! Per-install local storage for user-defined `CustomMode` payloads.
//!
//! Schema: `<app_data_dir>/custom_modes.json` containing a single
//! `{ "modes": [CustomMode, ...] }` object. Atomic write (tmp + rename)
//! so a crashed write can't leave a zero-byte file behind. No SQLite —
//! a JSON file is plenty here: O(low dozens) modes per install, full
//! list re-read on every mode-picker open. Writes CAN race: the desktop
//! backend-sync fires cache write-throughs as fire-and-forget tasks, so
//! `save_all` uses a unique per-write tmp name (see below). The final
//! rename is last-write-wins, which is fine for a cache the backend is
//! the source of truth for.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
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
    // Unique per-write tmp name. Concurrent fire-and-forget write-throughs
    // would otherwise share `custom_modes.json.tmp`: one task renames it
    // away and the other's rename fails with ENOENT. pid + an atomic
    // counter guarantees a distinct source path per write.
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp_path = final_path.with_extension(format!(
        "json.tmp.{}.{}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed),
    ));
    let file = File {
        modes: modes.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&file).context("serializing custom modes")?;
    std::fs::write(&tmp_path, &bytes).with_context(|| format!("writing {}", tmp_path.display()))?;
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
        IngestedUrl, MethodologyRule, ModeSource, RuleExample, RuleFamily, RuleTarget,
        SharedTrigger,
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
                target: RuleTarget::User,
                lexical_match: None,
                    timer_match: None,
            }],
            guidance_focus: vec!["traction".into(), "team".into()],
            shared_triggers: vec![SharedTrigger::ComplimentWarmNoise],
            nudge_level: 3,
            user_label: None,
            counterpart_label: None,
            source: ModeSource {
                free_form_description: "...".into(),
                ingested_urls: vec![IngestedUrl {
                    url: "https://example.com".into(),
                    title: "ex".into(),
                    summary: "x".into(),
                    key_concepts: vec![],
                    fetched_at: 1_700_000_000_000,
                    insufficient_content: false,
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
        // Confirms no tmp file is left behind after a successful rename —
        // the user can't end up with `custom_modes.json` plus a stale
        // `custom_modes.json.tmp*` sibling. (tmp names are now unique per
        // write, so check that none remain rather than a fixed name.)
        let dir = tempfile::tempdir().unwrap();
        save_all(dir.path(), &[fixture("01HK1", "a")]).unwrap();
        let leftover_tmp = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .contains("custom_modes.json.tmp")
            });
        assert!(!leftover_tmp, "no tmp file should remain after rename");
        assert!(file_path(dir.path()).exists());
    }

    #[test]
    fn concurrent_saves_do_not_collide() {
        use std::sync::Arc;
        // Reproduces the fire-and-forget write-through race: many threads
        // writing the same cache file must not error on the tmp→final
        // rename (the old shared-tmp bug surfaced as ENOENT).
        let dir = Arc::new(tempfile::tempdir().unwrap());
        let handles: Vec<_> = (0..16)
            .map(|i| {
                let d = Arc::clone(&dir);
                std::thread::spawn(move || {
                    save_all(d.path(), &[fixture("01HK1", &format!("m{i}"))])
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap().expect("concurrent save must not error");
        }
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

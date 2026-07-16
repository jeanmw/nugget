//! Per-install local storage for user-authored `PracticePersona`
//! payloads — the write-through cache mirror of `custom_modes.rs`
//! (same atomic tmp+rename, same backend-is-source-of-truth
//! semantics, same fire-and-forget write-through race handling).
//! Archetype fixtures never live here: they're compiled into the
//! binary (`practice::persona::archetypes`), so this file holds only
//! what the user authored.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::practice::persona::PracticePersona;

const FILENAME: &str = "practice_personas.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    personas: Vec<PracticePersona>,
}

pub fn file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILENAME)
}

pub fn load_all(data_dir: &Path) -> Result<Vec<PracticePersona>> {
    let path = file_path(data_dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_slice::<File>(&bytes) {
        Ok(f) => Ok(f.personas),
        Err(e) => {
            tracing::warn!(
                "{} exists but couldn't parse ({e}) — treating as empty. \
                 Any saved personas will be overwritten on the next save.",
                path.display()
            );
            Ok(Vec::new())
        }
    }
}

pub fn save_all(data_dir: &Path, personas: &[PracticePersona]) -> Result<()> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("creating {}", data_dir.display()))?;
    let final_path = file_path(data_dir);
    // Unique per-write tmp name — see custom_modes.rs for why (concurrent
    // fire-and-forget write-throughs sharing one tmp path race on rename).
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp_path = final_path.with_extension(format!(
        "json.tmp.{}.{}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed),
    ));
    let file = File {
        personas: personas.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&file).context("serializing practice personas")?;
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

pub fn load_by_id(data_dir: &Path, id: &str) -> Result<Option<PracticePersona>> {
    let all = load_all(data_dir)?;
    Ok(all.into_iter().find(|p| p.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::practice::persona::PersonaSource;

    fn fixture(id: &str, label: &str) -> PracticePersona {
        PracticePersona {
            id: id.into(),
            label: label.into(),
            role: "CFO at a mid-market manufacturer".into(),
            voice: "aura-2-zeus-en".into(),
            prompt: "WHO YOU ARE\nA CFO who has killed twelve software purchases.".into(),
            modes: vec!["sales".into()],
            source: Some(PersonaSource {
                free_form_description: "a grumpy CFO".into(),
                compiled_at: 1_700_000_000_000,
                compiler_model: "claude-opus-4-8".into(),
            }),
        }
    }

    #[test]
    fn load_all_on_missing_returns_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_all(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn round_trip_save_load() {
        let dir = tempfile::tempdir().unwrap();
        let personas = vec![fixture("pp_1", "A"), fixture("pp_2", "B")];
        save_all(dir.path(), &personas).unwrap();
        assert_eq!(load_all(dir.path()).unwrap(), personas);
    }

    #[test]
    fn load_by_id_finds_existing_and_misses_absent() {
        let dir = tempfile::tempdir().unwrap();
        save_all(dir.path(), &[fixture("pp_1", "A"), fixture("pp_2", "B")]).unwrap();
        assert_eq!(load_by_id(dir.path(), "pp_2").unwrap().unwrap().label, "B");
        assert!(load_by_id(dir.path(), "pp_nope").unwrap().is_none());
    }

    #[test]
    fn corrupt_file_treated_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(file_path(dir.path()), b"not json").unwrap();
        assert!(load_all(dir.path()).unwrap().is_empty());
    }
}

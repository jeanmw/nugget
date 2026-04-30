use anyhow::{Context, Result};
use std::path::Path;
use tracing::{info, warn};

const LEGACY_APP_ID: &str = "com.discovery.app";
const NEW_APP_ID: &str = "com.nugget.app";
const LEGACY_DB_NAME: &str = "discovery.db";
const NEW_DB_NAME: &str = "nugget.db";
const KEYRING_USER: &str = "db-encryption-key";

/// One-time migration from the pre-rebrand `com.discovery.app` appdata
/// dir + keychain entry to the current `com.nugget.app` paths.
///
/// Idempotent and safe to call on every launch — it short-circuits as
/// soon as either (a) there's no legacy state to migrate, or (b) the
/// new dir already has a populated DB. After a successful run the
/// legacy dir is gone, so subsequent calls are a no-op.
///
/// The keyring entry is migrated *before* the dir rename: if the dir
/// move succeeds but the key copy fails, the encrypted DB at the new
/// path is unreadable. Doing the key first means the worst-case crash
/// leaves the legacy state intact for retry on next launch.
pub fn run(new_dir: &Path) -> Result<()> {
    let base = new_dir
        .parent()
        .context("app_data_dir has no parent — refusing to migrate")?;
    let legacy_dir = base.join(LEGACY_APP_ID);

    if !legacy_dir.exists() {
        return Ok(());
    }
    if new_dir.join(NEW_DB_NAME).exists() {
        // User already has populated nugget state — don't clobber.
        return Ok(());
    }

    info!(
        legacy = %legacy_dir.display(),
        new = %new_dir.display(),
        "rebrand: migrating legacy appdata"
    );

    if let Err(e) = migrate_keyring() {
        warn!(error = %e, "rebrand: keyring migration failed; if legacy DB is encrypted it will be unreadable");
    }

    if new_dir.exists() {
        // New dir was created by an earlier launch (e.g., logs/ written
        // before this migration shipped). Move legacy children in,
        // skipping any that already exist on the new side.
        for entry in std::fs::read_dir(&legacy_dir)? {
            let entry = entry?;
            let from = entry.path();
            let to = new_dir.join(entry.file_name());
            if to.exists() {
                continue;
            }
            std::fs::rename(&from, &to)
                .with_context(|| format!("rename {} → {}", from.display(), to.display()))?;
        }
        let _ = std::fs::remove_dir(&legacy_dir);
    } else {
        std::fs::rename(&legacy_dir, new_dir).with_context(|| {
            format!("rename {} → {}", legacy_dir.display(), new_dir.display())
        })?;
    }

    let old_db = new_dir.join(LEGACY_DB_NAME);
    let new_db = new_dir.join(NEW_DB_NAME);
    if old_db.exists() && !new_db.exists() {
        std::fs::rename(&old_db, &new_db)
            .with_context(|| format!("rename {} → {}", old_db.display(), new_db.display()))?;
    }

    info!("rebrand: legacy appdata migration complete");
    Ok(())
}

fn migrate_keyring() -> Result<()> {
    let legacy = keyring::Entry::new(LEGACY_APP_ID, KEYRING_USER)
        .context("open legacy keyring entry")?;
    let new =
        keyring::Entry::new(NEW_APP_ID, KEYRING_USER).context("open new keyring entry")?;

    if new.get_password().is_ok() {
        return Ok(());
    }

    let value = match legacy.get_password() {
        Ok(v) => v,
        Err(keyring::Error::NoEntry) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    new.set_password(&value)?;
    let _ = legacy.delete_credential();
    Ok(())
}

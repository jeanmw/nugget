//! Daily log files named by the LOCAL calendar date.
//!
//! tracing-appender's rolling writer names files by UTC date, which puts
//! every evening session's logs in "tomorrow's" file — Pass-1 practice
//! triage read the current-date file, found it stale, and burned a pass
//! believing the file appender wrote nothing (it didn't: the lines were
//! all in `nugget.<utc-tomorrow>.log`). Rolling on the local calendar
//! day makes `nugget.<today>.log` mean what a human checking logs
//! expects. Same filename shape and 7-file retention as before.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const PREFIX: &str = "nugget.";
const SUFFIX: &str = ".log";
const MAX_LOG_FILES: usize = 7;

/// `io::Write` sink for `tracing_appender::non_blocking` — the worker
/// thread owns it, so no locking is needed here.
pub struct LocalDailyFiles {
    dir: PathBuf,
    date: String,
    file: Option<File>,
}

impl LocalDailyFiles {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            date: String::new(),
            file: None,
        }
    }

    fn write_dated(&mut self, today: &str, buf: &[u8]) {
        if today != self.date || self.file.is_none() {
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir.join(format!("{PREFIX}{today}{SUFFIX}")))
                .ok();
            self.date = today.to_string();
            prune_old(&self.dir);
        }
        if let Some(f) = &mut self.file {
            // Best-effort: a failed line must not kill the log worker,
            // and logging from inside the log sink would recurse.
            let _ = f.write_all(buf);
        }
    }
}

impl Write for LocalDailyFiles {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        self.write_dated(&today, buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(f) = &mut self.file {
            let _ = f.flush();
        }
        Ok(())
    }
}

/// Keep the newest `MAX_LOG_FILES` `nugget.*.log` files. The date is
/// zero-padded ISO, so lexicographic order is chronological order.
fn prune_old(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut logs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(SUFFIX))
        })
        .collect();
    if logs.len() <= MAX_LOG_FILES {
        return;
    }
    logs.sort();
    for old in &logs[..logs.len() - MAX_LOG_FILES] {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_land_in_the_dated_file_and_roll_on_date_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = LocalDailyFiles::new(dir.path().to_path_buf());
        w.write_dated("2026-07-14", b"evening line\n");
        w.write_dated("2026-07-15", b"after midnight line\n");
        let day1 = std::fs::read_to_string(dir.path().join("nugget.2026-07-14.log")).unwrap();
        let day2 = std::fs::read_to_string(dir.path().join("nugget.2026-07-15.log")).unwrap();
        assert_eq!(day1, "evening line\n");
        assert_eq!(day2, "after midnight line\n");
    }

    #[test]
    fn reopening_appends_rather_than_truncates() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = LocalDailyFiles::new(dir.path().to_path_buf());
        w.write_dated("2026-07-14", b"first launch\n");
        let mut w2 = LocalDailyFiles::new(dir.path().to_path_buf());
        w2.write_dated("2026-07-14", b"second launch\n");
        let content = std::fs::read_to_string(dir.path().join("nugget.2026-07-14.log")).unwrap();
        assert_eq!(content, "first launch\nsecond launch\n");
    }

    #[test]
    fn prune_keeps_only_the_newest_seven() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = LocalDailyFiles::new(dir.path().to_path_buf());
        for day in 1..=9 {
            w.write_dated(&format!("2026-07-{day:02}"), b"x\n");
        }
        let mut names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 7, "old files pruned: {names:?}");
        assert_eq!(names.first().unwrap(), "nugget.2026-07-03.log");
        assert_eq!(names.last().unwrap(), "nugget.2026-07-09.log");
    }

    #[test]
    fn prune_ignores_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("practice-abc.log"), b"session events").unwrap();
        let mut w = LocalDailyFiles::new(dir.path().to_path_buf());
        for day in 1..=9 {
            w.write_dated(&format!("2026-07-{day:02}"), b"x\n");
        }
        assert!(
            dir.path().join("practice-abc.log").exists(),
            "per-session practice logs must never be pruned by the daily roller"
        );
    }
}

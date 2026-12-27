//! Whether an update proved it can open. The version that was replaced is
//! noted before the restart, and the note goes away once the new launcher has
//! drawn its page. Starts that never got that far add up, and the next one
//! offers the version that worked, before any window is needed.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::parse_semver;

/// Starts without a drawn page before the previous version is offered.
const FAILED_STARTS: u32 = 2;

#[derive(Serialize, Deserialize)]
struct Unproven {
    installed: String,
    previous: String,
    starts: u32,
}

fn note(base: &Path) -> PathBuf {
    base.join("updates").join("unproven.json")
}

fn write(base: &Path, unproven: &Unproven) -> Result<()> {
    let path = note(base);
    let dir = path.parent().context("Missing update directory")?;
    fs::create_dir_all(dir)?;
    let temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(temp.as_file(), unproven)?;
    temp.persist(path)?;
    Ok(())
}

pub(super) fn installed(base: &Path, previous: &str, installed: &str) -> Result<()> {
    write(base, &Unproven { installed: installed.to_owned(), previous: previous.to_owned(), starts: 0 })
        .context("Noting the version this update replaces")
}

/// The page is on screen, the player said no, or there is nothing to prove.
pub fn settled(base: &Path) {
    let _ = fs::remove_file(note(base));
}

/// Counts this start. Returns the version to go back to once `current` has
/// failed to open often enough. A note that cannot be read never blocks.
pub fn starting(base: &Path, current: &str) -> Option<String> {
    let text = fs::read_to_string(note(base)).ok()?;
    let mut unproven = match serde_json::from_str::<Unproven>(&text) {
        Ok(n) if n.installed == current && n.previous != current && parse_semver(&n.previous).is_some() => n,
        _ => {
            settled(base);
            return None;
        }
    };
    if unproven.starts >= FAILED_STARTS {
        return Some(unproven.previous);
    }
    unproven.starts += 1;
    // If the count cannot be kept it would never reach the limit: say nothing.
    let _ = write(base, &unproven);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_starts_without_a_page_offer_the_replaced_version() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(starting(dir.path(), "2.0.0"), None);
        installed(dir.path(), "1.0.0", "2.0.0").unwrap();
        assert_eq!(starting(dir.path(), "2.0.0"), None);
        assert_eq!(starting(dir.path(), "2.0.0"), None);
        assert_eq!(starting(dir.path(), "2.0.0").as_deref(), Some("1.0.0"));
        // Still offered if that attempt is cut short, until it is answered.
        assert_eq!(starting(dir.path(), "2.0.0").as_deref(), Some("1.0.0"));
        settled(dir.path());
        assert_eq!(starting(dir.path(), "2.0.0"), None);
    }

    #[test]
    fn a_page_on_screen_ends_the_watch() {
        let dir = tempfile::tempdir().unwrap();
        installed(dir.path(), "1.0.0", "2.0.0").unwrap();
        for _ in 0..2 {
            assert_eq!(starting(dir.path(), "2.0.0"), None);
        }
        settled(dir.path());
        for _ in 0..5 {
            assert_eq!(starting(dir.path(), "2.0.0"), None);
        }
    }

    #[test]
    fn a_note_about_another_version_or_a_damaged_one_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        installed(dir.path(), "1.0.0", "2.0.0").unwrap();
        // Replaced by hand with something else since.
        assert_eq!(starting(dir.path(), "2.1.0"), None);
        assert!(!note(dir.path()).exists());
        for text in ["", "{", r#"{"installed":"2.0.0","previous":"../x","starts":9}"#, r#"{"installed":"2.0.0","previous":"2.0.0","starts":9}"#] {
            fs::write(note(dir.path()), text).unwrap();
            assert_eq!(starting(dir.path(), "2.0.0"), None, "{text}");
            assert!(!note(dir.path()).exists());
        }
    }
}

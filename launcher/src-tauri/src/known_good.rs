//! The settings of the last game that went well, to go back to after a crash.
//!
//! A game that ended by itself without a failure, after [`LEAST`], proves the
//! settings it started with. They are kept as a profile file beside the
//! launcher's own: portable choices only, so going back changes no folder, no
//! mod and no key, and nothing of it is ever sent. Going back selects a profile
//! with them (`profiles::Action::Restore`) and keeps the one that was in use.
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use tauri::State;

use crate::{Launcher, config::Config, process::Kind, profiles, settings};

const FILE: &str = "last-good-settings.json";
/// Long enough to be past the menus and the first minutes of the world.
const LEAST: Duration = Duration::from_secs(10 * 60);

pub(crate) fn path(base: &Path) -> PathBuf {
    base.join(FILE)
}

/// What a game started with, until it has shown how it ends.
pub(crate) struct Trial {
    path: PathBuf,
    json: Vec<u8>,
    since: Instant,
}

impl Trial {
    /// Taken once `settings.ini` is final: a change made in the game later is
    /// not what this game proves.
    pub(crate) fn start(base: &Path, config: &Config, kind: Kind, now: Instant) -> Option<Self> {
        if kind != Kind::Play {
            return None;
        }
        // Not a reason to keep anyone from playing.
        let json = profiles::to_json(config.clone()).ok()?;
        Some(Self { path: path(base), json, since: now })
    }

    /// Whether the settings were kept.
    pub(crate) fn end(self, went_well: bool, now: Instant) -> bool {
        went_well
            && now.saturating_duration_since(self.since) >= LEAST
            && settings::atomic_write(&self.path, &self.json).is_ok()
    }
}

/// Whether there are settings to go back to that are not those in use.
#[tauri::command]
pub(crate) fn known_good(state: State<'_, Launcher>, config: Config) -> bool {
    let _lock = state.settings_io.lock().unwrap();
    differs(&state.base, config)
}

fn differs(base: &Path, config: Config) -> bool {
    let choices = |json: &[u8]| {
        let mut value: serde_json::Value = serde_json::from_slice(json).ok()?;
        value.as_object_mut()?.remove("name");
        Some(value)
    };
    // A file that a restore would refuse is not offered.
    if profiles::readable(&path(base)).is_err() {
        return false;
    }
    let Some(good) = std::fs::read(path(base)).ok().and_then(|json| choices(&json)) else {
        return false;
    };
    profiles::to_json(config).ok().and_then(|json| choices(&json)).is_some_and(|now| now != good)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Values;

    fn change(config: &Config, key: &str, value: &str) {
        settings::save(&config.paths.data_dir, &Values::from([(key.into(), value.into())])).unwrap();
    }

    fn mirrors(config: &Config) -> Option<String> {
        settings::load(&config.paths.data_dir).unwrap().get("mirror_quality").cloned()
    }

    fn setup() -> (tempfile::TempDir, Config) {
        let temp = tempfile::tempdir().unwrap();
        let mut config = Config::initial(temp.path());
        config.paths.data_dir = temp.path().join("data");
        std::fs::create_dir_all(&config.paths.data_dir).unwrap();
        config.save(temp.path()).unwrap();
        (temp, config)
    }

    fn play(base: &Path, config: &Config, minutes: u64, went_well: bool) -> bool {
        let now = Instant::now();
        Trial::start(base, config, Kind::Play, now)
            .unwrap()
            .end(went_well, now + Duration::from_secs(minutes * 60))
    }

    #[test]
    fn only_a_long_game_that_ended_well_proves_its_settings() {
        let (temp, config) = setup();
        let base = temp.path();
        assert!(!play(base, &config, 9, true), "too short");
        assert!(!play(base, &config, 60, false), "it failed");
        assert!(Trial::start(base, &config, Kind::Shaders, Instant::now()).is_none());
        assert!(!path(base).exists() && !differs(base, config.clone()));
        assert!(play(base, &config, 10, true));
        assert!(!differs(base, config.clone()), "the same settings are not offered");
        change(&config, "mirror_quality", "high");
        assert!(differs(base, config.clone()));
        // A failure later does not touch what is known to work.
        assert!(!play(base, &config, 60, false));
        assert!(differs(base, config));
    }

    #[test]
    fn a_change_made_during_the_game_is_not_what_it_proves() {
        let (temp, config) = setup();
        change(&config, "mirror_quality", "low");
        let now = Instant::now();
        let trial = Trial::start(temp.path(), &config, Kind::Play, now).unwrap();
        change(&config, "mirror_quality", "high");
        assert!(trial.end(true, now + LEAST));
        let (config, _) =
            profiles::edit(temp.path(), config, profiles::Action::Restore("Worked".into())).unwrap();
        assert_eq!(mirrors(&config).as_deref(), Some("low"));
    }

    #[test]
    fn going_back_keeps_the_settings_that_failed_and_reuses_its_profile() {
        let (temp, config) = setup();
        let base = temp.path();
        let restore = |config| profiles::edit(base, config, profiles::Action::Restore("Worked".into())).unwrap().0;
        change(&config, "mirror_quality", "low");
        assert!(play(base, &config, 30, true));
        change(&config, "mirror_quality", "high");

        let config = restore(config);
        assert_eq!((config.active_profile.as_str(), mirrors(&config).as_deref()), ("Worked", Some("low")));
        assert!(!differs(base, config.clone()));
        // The settings that failed are a profile to choose again.
        let failed = config.profiles.iter().find(|(_, p)| p.settings.get("mirror_quality").is_some_and(|v| v == "high"));
        let failed = failed.expect("kept").0.clone();

        let (config, _) = profiles::edit(base, config, profiles::Action::Select(failed)).unwrap();
        assert_eq!(mirrors(&config).as_deref(), Some("high"));
        // A second time chooses the profile made the first time.
        let config = restore(config);
        assert_eq!(config.active_profile, "Worked");
        assert_eq!(config.profiles.keys().filter(|k| k.starts_with("Worked")).count(), 0, "{:?}", config.profiles.keys());
        assert_eq!(mirrors(&config).as_deref(), Some("low"));
    }

    #[test]
    fn a_damaged_file_is_neither_offered_nor_applied() {
        let (temp, config) = setup();
        for bad in ["", "{", "[]", r#"{"name":"x","launch":{},"settings":{"unknown":"1"}}"#] {
            std::fs::write(path(temp.path()), bad).unwrap();
            assert!(!differs(temp.path(), config.clone()), "{bad}");
            let restore = profiles::Action::Restore("Worked".into());
            assert!(profiles::edit(temp.path(), config.clone(), restore).is_err(), "{bad}");
        }
        assert_eq!(Config::load(temp.path()).unwrap().active_profile, config.active_profile);
    }
}

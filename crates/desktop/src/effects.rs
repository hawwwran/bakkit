// SPDX-License-Identifier: AGPL-3.0-or-later
//! Carries out what [`crate::update`] asks for and brings back the
//! answer. Every call here may wait for the server, the keyring or the
//! disk, so the window runs them off the thread that draws; a test runs
//! them one after another.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use bakkit_agent::agent::{Request, StateDir};
use bakkit_core::{OsRandom, RECOVERY_WORD_COUNT, RandomSource};
use serde::{Deserialize, Serialize};

use crate::backend::Backend;
use crate::model::{LangChoice, ThemeChoice};
use crate::update::{Effect, Input, Settings};

/// The answer to an effect, or `None` for one that has none. The effects
/// that belong to the window itself (the two choosers, starting at login,
/// closing, quitting) are not carried out here.
pub fn perform(backend: &Backend, effect: Effect, now: i64) -> Option<Input> {
    Some(match effect {
        Effect::Request(request) => {
            let outcome = backend.request(request.clone());
            Input::Requested(request, outcome)
        }
        Effect::Nudge => {
            // Refused while the agent is being replaced or has ended:
            // then there is nobody to tell.
            let _ = backend.request(Request::CheckAccount);
            return None;
        }
        Effect::LoadFacts => Input::Facts(backend.account_facts()),
        Effect::LoadBackups => Input::Backups(backend.backups(now)),
        Effect::Probe { url, alias } => Input::Probed(backend.probe(&url, &alias)),
        Effect::NewWords => Input::NewWords {
            words: Backend::new_words(),
            positions: three_positions(&mut OsRandom),
        },
        Effect::Claim { url, alias, words } => Input::SetUp(backend.claim(&url, &alias, &words)),
        Effect::Enroll { url, alias, words } => Input::SetUp(backend.enroll(&url, &alias, &words)),
        Effect::Restore {
            version_ids,
            destination,
        } => Input::Restored(backend.restore(&version_ids, Path::new(&destination))),
        Effect::Owner {
            purpose,
            words,
            protection_days,
        } => {
            let outcome = backend.as_owner(&purpose, &words, protection_days);
            Input::Owner(purpose, outcome)
        }
        Effect::SaveSettings(settings) => {
            if let Err(error) = save_settings(backend.directory(), settings) {
                eprintln!("bakkit: the window's settings were not saved: {error}");
            }
            return None;
        }
        Effect::ChooseFolder
        | Effect::ChooseDestination
        | Effect::CopyWords(_)
        | Effect::StartAtLogin(_)
        | Effect::CloseWindow
        | Effect::Quit => {
            return None;
        }
    })
}

/// Three different places among the recovery words, in order.
fn three_positions(random: &mut dyn RandomSource) -> [usize; 3] {
    let mut places: Vec<usize> = (0..RECOVERY_WORD_COUNT).collect();
    let mut chosen = [0; 3];
    for slot in &mut chosen {
        let mut bytes = [0; 8];
        random.fill(&mut bytes);
        // The bias of the remainder is far below what a check of what
        // somebody wrote down could care about.
        let index = (u64::from_le_bytes(bytes) % places.len() as u64) as usize;
        *slot = places.swap_remove(index);
    }
    chosen.sort_unstable();
    chosen
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Stored {
    theme: String,
    language: String,
    close_explained: bool,
    start_at_login: Option<bool>,
}

fn settings_file(directory: &StateDir) -> PathBuf {
    directory.path().join("window.json")
}

/// The window's settings as they were saved; the defaults when there are
/// none or the file is not one this version wrote.
pub fn load_settings(directory: &StateDir) -> Settings {
    let stored: Stored = fs::read(settings_file(directory))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    Settings {
        theme: match stored.theme.as_str() {
            "light" => ThemeChoice::Light,
            "dark" => ThemeChoice::Dark,
            _ => ThemeChoice::System,
        },
        lang: match stored.language.as_str() {
            "en" => LangChoice::English,
            "cs" => LangChoice::Czech,
            _ => LangChoice::System,
        },
        close_explained: stored.close_explained,
        start_at_login: stored.start_at_login,
    }
}

fn save_settings(directory: &StateDir, settings: Settings) -> io::Result<()> {
    let stored = Stored {
        theme: match settings.theme {
            ThemeChoice::System => "system",
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
        }
        .to_owned(),
        language: match settings.lang {
            LangChoice::System => "system",
            LangChoice::English => "en",
            LangChoice::Czech => "cs",
        }
        .to_owned(),
        close_explained: settings.close_explained,
        start_at_login: settings.start_at_login,
    };
    let file = settings_file(directory);
    let temporary = file.with_extension("json.new");
    fs::write(
        &temporary,
        serde_json::to_vec_pretty(&stored).map_err(io::Error::other)?,
    )?;
    fs::rename(temporary, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts up, so that the test knows what it gets.
    struct Counting(u8);

    impl RandomSource for Counting {
        fn fill(&mut self, bytes: &mut [u8]) {
            bytes.fill(0);
            bytes[0] = self.0;
            self.0 = self.0.wrapping_add(7);
        }
    }

    #[test]
    fn the_three_positions_differ_and_are_in_order() {
        for start in 0..=255 {
            let [a, b, c] = three_positions(&mut Counting(start));
            assert!(a < b && b < c && c < RECOVERY_WORD_COUNT, "{a} {b} {c}");
        }
    }

    #[test]
    fn settings_come_back_as_they_were_saved() {
        let scratch = std::env::temp_dir().join(format!("bakkit-settings-{}", std::process::id()));
        fs::create_dir_all(&scratch).unwrap();
        let directory = StateDir::at(&scratch, &scratch);
        assert_eq!(load_settings(&directory), Settings::default());
        let settings = Settings {
            theme: ThemeChoice::Dark,
            lang: LangChoice::Czech,
            close_explained: true,
            start_at_login: Some(false),
        };
        save_settings(&directory, settings).unwrap();
        assert_eq!(load_settings(&directory), settings);
        fs::write(settings_file(&directory), b"not json").unwrap();
        assert_eq!(load_settings(&directory), Settings::default());
        fs::remove_dir_all(scratch).unwrap();
    }
}

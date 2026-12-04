// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting Bakkit at login (ADR 0014, section 7). In the Flatpak sandbox
//! the Background portal asks the user and writes the autostart entry
//! itself; a program installed outside the sandbox writes the XDG
//! autostart entry, `$XDG_CONFIG_HOME/autostart/<app id>.desktop`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use ashpd::desktop::ResponseError;
use ashpd::desktop::background::Background;

use crate::APP_ID;

/// Asks for Bakkit to be started at login as `bakkit-desktop arguments`,
/// or for it not to be. Returns whether it now starts at login: in the
/// sandbox the user may refuse, now or earlier in the desktop's settings.
/// `reason` is what the portal shows the user.
pub async fn start_at_login(
    on: bool,
    arguments: Vec<String>,
    reason: String,
) -> Result<bool, String> {
    if ashpd::is_sandboxed() {
        let command: Vec<String> = std::iter::once("bakkit-desktop".to_owned())
            .chain(arguments)
            .collect();
        let answer = Background::request()
            .reason(reason.as_str())
            .auto_start(on)
            .command(command)
            .send()
            .await
            .and_then(|request| request.response());
        return match answer {
            Ok(granted) => Ok(on && granted.auto_start()),
            // The portal answered, and not with a grant: the user said no,
            // now or before in the desktop's settings.
            Err(ashpd::Error::Response(ResponseError::Cancelled | ResponseError::Other)) if on => {
                Ok(false)
            }
            Err(error) => Err(error.to_string()),
        };
    }
    let directory = autostart_directory().ok_or("there is no home directory")?;
    let outcome = if on {
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        // Linux names a binary replaced while it runs "<path> (deleted)".
        if !program.is_file() {
            return Err(
                "this program was replaced or removed since it started; start Bakkit again".into(),
            );
        }
        write_entry(&directory, &program, &arguments)
    } else {
        remove_entry(&directory)
    };
    outcome.map(|()| on).map_err(|error| error.to_string())
}

/// Whether the autostart entry is there and on, outside the sandbox;
/// `None` inside it, where only the portal knows and does not say.
pub fn starts_at_login() -> Option<bool> {
    if ashpd::is_sandboxed() {
        return None;
    }
    let entry = fs::read_to_string(autostart_directory()?.join(entry_name()));
    Some(entry.is_ok_and(|entry| switched_on(&entry)))
}

/// The desktops' settings turn an entry off by writing into it, not by
/// removing it.
fn switched_on(entry: &str) -> bool {
    !entry.lines().any(|line| {
        matches!(
            line.trim(),
            "Hidden=true" | "X-GNOME-Autostart-enabled=false"
        )
    })
}

fn entry_name() -> String {
    format!("{APP_ID}.desktop")
}

fn autostart_directory() -> Option<PathBuf> {
    let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let config = match variable("XDG_CONFIG_HOME") {
        Some(directory) => PathBuf::from(directory),
        None => PathBuf::from(variable("HOME")?).join(".config"),
    };
    Some(config.join("autostart"))
}

fn write_entry(directory: &Path, program: &Path, arguments: &[String]) -> io::Result<()> {
    let program = program.to_str().filter(|path| {
        // Kept out rather than escaped: the rules for them differ between
        // the levels of the Desktop Entry format.
        !path
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\\' | '`' | '$' | '%'))
    });
    let program = program.ok_or_else(|| {
        io::Error::other("the program's path cannot be written into an autostart entry")
    })?;
    let mut exec = format!("\"{program}\"");
    for argument in arguments {
        exec.push(' ');
        exec.push_str(argument);
    }
    let entry = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Bakkit\n\
         Comment=Backs up the chosen folders from login on\n\
         Exec={exec}\n\
         Icon={APP_ID}\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n"
    );
    fs::create_dir_all(directory)?;
    let temporary = directory.join(format!(".{}.new", entry_name()));
    let mut file = fs::File::create(&temporary)?;
    file.write_all(entry.as_bytes())?;
    // On disk before the rename makes it the entry.
    file.sync_all()?;
    fs::rename(temporary, directory.join(entry_name()))
}

fn remove_entry(directory: &Path) -> io::Result<()> {
    match fs::remove_file(directory.join(entry_name())) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("bakkit-login-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        directory
    }

    #[test]
    fn the_entry_starts_the_program_in_the_background_and_goes_away_again() {
        let directory = scratch("entry");
        let program = Path::new("/home/jiří/My Programs/bakkit-desktop");
        let background = ["--background".to_owned()];
        write_entry(&directory, program, &background).unwrap();
        let entry = fs::read_to_string(directory.join("com.hawwwran.bakkit.desktop")).unwrap();
        assert!(
            entry.starts_with("[Desktop Entry]\nType=Application\n"),
            "{entry}"
        );
        assert!(
            entry.contains("\nExec=\"/home/jiří/My Programs/bakkit-desktop\" --background\n"),
            "{entry}"
        );
        assert!(switched_on(&entry));
        assert!(!switched_on(&format!("{entry}Hidden=true\n")));
        assert!(!switched_on(&entry.replace(
            "X-GNOME-Autostart-enabled=true",
            "X-GNOME-Autostart-enabled=false"
        )));
        // Written again, it is replaced, not doubled.
        write_entry(&directory, program, &background).unwrap();
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);

        remove_entry(&directory).unwrap();
        assert!(!directory.join("com.hawwwran.bakkit.desktop").exists());
        // Removing what is not there is no error.
        remove_entry(&directory).unwrap();
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_path_the_entry_cannot_carry_is_refused() {
        let directory = scratch("refused");
        for program in [
            "/opt/a\"b/bakkit-desktop",
            "/opt/$HOME/bakkit-desktop",
            "/opt/100%/bakkit-desktop",
        ] {
            assert!(
                write_entry(&directory, Path::new(program), &["--background".to_owned()]).is_err()
            );
        }
        assert!(!directory.exists());
    }
}

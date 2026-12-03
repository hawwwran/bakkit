// SPDX-License-Identifier: AGPL-3.0-or-later
//! M0 integration spike, not part of any release package.
//!
//! Exercises on a real desktop session what the plan must not assume: the
//! Secret portal (unattended key storage), the Background portal, portal
//! notifications, a StatusNotifier tray, and a folder grant from the file
//! chooser that survives a restart. Run it inside the Flatpak sandbox; outside
//! one the portals answer differently and prove nothing about the package.
//!
//! Each check prints one `check <name>: PASS|FAIL|SKIP <detail>` line. The
//! exit status is non-zero when any check fails. The secret itself is never
//! printed, only its length and a short one-way fingerprint, so that a run
//! after a re-login can show the secret is still the same one.

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use ashpd::desktop::background::Background;
use ashpd::desktop::file_chooser::SelectedFiles;
use ashpd::desktop::notification::{Notification, NotificationProxy};
use bakkit_platform_linux::APP_ID;
use ksni::TrayMethods;
use sha2::{Digest, Sha256};

const USAGE: &str = "\
Usage: bakkit-portal-spike [--tray-seconds N] [--expect-secret FINGERPRINT]
                           [--choose-folder | --check-folder PATH]
  --tray-seconds N             keep the tray icon up for N seconds (default 5)
  --expect-secret FINGERPRINT  after a restart: fail unless the app secret has
                               the fingerprint an earlier run printed
  --choose-folder              open the folder chooser and report the granted path
  --check-folder PATH          after a restart: check a previously granted path";

/// Upper bound for the recursive listing, so a huge folder cannot stall the spike.
const LISTING_LIMIT: usize = 10_000;

enum Outcome {
    Pass(String),
    Fail(String),
    Skip(String),
}

struct Report {
    failed: bool,
}

impl Report {
    fn record(&mut self, name: &str, outcome: Outcome) {
        let (label, detail) = match outcome {
            Outcome::Pass(detail) => ("PASS", detail),
            Outcome::Skip(detail) => ("SKIP", detail),
            Outcome::Fail(detail) => {
                self.failed = true;
                ("FAIL", detail)
            }
        };
        println!("check {name}: {label} {detail}");
    }
}

struct SpikeTray;

impl ksni::Tray for SpikeTray {
    // The spike's own ID, like its Flatpak ID: it must not pass for the real app.
    fn id(&self) -> String {
        format!("{APP_ID}.spike")
    }

    fn title(&self) -> String {
        "Bakkit".into()
    }

    // A stock themed icon: the symbolic tray derivative of the approved icon
    // is an M6 deliverable.
    fn icon_name(&self) -> String {
        "folder-symbolic".into()
    }
}

enum FolderAction {
    None,
    Choose,
    Check(String),
}

struct Options {
    tray_seconds: u64,
    expected_secret: Option<String>,
    folder: FolderAction,
}

fn parse_options() -> Option<Options> {
    let mut options = Options {
        tray_seconds: 5,
        expected_secret: None,
        folder: FolderAction::None,
    };
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--tray-seconds" => options.tray_seconds = arguments.next()?.parse().ok()?,
            "--expect-secret" => options.expected_secret = Some(arguments.next()?),
            "--choose-folder" => options.folder = FolderAction::Choose,
            "--check-folder" => options.folder = FolderAction::Check(arguments.next()?),
            _ => return None,
        }
    }
    Some(options)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let Some(options) = parse_options() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let mut report = Report { failed: false };

    let sandboxed = ashpd::is_sandboxed();
    report.record(
        "sandbox",
        if sandboxed {
            Outcome::Pass("running inside a sandbox".into())
        } else {
            Outcome::Skip("not sandboxed: results say nothing about the Flatpak package".into())
        },
    );
    report.record(
        "secret-portal",
        secret_portal(options.expected_secret.as_deref()).await,
    );
    report.record("background-portal", background_portal().await);
    report.record("notification-portal", notification_portal().await);
    report.record("tray", tray(sandboxed, options.tray_seconds).await);
    match options.folder {
        FolderAction::None => {}
        FolderAction::Choose => report.record("folder-grant", choose_folder().await),
        FolderAction::Check(path) => report.record("folder-regrant", list_folder(Path::new(&path))),
    }

    if report.failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The per-app secret must be the same on every retrieval, in this run and
/// after a re-login, or a key wrapped with it could not be unwrapped at the
/// next start.
async fn secret_portal(expected_fingerprint: Option<&str>) -> Outcome {
    let first = match ashpd::desktop::secret::retrieve().await {
        Ok(secret) => secret,
        Err(error) => return Outcome::Fail(format!("retrieve failed: {error}")),
    };
    let second = match ashpd::desktop::secret::retrieve().await {
        Ok(secret) => secret,
        Err(error) => return Outcome::Fail(format!("second retrieve failed: {error}")),
    };
    if first.is_empty() {
        return Outcome::Fail("portal returned an empty secret".into());
    }
    if first != second {
        return Outcome::Fail("two retrievals returned different secrets".into());
    }
    let fingerprint = secret_fingerprint(&first);
    match expected_fingerprint {
        Some(expected) if expected != fingerprint => Outcome::Fail(format!(
            "the secret changed since the earlier run: fingerprint {fingerprint}, expected {expected}"
        )),
        Some(_) => Outcome::Pass(format!(
            "same per-app secret as the earlier run ({} bytes, fingerprint {fingerprint})",
            first.len()
        )),
        None => Outcome::Pass(format!(
            "stable per-app secret of {} bytes, fingerprint {fingerprint}",
            first.len()
        )),
    }
}

/// Eight bytes of a domain-separated SHA-256: enough to tell two secrets
/// apart, useless for learning anything about one.
fn secret_fingerprint(secret: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"bakkit-portal-spike/secret-fingerprint\0");
    hasher.update(secret);
    hasher.finalize()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn background_portal() -> Outcome {
    let request = Background::request()
        .reason("Bakkit backs up your folders while its window is closed.")
        .auto_start(false)
        .send()
        .await;
    match request.and_then(|request| request.response()) {
        Ok(background) => Outcome::Pass(format!(
            "run_in_background={} auto_start={}",
            background.run_in_background(),
            background.auto_start()
        )),
        Err(error) => Outcome::Fail(format!("request failed: {error}")),
    }
}

async fn notification_portal() -> Outcome {
    let proxy = match NotificationProxy::new().await {
        Ok(proxy) => proxy,
        Err(error) => return Outcome::Fail(format!("portal unavailable: {error}")),
    };
    let notification = Notification::new("Bakkit portal spike")
        .body("Test notification from the M0 integration spike.");
    match proxy
        .add_notification("m0-portal-spike", notification)
        .await
    {
        Ok(()) => Outcome::Pass("notification accepted by the portal".into()),
        Err(error) => Outcome::Fail(format!("add_notification failed: {error}")),
    }
}

/// A missing tray host is a supported situation, not a failure: the desktop
/// falls back to launcher, window and notifications.
async fn tray(sandboxed: bool, seconds: u64) -> Outcome {
    // A sandboxed app cannot own the well-known StatusNotifierItem name.
    match SpikeTray.disable_dbus_name(sandboxed).spawn().await {
        Ok(handle) => {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            handle.shutdown().await;
            Outcome::Pass(format!(
                "registered with a StatusNotifier host for {seconds} s"
            ))
        }
        Err(error) => Outcome::Skip(format!("no usable StatusNotifier host: {error}")),
    }
}

async fn choose_folder() -> Outcome {
    let request = SelectedFiles::open_file()
        .title("Choose a folder for the Bakkit portal spike")
        .directory(true)
        .send()
        .await;
    let selection = match request.and_then(|request| request.response()) {
        Ok(selection) => selection,
        Err(error) => return Outcome::Fail(format!("folder chooser failed: {error}")),
    };
    let Some(uri) = selection.uris().first() else {
        return Outcome::Fail("folder chooser returned no folder".into());
    };
    let Some(path) = path_from_file_uri(uri.as_str()) else {
        return Outcome::Fail(format!("unexpected URI {uri}"));
    };
    println!("granted-path: {}", path.display());
    list_folder(&path)
}

/// The portal answers with a percent-encoded `file://` URI; a folder name
/// with a space or a non-ASCII letter is not usable as a path until decoded.
fn path_from_file_uri(uri: &str) -> Option<PathBuf> {
    let encoded = uri.strip_prefix("file://")?.as_bytes();
    if !encoded.starts_with(b"/") {
        return None; // a host part: not a local path
    }
    let mut decoded = Vec::with_capacity(encoded.len());
    let mut index = 0;
    while index < encoded.len() {
        if encoded[index] == b'%' {
            // from_str_radix alone would take "+f" for a number.
            let hex = encoded.get(index + 1..index + 3)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            decoded.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            index += 3;
        } else {
            decoded.push(encoded[index]);
            index += 1;
        }
    }
    Some(PathBuf::from(OsString::from_vec(decoded)))
}

fn list_folder(root: &Path) -> Outcome {
    let mut pending = vec![root.to_path_buf()];
    let mut files = 0usize;
    let mut folders = 0usize;
    while let Some(folder) = pending.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                return Outcome::Fail(format!("cannot list {}: {error}", folder.display()));
            }
        };
        folders += 1;
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(entry.path()),
                Ok(_) => files += 1,
                Err(error) => {
                    return Outcome::Fail(format!(
                        "cannot stat {}: {error}",
                        entry.path().display()
                    ));
                }
            }
            if files + folders + pending.len() > LISTING_LIMIT {
                return Outcome::Pass(format!(
                    "readable; listing stopped at {LISTING_LIMIT} entries"
                ));
            }
        }
    }
    Outcome::Pass(format!(
        "readable recursively: {folders} folders, {files} files"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_are_percent_decoded() {
        let decoded = |uri| path_from_file_uri(uri).map(|path| path.to_string_lossy().into_owned());
        assert_eq!(decoded("file:///home/u/docs"), Some("/home/u/docs".into()));
        assert_eq!(
            decoded("file:///home/u/My%20Folder"),
            Some("/home/u/My Folder".into())
        );
        assert_eq!(
            decoded("file:///home/u/Sta%C5%BEen%C3%A9"),
            Some("/home/u/Stažené".into())
        );
        assert_eq!(
            decoded("file:///run/user/1000/doc/ab12/100%25"),
            Some("/run/user/1000/doc/ab12/100%".into())
        );
    }

    #[test]
    fn other_uris_and_broken_escapes_are_refused() {
        for uri in [
            "https://example.org/x",
            "file://host/share",
            "file:///a%2",
            "file:///a%zz",
            "file:///a%+f",
            "/plain/path",
        ] {
            assert_eq!(path_from_file_uri(uri), None, "{uri}");
        }
    }

    #[test]
    fn the_fingerprint_tells_secrets_apart_without_containing_them() {
        let fingerprint = secret_fingerprint(&[7; 64]);
        assert_eq!(fingerprint.len(), 16);
        assert_eq!(fingerprint, secret_fingerprint(&[7; 64]));
        assert_ne!(fingerprint, secret_fingerprint(&[8; 64]));
        assert_ne!(fingerprint, "0707070707070707");
    }
}

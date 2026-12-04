// SPDX-License-Identifier: AGPL-3.0-or-later
//! The desktop's folder chooser, through the FileChooser portal. Inside a
//! sandbox the folder chosen is also the folder granted: the application
//! sees nothing the user did not pick here.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use ashpd::desktop::ResponseError;
use ashpd::desktop::file_chooser::SelectedFiles;

/// Asks for one folder. `Ok(None)` when the user dismissed the chooser;
/// an error when no chooser could be shown.
pub async fn choose_folder(title: &str) -> Result<Option<PathBuf>, String> {
    let request = SelectedFiles::open_file()
        .title(title)
        .directory(true)
        .send()
        .await;
    match request.and_then(|request| request.response()) {
        Ok(selection) => match selection.uris().first() {
            Some(uri) => path_from_file_uri(uri.as_str()).map(Some).ok_or_else(|| {
                format!("the chooser answered with {uri}, which is no local folder")
            }),
            None => Ok(None),
        },
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// The portal answers with a percent-encoded `file://` URI; a folder name
/// with a space or a non-ASCII letter is not usable as a path until decoded.
pub fn path_from_file_uri(uri: &str) -> Option<PathBuf> {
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
}

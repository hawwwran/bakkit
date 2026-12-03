// SPDX-License-Identifier: AGPL-3.0-or-later
//! The server address a user configures, validated once so the HTTP layer
//! never has to decide again whether a URL is safe to send requests to.

use std::fmt;
use std::net::IpAddr;

use ureq::http::Uri;

/// Whether plain HTTP to a loopback address is acceptable. Production always
/// uses [`LoopbackHttp::Refuse`]; only an explicit development switch allows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopbackHttp {
    Refuse,
    Allow,
}

/// Base URL of a Bakkit server, possibly in a subdirectory, without a
/// trailing slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerUrl {
    base: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerUrlError {
    NotAUrl,
    /// Secrets must never travel in a URL, so `user:password@host` is refused
    /// outright instead of being stripped silently.
    ContainsCredentials,
    ContainsQueryOrFragment,
    HttpsRequired,
    UnsupportedScheme(String),
}

impl ServerUrl {
    pub fn parse(input: &str, loopback_http: LoopbackHttp) -> Result<Self, ServerUrlError> {
        let trimmed = input.trim();
        // `Uri` drops the fragment while parsing, so look for it in the text.
        if trimmed.contains('#') {
            return Err(ServerUrlError::ContainsQueryOrFragment);
        }
        let uri: Uri = trimmed.parse().map_err(|_| ServerUrlError::NotAUrl)?;
        let (Some(scheme), Some(authority), Some(host)) =
            (uri.scheme_str(), uri.authority(), uri.host())
        else {
            return Err(ServerUrlError::NotAUrl);
        };
        if authority.as_str().contains('@') {
            return Err(ServerUrlError::ContainsCredentials);
        }
        if uri.query().is_some() {
            return Err(ServerUrlError::ContainsQueryOrFragment);
        }
        match scheme {
            "https" => {}
            "http" if loopback_http == LoopbackHttp::Allow && is_loopback(host) => {}
            "http" => return Err(ServerUrlError::HttpsRequired),
            other => return Err(ServerUrlError::UnsupportedScheme(other.to_owned())),
        }
        let path = uri.path().trim_end_matches('/');
        Ok(Self {
            base: format!("{scheme}://{authority}{path}"),
        })
    }

    /// URL of an API v1 endpoint, e.g. `endpoint("capabilities")`.
    pub fn endpoint(&self, path: &str) -> String {
        format!("{}/api/v1/{path}", self.base)
    }

    pub fn as_str(&self) -> &str {
        &self.base
    }
}

fn is_loopback(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    literal
        .parse::<IpAddr>()
        .is_ok_and(|address| address.is_loopback())
}

impl fmt::Display for ServerUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAUrl => f.write_str("not a complete URL such as https://example.org/bakkit"),
            Self::ContainsCredentials => {
                f.write_str("the server URL must not contain a user name or password")
            }
            Self::ContainsQueryOrFragment => {
                f.write_str("the server URL must not contain '?' or '#'")
            }
            Self::HttpsRequired => f.write_str("the server URL must use https"),
            Self::UnsupportedScheme(scheme) => {
                write!(f, "unsupported URL scheme {scheme:?}; use https")
            }
        }
    }
}

impl std::error::Error for ServerUrlError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str, loopback_http: LoopbackHttp) -> Result<String, ServerUrlError> {
        ServerUrl::parse(input, loopback_http).map(|url| url.as_str().to_owned())
    }

    #[test]
    fn https_urls_are_accepted_with_and_without_subdirectory() {
        assert_eq!(
            parse("https://example.org", LoopbackHttp::Refuse).unwrap(),
            "https://example.org"
        );
        assert_eq!(
            parse("https://example.org/", LoopbackHttp::Refuse).unwrap(),
            "https://example.org"
        );
        assert_eq!(
            parse(
                " https://example.org:8443/apps/bakkit/ ",
                LoopbackHttp::Refuse
            )
            .unwrap(),
            "https://example.org:8443/apps/bakkit"
        );
    }

    #[test]
    fn endpoints_keep_the_subdirectory() {
        let url =
            ServerUrl::parse("https://example.org/apps/bakkit/", LoopbackHttp::Refuse).unwrap();
        assert_eq!(
            url.endpoint("capabilities"),
            "https://example.org/apps/bakkit/api/v1/capabilities"
        );
    }

    #[test]
    fn plain_http_is_refused_by_default_even_on_loopback() {
        for input in [
            "http://example.org",
            "http://127.0.0.1:8080",
            "http://localhost",
            "http://[::1]:8080",
        ] {
            assert_eq!(
                parse(input, LoopbackHttp::Refuse),
                Err(ServerUrlError::HttpsRequired),
                "{input}"
            );
        }
    }

    #[test]
    fn development_mode_allows_http_only_to_loopback() {
        for input in [
            "http://127.0.0.1:8080",
            "http://127.8.9.10",
            "http://localhost:8080/x",
            "http://[::1]:8080",
        ] {
            assert!(parse(input, LoopbackHttp::Allow).is_ok(), "{input}");
        }
        for input in [
            "http://example.org",
            "http://192.168.1.10",
            "http://localhost.example.org",
            "http://127.0.0.1.example.org",
        ] {
            assert_eq!(
                parse(input, LoopbackHttp::Allow),
                Err(ServerUrlError::HttpsRequired),
                "{input}"
            );
        }
    }

    #[test]
    fn credentials_query_and_fragment_are_refused() {
        assert_eq!(
            parse("https://user:secret@example.org", LoopbackHttp::Refuse),
            Err(ServerUrlError::ContainsCredentials)
        );
        assert_eq!(
            parse("https://example.org/?phrase=abc", LoopbackHttp::Refuse),
            Err(ServerUrlError::ContainsQueryOrFragment)
        );
        assert_eq!(
            parse("https://example.org/#phrase", LoopbackHttp::Refuse),
            Err(ServerUrlError::ContainsQueryOrFragment)
        );
    }

    #[test]
    fn other_schemes_and_relative_input_are_refused() {
        assert_eq!(
            parse("ftp://example.org", LoopbackHttp::Allow),
            Err(ServerUrlError::UnsupportedScheme("ftp".into()))
        );
        assert_eq!(
            parse("example.org/bakkit", LoopbackHttp::Allow),
            Err(ServerUrlError::NotAUrl)
        );
        assert_eq!(parse("", LoopbackHttp::Allow), Err(ServerUrlError::NotAUrl));
    }
}

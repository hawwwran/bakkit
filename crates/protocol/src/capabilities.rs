// SPDX-License-Identifier: AGPL-3.0-or-later
//! `GET /api/v1/capabilities`: what a server offers, read before any secret
//! or account detail is sent to it.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{API_VERSION, SIGNATURE_ALGORITHM};

const PRODUCT: &str = "bakkit";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub product: String,
    pub server_id: String,
    pub api_versions: Vec<u32>,
    pub repository_formats: Vec<u32>,
    pub signature_algorithms: Vec<String>,
    pub policy: ServerPolicy,
}

/// Server-side policy a client displays read-only and can never change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerPolicy {
    pub deletion_protection_days: u32,
}

/// Why this build must not talk to a server any further.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incompatibility {
    NotBakkit { product: String },
    ApiVersion { offered: Vec<u32> },
    RepositoryFormat { wanted: u32, offered: Vec<u32> },
    SignatureAlgorithm { offered: Vec<String> },
}

impl Capabilities {
    /// Fails on the first mismatch instead of falling back to anything the
    /// server offers: an unknown version must be reported, never guessed at.
    pub fn check_compatible(&self, repository_format: u32) -> Result<(), Incompatibility> {
        if self.product != PRODUCT {
            return Err(Incompatibility::NotBakkit {
                product: self.product.clone(),
            });
        }
        if !self.api_versions.contains(&API_VERSION) {
            return Err(Incompatibility::ApiVersion {
                offered: self.api_versions.clone(),
            });
        }
        if !self.repository_formats.contains(&repository_format) {
            return Err(Incompatibility::RepositoryFormat {
                wanted: repository_format,
                offered: self.repository_formats.clone(),
            });
        }
        if !self
            .signature_algorithms
            .iter()
            .any(|algorithm| algorithm == SIGNATURE_ALGORITHM)
        {
            return Err(Incompatibility::SignatureAlgorithm {
                offered: self.signature_algorithms.clone(),
            });
        }
        Ok(())
    }
}

impl fmt::Display for Incompatibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBakkit { product } => {
                write!(
                    f,
                    "the server identifies itself as {product:?}, not as a Bakkit server"
                )
            }
            Self::ApiVersion { offered } => write!(
                f,
                "the server speaks API versions {offered:?}; this build needs version {API_VERSION}"
            ),
            Self::RepositoryFormat { wanted, offered } => write!(
                f,
                "the server stores repository formats {offered:?}; this build needs format {wanted}"
            ),
            Self::SignatureAlgorithm { offered } => write!(
                f,
                "the server accepts signatures {offered:?}; this build signs with {SIGNATURE_ALGORITHM}"
            ),
        }
    }
}

impl std::error::Error for Incompatibility {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same file the PHP server test compares its real response against.
    const FIXTURE: &str = include_str!("../../../fixtures/protocol/capabilities-v1.json");

    fn fixture() -> Capabilities {
        serde_json::from_str(FIXTURE).expect("fixture parses")
    }

    #[test]
    fn fixture_has_the_documented_shape_and_is_compatible() {
        let capabilities = fixture();
        assert_eq!(capabilities.product, "bakkit");
        assert_eq!(capabilities.server_id, "srv_fixture0000000000000000000000");
        assert_eq!(capabilities.api_versions, [1]);
        assert_eq!(capabilities.repository_formats, [1]);
        assert_eq!(capabilities.signature_algorithms, ["ed25519"]);
        assert_eq!(capabilities.policy.deletion_protection_days, 30);
        assert_eq!(capabilities.check_compatible(1), Ok(()));
    }

    #[test]
    fn another_product_is_rejected() {
        let mut capabilities = fixture();
        capabilities.product = "other".into();
        assert_eq!(
            capabilities.check_compatible(1),
            Err(Incompatibility::NotBakkit {
                product: "other".into()
            })
        );
    }

    #[test]
    fn unknown_api_version_is_rejected() {
        let mut capabilities = fixture();
        capabilities.api_versions = vec![2, 3];
        assert_eq!(
            capabilities.check_compatible(1),
            Err(Incompatibility::ApiVersion {
                offered: vec![2, 3]
            })
        );
    }

    #[test]
    fn unknown_repository_format_is_rejected() {
        let capabilities = fixture();
        assert_eq!(
            capabilities.check_compatible(2),
            Err(Incompatibility::RepositoryFormat {
                wanted: 2,
                offered: vec![1]
            })
        );
    }

    #[test]
    fn missing_ed25519_is_rejected() {
        let mut capabilities = fixture();
        capabilities.signature_algorithms = vec!["ml-dsa-65".into()];
        assert_eq!(
            capabilities.check_compatible(1),
            Err(Incompatibility::SignatureAlgorithm {
                offered: vec!["ml-dsa-65".into()]
            })
        );
    }

    #[test]
    fn a_response_without_policy_does_not_parse() {
        let without_policy = FIXTURE.replace("\"deletion_protection_days\": 30", "");
        assert!(serde_json::from_str::<Capabilities>(&without_policy).is_err());
    }

    #[test]
    fn unknown_fields_are_ignored_for_forward_compatibility() {
        let extended = FIXTURE.replacen('{', "{\"future_field\": true,", 1);
        assert_eq!(
            serde_json::from_str::<Capabilities>(&extended).unwrap(),
            fixture()
        );
    }
}

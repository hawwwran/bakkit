# License texts for crates that ship none

A few crates declare their license in `Cargo.toml` and include no license
file in the package. `scripts/sbom` puts the standard text of the declared
license into THIRD_PARTY_NOTICES for them, from this directory.

The texts are those of the SPDX License List, release v3.29.0
(https://github.com/spdx/license-list-data, `text/<id>.txt`), unchanged.
The MIT text has a placeholder for the copyright line; the notices put the
crate's authors from its `Cargo.toml` there.

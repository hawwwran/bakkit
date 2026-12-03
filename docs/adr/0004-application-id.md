# ADR 0004: Application ID

Status: accepted (2026-12-03). Settles the "final publisher namespace" gate.

## Decision

The reverse-DNS application ID is `com.hawwwran.bakkit`, all lowercase. It is
the Flatpak ID, the `.desktop` and icon file name, the Wayland `app_id` and
the base of any D-Bus name. The constant lives in
`bakkit_platform_linux::APP_ID`; nothing else spells the ID out.

The M0 portal spike is packaged as `com.hawwwran.bakkit.spike` so that its
keyring secret and portal permissions are not the real application's.

## Reason

The plan requires an ID derived from a namespace the publisher controls and
forbids inventing domain ownership. The owner's personal projects are
published under `com.hawwwran.*`.

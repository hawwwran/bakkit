# ADR 0006: HTTP client and redirect policy

Status: accepted (2026-12-03).

## Decision

- The agent and the CLI use `ureq` (blocking, rustls). Uploads are bounded
  chunk requests driven by worker threads, which needs no async runtime, and
  the dependency graph stays small. Only `bakkit-agent` talks HTTP.
- A server URL must be `https`. Plain `http` is accepted only for a loopback
  host and only when the caller passes the explicit development switch
  (`bakkit capabilities --allow-loopback-http`).
- A server URL with a user name, password, query or fragment is refused:
  secrets must never travel in a URL.
- Redirects are never followed. A redirect is reported with its target and the
  user reconnects explicitly. This is stricter than "no cross-origin
  redirects" and is what acceptance test A09 will assert.
- Every response body is read with a size limit.

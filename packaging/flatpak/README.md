# Flatpak packaging

Only the M0 portal spike is here so far. The application package is M8.

## Portal spike (manual checks `M0-PORTAL-*`)

The spike answers gate G4: do the portals Bakkit depends on work from inside
the Flatpak sandbox on a given desktop. It must run in a real session, and it
leaves traces in that session: a keyring entry for the spike's app secret, a
background permission, one test notification and a tray icon for a few
seconds. Run it yourself when it suits you; nothing runs it automatically.

Build and install for the current user:

```bash
cargo build --locked -j 2 --release -p bakkit-platform-linux --bin bakkit-portal-spike
flatpak run org.flatpak.Builder --user --install --force-clean \
    --state-dir=target/flatpak/state target/flatpak/build \
    packaging/flatpak/com.hawwwran.bakkit.spike.yaml
```

Run 1, with the keyring unlocked. Choose a folder with a few subfolders when
the chooser opens, and note the `granted-path:` line:

```bash
flatpak run com.hawwwran.bakkit.spike --choose-folder
```

Run 2, after logging out and in again (or rebooting), with the path and the
secret fingerprint that run 1 printed:

```bash
flatpak run com.hawwwran.bakkit.spike --expect-secret <fingerprint> --check-folder '<granted-path>'
```

Record both outputs, the desktop and its version, and whether a tray icon and
a notification were visible, in `docs/evidence/M0.md`, then set the matching
check in `docs/evidence/manual-checks.toml` to `passed`. A `SKIP tray` line
with the reason is a valid result on a desktop without a tray host.

What a good result looks like:

- `secret-portal: PASS` both times, without typing anything, and in run 2
  with "same per-app secret as the earlier run": this is what lets the agent
  start unattended and unwrap its keys after a re-login. The fingerprint is a
  one-way hash of the spike's own secret, safe to paste into the evidence.
- `folder-grant: PASS` in run 1 and `folder-regrant: PASS` in run 2: the
  grant survived the restart and covers subfolders.
- `background-portal: PASS run_in_background=true`.

Remove the spike and its data afterwards:

```bash
flatpak uninstall --user --delete-data com.hawwwran.bakkit.spike
```

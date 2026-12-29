# apple-watch-unlock

Unlock your Linux desktop session when your Apple Watch is nearby and unlocked.
The daemon is written in Rust and runs as an **unprivileged systemd user service**.

## Features

- Continuous Bluetooth LE discovery through BlueZ D-Bus.
- Additional discovery refresh when **GNOME/Wayland turns the screen on** (`org.gnome.Mutter.DisplayConfig.PowerSaveMode = 0`) and after system resume (`org.freedesktop.login1.Manager.PrepareForSleep = false`).
- IRK verification of the Watch's rotating Bluetooth address, Apple Nearby Info status flags, and RSSI proximity checks.
- Unlocks only your own active graphical user session, never another user's session or the login greeter.
- Watch unlocking waits until the GNOME password prompt is visible. The extension requires the active user service and checks the prompt immediately before starting the GNOME unlock.
- Configurable proximity thresholds and timing. By default, auto-lock after the Watch remains on-wrist and far away for 30 seconds. Absence for 60 seconds **pauses** auto-lock; it does not lock the session.

Wake events restart only this daemon's BlueZ discovery session and clear cached observations. Continuous discovery then resumes immediately. Unlocking still requires a fresh Watch advertisement, an unlocked Watch, and sufficient RSSI. Events within two seconds are coalesced. The Watch's advertising interval still limits latency; waking the screen alone never grants access.

**Security limitation:** this is passive advertisement recognition, not Apple's cryptographic Auto Unlock challenge-response protocol. IRK matching does not authenticate the status payload or prevent replay/relay attacks. Do not treat it as equivalent to password authentication.

## Requirements

- Linux with BlueZ, systemd-logind, and a Bluetooth LE adapter.
- GNOME 51 on Wayland and the enabled Apple Watch Unlock GNOME extension for Watch unlocking. Without it, or on other desktops, Watch unlocking is paused; password unlocking and auto-lock remain available.
- Rust/Cargo and a C linker for building. No Python dependency for the daemon.
- Apple Watch and its IRK (see below).

Build/runtime packages, for example:

```bash
# Fedora
sudo -A dnf install cargo rust gcc bluez gjs
# Ubuntu / Debian (use a current Rust toolchain)
sudo -A apt install cargo rustc build-essential bluez gjs
```

## Build and foreground testing

```bash
# Run from this project's source directory.
cargo build --release --locked
```

For the first setup, copy the example into your private configuration directory:

```bash
mkdir -p "${XDG_CONFIG_HOME:-$HOME/.config}"
install -m 600 apple-watch-unlock.cfg \
  "${XDG_CONFIG_HOME:-$HOME/.config}/apple-watch-unlock.cfg"
```

Do not overwrite an existing private configuration. Replace `YOUR_IRK_HEX` in the private copy with your 16-byte IRK as 32 hex digits. Never put the real IRK in the repository's example or a source archive.

Run `target/release/apple-watch-unlock` as your desktop user, **without sudo**, for scanner diagnostics. Watch unlocking requires the binary to run as the `apple-watch-unlock.service` user service and the GNOME extension to be installed and enabled.

## Package layout

[apple-watch-unlock.spec](apple-watch-unlock.spec) builds a Fedora RPM with these fixed paths:

| Build/source file                                        | Package destination                                                        |
| -------------------------------------------------------- | -------------------------------------------------------------------------- |
| `target/release/apple-watch-unlock`                      | `/usr/libexec/apple-watch-unlock`                                          |
| [apple-watch-unlock.service](apple-watch-unlock.service) | `/usr/lib/systemd/user/apple-watch-unlock.service`                         |
| [apple-watch-unlock.cfg](apple-watch-unlock.cfg)         | `/usr/share/doc/apple-watch-unlock/apple-watch-unlock.cfg`                 |
| `gnome-extension/apple-watch-unlock@watch-unlock-linux/` | `/usr/share/gnome-shell/extensions/apple-watch-unlock@watch-unlock-linux/` |

The package does not ship an IRK or automatically enable the daemon or extension; each desktop user configures and enables them separately. Rust/Cargo is required only at build time. Runtime dependencies are BlueZ, systemd-logind, GNOME Shell 51, and the desktop's D-Bus.

### Build the RPM

Install the Fedora build requirements:

```bash
sudo -A dnf install rpm-build cargo-rpm-macros cargo rust gcc gjs \
  systemd-rpm-macros dbus-daemon util-linux-core
```

Build the binary RPM and source RPM **without sudo**:

```bash
./build-rpm.sh
```

The small [build-rpm.sh](build-rpm.sh) reads the package version from the spec, vendors the locked Cargo dependencies, prepares both source archives, and calls `rpmbuild -ba`. It neither installs the package nor starts the daemon. Dependencies are vendored with their original licenses. The RPM build and its tests run offline; the source RPM includes both archives. Binary packages are in `rpmbuild/RPMS/`, and the source package is in `rpmbuild/SRPMS/`. Fedora also generates optional debug packages alongside the main binary RPM. Do not include private configuration in source archives.

The locally built RPM is unsigned. Install the main binary RPM with

```bash
sudo -A dnf --nogpgcheck install ./rpmbuild/RPMS/x86_64/apple-watch-unlock-0.3.0-1.fc45.x86_64.rpm
```

(adjust the release/architecture for your build). Configure your IRK and enable the user service below. Installation does not start it automatically.

### Obtain your Apple Watch IRK

On a Mac with Auto Unlock enabled:

1. Open **Keychain Access**, select **iCloud**, and search for the Watch's Bluetooth address.
2. Open the entry, show its password, and find `Remote IRK` in the XML.
3. Decode the base64 value and reverse the bytes:

```python
import base64
print(base64.b64decode("YOUR_BASE64_IRK")[::-1].hex())
```

### Start and monitor after packaged installation

```bash
systemctl --user enable --now apple-watch-unlock
gnome-extensions enable apple-watch-unlock@watch-unlock-linux
systemctl --user status apple-watch-unlock
journalctl --user -u apple-watch-unlock -f
```

The service starts with your graphical session and stops when it ends. It cannot sign you in before login. Do not enable lingering for this desktop-only service. If GNOME does not discover the newly installed extension, log out and back in before enabling it.

After locking, open the GNOME password prompt with a click, key, or swipe. Mouse movement alone follows GNOME's normal behavior and does not open the prompt. The Watch must be nearby and unlocked, with a fresh advertisement and RSSI; entering a password remains available. The extension checks the service's D-Bus sender against the active user service's main PID and starts the unlock inside GNOME Shell. Direct foreground runs are not authorized to unlock. GNOME parental controls remain in effect, and pending authentication messages temporarily prevent Watch unlocking.

The extension uses private GNOME Shell 51 APIs and may stop working after a GNOME update. If the extension, display state, or session association is unavailable, Watch unlocking is paused rather than falling back to immediate unlock.

## Configuration

The daemon reads `${XDG_CONFIG_HOME:-$HOME/.config}/apple-watch-unlock.cfg` **once at startup**, before connecting to Bluetooth. The IRK and all four settings are read from this TOML file:

```toml
IRK = "YOUR_IRK_HEX"
UNLOCK_RSSI = -65
LOCK_RSSI = -70
LOCK_GRACE = 10
PRESENCE_TIMEOUT = 60
```

`IRK` is required; spaces and colons in its hex representation are accepted. Omitted numeric settings use the defaults shown above. Missing/unreadable files, invalid TOML, unknown settings, invalid keys, and invalid setting values prevent startup with a clear error. The IRK is never included in parser diagnostics or startup logs.

RSSI thresholds must be integers from -127 to 20 dBm, with `LOCK_RSSI < UNLOCK_RSSI`. Time values are integer seconds: `LOCK_GRACE >= 0` (zero means no grace period), and `PRESENCE_TIMEOUT > 0`.

Keep the private file at mode 600. After an RPM installation, the example is available at `/usr/share/doc/apple-watch-unlock/apple-watch-unlock.cfg`. Copy it to your private path only for the first setup and change the IRK.

For a different adapter, use a user service override:

```bash
systemctl --user edit apple-watch-unlock
```

```ini
[Service]
Environment=APPLE_WATCH_UNLOCK_ADAPTER=hci1
```

Restart after changes: `systemctl --user restart apple-watch-unlock`. There is no automatic reload, and screen wake/resume does not reread the file. No rebuild is needed to adjust these settings.

| Setting            | Default    | Meaning                               |
| ------------------ | ---------- | ------------------------------------- |
| `UNLOCK_RSSI`      | -80 dBm    | Minimum RSSI for unlock               |
| `LOCK_RSSI`        | -85 dBm    | Auto-lock below this RSSI             |
| `LOCK_GRACE`       | 30 seconds | Continuous far-away grace period      |
| `PRESENCE_TIMEOUT` | 60 seconds | Pause auto-lock after no observations |

## Troubleshooting

- **No discovery:** check `systemctl status bluetooth`, `bluetoothctl show`, and the configured adapter. A powered-off/missing adapter is logged as an error; systemd retries the daemon.
- **Permission denied:** BlueZ must allow the desktop user to request discovery. The session owner needs permission for logind's `Lock` method; unlocking is handled by the GNOME extension. Do not grant blanket Polkit permissions or run the daemon as root.
- **No screen-on refresh:** look for `Watching GNOME display power changes`. If Mutter is unavailable, the watcher logs the error and retries every five seconds; continuous discovery remains active.
- **No unlock:** enable the GNOME extension, run the user service, open the password prompt, and verify IRK byte order, Watch status, and RSSI. Check the user journal and `gnome-extensions info apple-watch-unlock@watch-unlock-linux`. No cached manufacturer data or RSSI older than five seconds is used to unlock.
- **Service upgrade:** update the packaged binary, then `systemctl --user restart apple-watch-unlock`.

## Development

Use a current stable Rust toolchain. Signal integration tests require `dbus-daemon` and run on a private bus without changing your desktop.

```bash
cargo test --locked
gjs -m tests/prompt-state.js
gjs -m tests/authorization.js
GIO_USE_VFS=local dbus-run-session -- gjs -m tests/authorization-dbus.js
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
```

Tests cover configuration parsing/validation/defaults, custom thresholds and timers, the Bluetooth IRK vector, Nearby Info parsing, proximity/status gating, lock grace/cancellation, absence/wake reset, observation freshness, selection of only the current user's active graphical session, and actual D-Bus screen-on/resume signals (including invalidated properties). Hardware-level unlock and wake latency must be tested with your Watch and locked GNOME session.

## References

- [furiousMAC/continuity](https://github.com/furiousMAC/continuity)

## Acknowledgements

Thank you to **DavidSt49**, the developer of the [original repository](https://github.com/DavidSt49/watch-unlock-linux), for the Python implementation and the groundwork for Apple Watch detection, IRK verification, and session unlocking. This Rust implementation builds on that work.

## License

MIT; see [LICENSE](LICENSE). Bundled Rust dependencies retain their own licenses.

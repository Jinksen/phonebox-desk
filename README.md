# PhoneBox Desk

A small native GNOME app (Rust, GTK 4, libadwaita, WebKitGTK 6) for managing a
[PhoneBox](https://github.com/ersinkoc/phonebox) desk panel from a Linux desktop.

This is an **individual build**. One person wrote it for one desk: Fedora with GNOME, a
PhoneBox agent running as a user service, and an old Android phone on a USB cable. It is
published in case the same shape of setup is useful to someone else. It is not a product,
not a supported distribution, and not part of PhoneBox.

[![CI](https://github.com/Jinksen/phonebox-desk/actions/workflows/ci.yml/badge.svg)](https://github.com/Jinksen/phonebox-desk/actions/workflows/ci.yml)

> **Not affiliated with PhoneBox.** This is an independent companion app. It does not
> include any PhoneBox code. See [Acknowledgements](#acknowledgements).

## Why this exists

An old phone still has a good screen, a battery, and a place on the desk. PhoneBox is what
turns that leftover hardware into a quiet instrument: a clock, a control deck, a status
surface that is not another browser tab fighting for attention. The agent already serves a
careful local settings page. What was missing, on this desk, was a native window around
that page, and a handful of USB actions that should never require opening a terminal.

The phone that sits here has not had a security update in years. That single fact decided
the rest of the design. The panel talks over USB. The agent stays on `127.0.0.1`. Wi-Fi on
the phone is not part of the plan. A companion that "just works over the network" would
have been convenient, and it would have been the wrong convenience.

So PhoneBox Desk is deliberately small. It embeds the agent's own UI, locked to the
loopback address. It shows whether the agent is alive and whether the USB phone is actually
authorized. It can wake the screen, take a screenshot, reboot after a confirmation, and
step through panel pages. It can restart the user service when the agent goes quiet. It
does not listen on the network, does not read the PhoneBox configuration file, and does
not pretend to be a second settings app.

The optional companion services exist for the same personal reason. When the PC shuts
down, the panel should go dark with it. When the session comes back, the panel should wake
and open again. On this Galaxy J5 a hard power-off does not come back by itself, so the
tested path is a soft off: the screen sleeps, the phone stays on, and login brings the
panel back. That is a desk habit, written down as two systemd user units.

This repository is that habit, made into a GNOME app. If you run PhoneBox on Linux and
want the same USB-only, loopback-only companion, you are welcome to use it. Expect the
assumptions of the desk it was built for: systemd, `adb`, and a phone that stays on the
cable.

## Features

- **Status at a glance.** The window subtitle shows the agent version and whether the
  phone is connected. A banner appears when something is wrong: the agent is down, the
  phone is unplugged, there is a USB or WebView problem, or the PhoneBox app is missing
  on the phone. When the agent is down, the banner has a **Restart Agent** button. When
  the phone is plugged in but still waiting for you to accept the "Allow USB debugging?"
  prompt, the banner says so (detected with `adb devices -l`).
- **Embedded settings.** The agent's own settings UI is shown in a WebView that can only
  navigate to `127.0.0.1:8765`. External links open in your default browser, and only
  when you click them.
- **Phone controls over USB:**
  - wake the screen,
  - take a screenshot (saved to `~/Pictures/PhoneBox`),
  - reboot the phone (asks for confirmation first),
  - switch to the previous or next panel page (<kbd>Ctrl</kbd>+<kbd>Page Up</kbd> /
    <kbd>Ctrl</kbd>+<kbd>Page Down</kbd>),
  - see the phone's battery level and temperature (it turns red at 42 °C and above; the
    temperature is hidden when the phone doesn't report it).
- **Agent controls:** restart the agent, open the agent log, open the screenshots folder.
- **About dialog** in the main menu.
- **Single instance.** Starting the app again focuses the window that is already open.

### Keyboard shortcuts

| Shortcut | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>R</kbd> or <kbd>F5</kbd> | Reload the settings UI |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>W</kbd> | Wake the phone screen |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | Take a phone screenshot |
| <kbd>Ctrl</kbd>+<kbd>Page Up</kbd> / <kbd>Ctrl</kbd>+<kbd>Page Down</kbd> | Previous / next panel page |
| <kbd>Ctrl</kbd>+<kbd>W</kbd> or <kbd>Ctrl</kbd>+<kbd>Q</kbd> | Close the window |

## How it connects to PhoneBox

```
                  HTTP, loopback only
 PhoneBox Desk ─────────────────────────►  PhoneBox agent  ◄── USB ──►  Android phone
      │             127.0.0.1:8765          (phonebox.service)           (PhoneBox app)
      │                                            ▲                           ▲
      ├── systemctl --user restart ────────────────┘                           │
      └── adb -d (USB only) ───────────────────────────────────────────────────┘
```

PhoneBox Desk is only a **client**. It never listens on the network. It talks to three
things:

| Channel | Used for |
|---|---|
| HTTP to the agent on `127.0.0.1:8765` | The settings UI (WebView), `GET /api/info` every 5 s (status), `GET /api/charge` every 30 s (phone battery), `POST /api/goto/prev` and `POST /api/goto/next` (panel pages) |
| `adb -d` | Waking the screen, screenshots, rebooting, and a fallback battery reading through `dumpsys battery`. Also `adb devices -l` to check the USB authorization state (for example, waiting for "Allow USB debugging?") when the agent reports the phone as disconnected |
| `systemctl --user` | Restarting the agent, which is expected to run as the user unit `phonebox.service` |

The `/api/*` endpoints are the agent's internal local API, as observed in the agent. They
are not a documented, stable interface and may change between PhoneBox versions. If an
endpoint is missing, the related feature hides itself or shows an error toast.

Phone commands always run with `adb -d`, so they only reach the single phone attached over USB
and never a network adb device or an emulator.

Desktop notifications are not forwarded to the panel. The phone is a shared surface on
the desk; notification text does not belong on it.

## What this is not

- Not an official PhoneBox app, and not a substitute for installing PhoneBox itself.
- Not a Windows or macOS application. The current release is Linux with GNOME.
- Not a network client. There is no remote access, no port forward, and no support for
  wireless adb.
- Not a PhoneBox installer, updater, or configuration editor. Panel layout and PhoneBox
  settings stay in the agent's own UI.
- Not a general Android manager. The USB actions exist for one desk panel.

## Requirements

- Linux with GTK ≥ 4.18, libadwaita ≥ 1.5 and WebKitGTK 6.0. The app is developed on
  Fedora with GNOME.
- A running [PhoneBox](https://github.com/ersinkoc/phonebox) agent. The **Restart Agent**
  action assumes it runs as a systemd user service named `phonebox.service`.
- `adb` (Android platform tools) in `PATH`, and the phone connected over USB with USB
  debugging enabled.
- Rust (edition 2024, so Rust ≥ 1.85) to build.

Build dependencies on Fedora:

```sh
sudo dnf install -y gtk4-devel libadwaita-devel webkitgtk6.0-devel
```

On Debian or Ubuntu, the matching packages are `libgtk-4-dev`, `libadwaita-1-dev` and
`libwebkitgtk-6.0-dev`.

## Build and install

```sh
./install.sh        # builds a release binary and installs it into ~/.local; no root needed
```

After that, start **PhoneBox** from the app menu or run `phonebox-desk`.

Optional flags (they can be combined):

| Flag | Effect |
|---|---|
| `--autostart` | Also copies the `.desktop` file to `~/.config/autostart`, so the app opens at login |
| `--with-companion` | Also runs `companion/install.sh` (see [Companion services](#companion-services)) |

To uninstall:

```sh
./uninstall.sh      # removes the binary, .desktop file, autostart entry and icon from ~/.local
./uninstall.sh --with-companion   # the same, plus the companion services
```

Screenshots in `~/Pictures/PhoneBox` are kept.

Tagged releases also attach a Fedora 45 x86_64 tarball with the `phonebox-desk` binary.
That binary needs GTK 4, libadwaita and WebKitGTK 6.0 at runtime. On any other
distribution, build from source with `./install.sh`.

## Companion services

`companion/` holds one optional helper script and two systemd **user** units that make
the panel follow the PC. They are independent of the GTK app: they work whether or not
PhoneBox Desk is open, and the app works without them. These units are Linux-only.

| File | What it does |
|---|---|
| `bin/phonebox-power-sync` | `shutdown`: turns the phone screen off (`--hard`: powers the phone off with `reboot -p` instead). `boot`: waits up to 2 minutes for the USB phone, wakes it and opens the PhoneBox panel; if the phone doesn't show up within 15 s, a desktop notification asks you to press Power on the phone. `status`: shows the phone, agent and unit state without changing anything. `watch`: holds a logind shutdown delay lock and runs `shutdown` when the PC powers off or reboots (not on suspend or logout). `--dry-run` prints what `shutdown` / `boot` would do. |
| `systemd/phonebox-power-sync-boot.service` | Runs `phonebox-power-sync boot` once after login |
| `systemd/phonebox-power-sync-shutdown.service` | Runs `phonebox-power-sync watch` for the whole session |

Install or remove them (per user, no root needed; the units are enabled and started):

```sh
./companion/install.sh      # or ./install.sh --with-companion
./companion/uninstall.sh    # or ./uninstall.sh --with-companion
phonebox-power-sync status  # check everything
```

The first install starts the boot unit right away, so it wakes the phone and opens the
panel once. Reinstalling restarts the shutdown unit but not the boot unit.

**Why the screen is turned off instead of the phone.** The panel phone is a Samsung Galaxy
J5. After a hard power-off (`reboot -p`) it does not power itself back on, and without
root there is no reliable way to boot it from USB. So the default is a soft off: on PC
shutdown the phone only turns its screen off, and after the next login it is woken and the
panel is opened again. This soft off is the tested path. `phonebox-power-sync shutdown
--hard` is there if your phone can be powered back on some other way.

**"On PC start" means after login.** These are user units, so they start with your
session, not at boot. With automatic login (for example GDM auto-login) the whole chain
runs without any input.

**Safety.** The same rules as for the app apply: phone commands use `adb -d` (the USB
phone only, never a network device), HTTP goes only to `127.0.0.1:8765`, no script opens a
listening socket, and nothing reads `~/.config/PhoneBox/config.json`.

**Requirements:** `python3`, `python3-dbus`, `python3-gobject`, `android-tools` (with
`adb` at `/usr/bin/adb`), `curl` (for `status`) and `libnotify` (`notify-send`, for the
"press Power" reminder). On Fedora:

```sh
sudo dnf install -y python3-dbus python3-gobject android-tools curl libnotify
```

## Development

```sh
cargo build
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```

Tests run offline: no agent, no `adb`, no phone, and no display.

GitHub Actions runs the same checks on every push to `main` and on every pull request,
inside Fedora 45: format, Clippy, tests, a release build, and the companion script syntax
checks. The workflow also keeps the release binary as a build artifact.

Code layout:

| File | What it does |
|---|---|
| `src/main.rs` | The GTK/libadwaita UI: header bar, banner, WebView, actions, periodic status polling, and the `adb` / `systemctl` helpers |
| `src/safety.rs` | Logic with no GTK dependency that handles untrusted input: the minimal HTTP client for the agent, the WebView URI allowlist, log path validation, the PNG check, parsing of `/api/info`, `/api/charge`, `adb devices` and `dumpsys battery`, and the bounded process runner (timeouts and capped output for `adb` / `systemctl`). All the unit tests live here. |
| `data/` | The `.desktop` file and the app icon |
| `install.sh` | Per-user install into `~/.local` (optional `--autostart`, `--with-companion`) |
| `uninstall.sh` | Removes that install again (keeps screenshots) |
| `companion/` | Optional power-sync script and systemd user units, with their own `install.sh` / `uninstall.sh` (see [Companion services](#companion-services)) |
| `.github/workflows/` | CI on Fedora 45, and the tag workflow that attaches the Linux binary to a GitHub release |

`AGENTS.md` is the working notes for coding agents in this repository: architecture,
style, and the safety rules that must not be crossed. [CONTRIBUTING.md](CONTRIBUTING.md)
says how to propose a change.

## Security notes

- The app only connects to `127.0.0.1:8765` and never opens a listening socket. Don't
  expose the agent's port (no proxies, port forwards or firewall changes).
- While the agent is down, any local process can bind port 8765. Responses from the agent
  are therefore treated as untrusted:
  - response size and read time are capped, and parsing never panics;
  - the reported log path is validated before it is opened, including a check that the
    resolved path stays under the home directory;
  - the WebView only allows `http://127.0.0.1:8765` (the URI is parsed, not
    prefix-matched);
  - browser permission requests (camera, microphone, location, notifications) are denied,
    and downloads started by the page are cancelled;
  - external links open only when you click them.
- `adb` and `systemctl` commands run with a timeout and their output is capped, so a
  hung or chatty command can't block or flood the app.
- The WebView shows whatever is listening on port 8765. That can't be fully solved on the
  client side without authentication in the agent itself.
- The phone used with this app may be long past its last Android security update. Keep it
  on USB, leave its radios off, and do not publish the agent's port.

See [SECURITY.md](SECURITY.md) for how to report a problem.

## Acknowledgements

This app was built specifically for **[PhoneBox](https://github.com/ersinkoc/phonebox)**
by [ersinkoc](https://github.com/ersinkoc), an MIT-licensed project that turns an old
Android phone into a customizable desk panel and touch control deck. The agent, its settings
UI, the Android app and the local API this app talks to are all PhoneBox's work. PhoneBox
Desk only adds a native GNOME window around it. Many thanks to the PhoneBox author and
contributors.

Also built with [gtk4-rs](https://gtk-rs.org/), [libadwaita-rs](https://world.pages.gitlab.gnome.org/Rust/libadwaita-rs/),
[webkit6-rs](https://crates.io/crates/webkit6) and [serde_json](https://crates.io/crates/serde_json).

## License

[MIT](LICENSE) © 2026 jinksen

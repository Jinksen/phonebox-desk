# PhoneBox Desk

A small native GNOME app (Rust, GTK 4, libadwaita, WebKitGTK 6) for managing a
[PhoneBox](https://github.com/ersinkoc/phonebox) desk panel from a Linux desktop.

PhoneBox turns an old Android phone into a desk panel and touch control deck. It has two
parts: a desktop **agent** with a browser-based settings UI on `http://127.0.0.1:8765`,
and an **Android app** that shows the panel. PhoneBox Desk puts the agent's settings UI in
a native window and adds a few phone controls that work over USB (`adb`).

> **Not affiliated with PhoneBox.** This is an independent companion app built for
> PhoneBox. It does not include any PhoneBox code. See [Acknowledgements](#acknowledgements).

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

## Requirements

- Linux with GTK ≥ 4.18, libadwaita ≥ 1.5 and WebKitGTK 6.0. The app is developed on
  Fedora with GNOME.
- A running [PhoneBox](https://github.com/ersinkoc/phonebox) agent. The "Restart agent"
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
cargo build --release
./install.sh        # installs into ~/.local (binary, .desktop file, icon); no root needed
```

After that, start **PhoneBox** from the app menu or run `phonebox-desk`.

To uninstall:

```sh
./uninstall.sh      # removes the binary, .desktop file and icon from ~/.local
```

Screenshots in `~/Pictures/PhoneBox` are kept.

## Development

```sh
cargo build
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```

Code layout:

| File | What it does |
|---|---|
| `src/main.rs` | The GTK/libadwaita UI: header bar, banner, WebView, actions, periodic status polling, and the `adb` / `systemctl` helpers |
| `src/safety.rs` | Logic with no GTK dependency that handles untrusted input: the minimal HTTP client for the agent, the WebView URI allowlist, log path validation, the PNG check, parsing of `/api/info`, `/api/charge`, `adb devices` and `dumpsys battery`, and the bounded process runner (timeouts and capped output for `adb` / `systemctl`). All the unit tests live here. |
| `data/` | The `.desktop` file and the app icon |
| `install.sh` | Per-user install into `~/.local` |
| `uninstall.sh` | Removes that install again (keeps screenshots) |

## Security notes

- The app only connects to `127.0.0.1:8765` and never opens a listening socket. Don't
  expose the agent's port (no proxies, port forwards or firewall changes).
- While the agent is down, any local process can bind port 8765. Responses from the agent
  are therefore treated as untrusted:
  - response size and read time are capped, and parsing never panics;
  - the reported log path is validated before it is opened;
  - the WebView only allows `http://127.0.0.1:8765` (the URI is parsed, not
    prefix-matched);
  - browser permission requests (camera, microphone, location, notifications) are denied;
  - external links open only when you click them.
- `adb` and `systemctl` commands run with a timeout and their output is capped, so a
  hung or chatty command can't block or flood the app.
- The WebView shows whatever is listening on port 8765. That can't be fully solved on the
  client side without authentication in the agent itself.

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

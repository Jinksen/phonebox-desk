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

## Companion services

`companion/` holds two optional helper scripts and three systemd **user** units that make
the panel follow the PC. They are independent of the GTK app: they work whether or not
PhoneBox Desk is open, and the app works without them.

| File | What it does |
|---|---|
| `bin/phonebox-power-sync` | `shutdown`: turns the phone screen off (`--hard`: powers the phone off with `reboot -p` instead). `boot`: waits up to 2 minutes for the USB phone, wakes it and opens the PhoneBox panel; if the phone doesn't show up within 15 s, a desktop notification asks you to press Power on the phone. `status`: shows the phone, agent and unit state without changing anything. `watch`: holds a logind shutdown delay lock and runs `shutdown` when the PC powers off or reboots (not on suspend or logout). `--dry-run` prints what `shutdown` / `boot` would do. |
| `bin/phonebox-notify-bridge` | Watches desktop notifications on the session D-Bus (`org.freedesktop.Notifications.Notify`, as a monitor; it does not replace your notification server) and forwards each one to the agent: `POST /api/push/desk-notify` (card data), `POST /api/notify` (vibrate and wake) and `POST /api/goto/desk-notify` (show the card page). Volume, brightness and progress bars are skipped. `--ensure-page` adds or updates the full-screen "Notifications" page in the PhoneBox settings through the agent's settings API; run it once after installing. `--self-test` runs the offline parser tests. |
| `share/notify-card.html` | The notification card shown on that page: an HTML widget with a StandBy-style glow, the app name, title, body, clock and the previous notification. |
| `systemd/phonebox-power-sync-boot.service` | Runs `phonebox-power-sync boot` once after login |
| `systemd/phonebox-power-sync-shutdown.service` | Runs `phonebox-power-sync watch` for the whole session |
| `systemd/phonebox-notify-bridge.service` | Runs `phonebox-notify-bridge` for the whole graphical session |

Install or remove them (per user, no root needed; the units are enabled and started):

```sh
./companion/install.sh      # or ./install.sh --with-companion
./companion/uninstall.sh    # or ./uninstall.sh --with-companion
phonebox-notify-bridge --ensure-page   # once, to add the notification page
phonebox-power-sync status             # check everything
```

The first install starts the boot unit right away, so it wakes the phone and opens the
panel once. Reinstalling restarts the two long-running units but not the boot unit.

**Why the screen is turned off instead of the phone.** The panel phone is a Samsung Galaxy
J5. After a hard power-off it does not power itself back on when USB power returns, it
only shows the charging screen, and `adb` is not available in that off-charging mode. So
nothing on the PC could switch it back on. On PC shutdown the phone therefore only turns
its screen off, and after the next login it is woken and the panel is opened again.
`phonebox-power-sync shutdown --hard` is there if your phone does boot on USB power.

**"On PC start" means after login.** These are user units, so they start with your
session, not at boot. With automatic login (for example GDM auto-login) the whole chain
runs without any input.

**Safety.** The same rules as for the app apply: phone commands use `adb -d` (the USB
phone only, never a network device), HTTP goes only to `127.0.0.1:8765`, no script opens a
listening socket, and nothing reads `~/.config/PhoneBox/config.json`. `--ensure-page`
changes the PhoneBox configuration only through the agent's own settings API and never
prints it.

**Privacy.** The text of every desktop notification (except progress bars) is shown on the
phone screen, which anyone at your desk can read. The bridge does not log notification text
to the journal. Stop it with `systemctl --user disable --now phonebox-notify-bridge.service`
if you don't want this.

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

Code layout:

| File | What it does |
|---|---|
| `src/main.rs` | The GTK/libadwaita UI: header bar, banner, WebView, actions, periodic status polling, and the `adb` / `systemctl` helpers |
| `src/safety.rs` | Logic with no GTK dependency that handles untrusted input: the minimal HTTP client for the agent, the WebView URI allowlist, log path validation, the PNG check, parsing of `/api/info`, `/api/charge`, `adb devices` and `dumpsys battery`, and the bounded process runner (timeouts and capped output for `adb` / `systemctl`). All the unit tests live here. |
| `data/` | The `.desktop` file and the app icon |
| `install.sh` | Per-user install into `~/.local` (optional `--autostart`, `--with-companion`) |
| `uninstall.sh` | Removes that install again (keeps screenshots) |
| `companion/` | Optional Python helper scripts, the notification card and systemd user units, with their own `install.sh` / `uninstall.sh` (see [Companion services](#companion-services)) |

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

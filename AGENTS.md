# AGENTS.md

Instructions for AI coding agents (Claude Code, Cursor, Codex, …) working in this repository.
For what the project is and how it fits together, read `README.md` first.

## Project in one paragraph

PhoneBox Desk is a native GNOME app (Rust, edition 2024; `gtk4` 0.11, `libadwaita` 0.9,
`webkit6` 0.6, `glib` 0.22) for managing a [PhoneBox](https://github.com/ersinkoc/phonebox)
desk panel. PhoneBox has two parts: a desktop agent (systemd user unit `phonebox.service`,
HTTP on `127.0.0.1:8765` only) and an Android app on a phone connected **over USB/adb
only**. This app is a client of both: it embeds the agent's settings UI in a WebView, polls
the agent's local API and runs a few `adb -d` commands.

## Layout

- `src/main.rs`: the UI, actions, polling, and the `adb` / `systemctl` helpers.
- `src/safety.rs`: logic with no GTK dependency that handles untrusted input (the HTTP
  client, the URI allowlist, log path validation, the PNG check, `dumpsys battery` parsing),
  plus all unit tests. Put
  any new parsing of agent or adb output here, with tests.
- `data/`: the `.desktop` file and icon. `install.sh`: per-user install into `~/.local`.

## Commands

```sh
cargo build
cargo fmt --check             # must pass (rustfmt.toml: max_width = 120)
cargo clippy -- -D warnings   # must pass
cargo test                    # must pass
./install.sh                  # only when the user asks
```

Build dependencies on Fedora are `gtk4-devel`, `libadwaita-devel` and
`webkitgtk6.0-devel`. Check with `pkg-config --modversion gtk4 libadwaita-1 webkitgtk-6.0`.
gtk-rs APIs change between versions: check docs.rs or the crate sources in
`~/.cargo/registry` instead of guessing.

## Conventions

- All code, comments, UI strings and docs are in **English**.
- Keep dependencies minimal. The HTTP client is deliberately `std`-only.
- Blocking work (HTTP, `adb`, `systemctl`) runs in `gio::spawn_blocking`, never on the GTK
  main thread.
- Run every `adb` command through the `adb()` helper, which adds `-d` (USB device only).
- Treat everything that comes from the agent or from `adb` as untrusted. Cap sizes and
  timeouts, never panic while parsing, and validate paths and URIs before opening them.

## Safety rules (do not cross)

- Never expose `127.0.0.1:8765`: no proxies, port forwards, `adb reverse` on 8765 or
  firewall changes. The app must never listen on the network.
- Don't read or print tokens or keys from `~/.config/PhoneBox/config.json`. Change PhoneBox
  configuration only through the agent's UI, never by writing the file.
- Don't install or uninstall anything on the phone, and don't turn on its Wi-Fi or
  Bluetooth, without explicit consent. Don't run `adb reboot` or other state-changing
  phone commands just to test something.
- Never run `sudo` yourself. Print the command for the user instead.
- Commit or push only when the user asks.

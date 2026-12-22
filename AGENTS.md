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

- `src/main.rs`: the UI, actions, polling, and the `run()` / `adb()` / `adb_raw()` command helpers.
- `src/safety.rs`: logic with no GTK dependency that handles untrusted input (the HTTP
  client, the URI allowlist, log path validation, the PNG check, parsing of `/api/info`,
  `/api/charge`, `adb devices` and `dumpsys battery`, the bounded process runner `run_bounded`),
  plus all unit tests.
- `data/`: the `.desktop` file and icon. `install.sh` / `uninstall.sh`: per-user install into
  and removal from `~/.local` (flags `--autostart`, `--with-companion`).
- `companion/`: optional helper outside the Rust app: `bin/phonebox-power-sync`
  (phone screen off on PC shutdown, wake and open the panel after login), `systemd/` (two user
  units) and their own `install.sh` / `uninstall.sh`. The Rust architecture and code style rules
  don't apply there, but the safety rules below do: `adb -d` only, HTTP to `127.0.0.1:8765` only,
  no listening sockets, never read `config.json`. Check with
  `python3 -m py_compile companion/bin/*` and `bash -n companion/*.sh`. Never run
  `phonebox-power-sync shutdown` without `--dry-run`, or `boot`, just to test it.
- `.github/workflows/`: `ci.yml` builds and tests on Fedora 45 for pushes to `main` and
  pull requests. `release.yml` rebuilds a `v*` tag and attaches the Linux tarball to the
  GitHub release.

## Commands

```sh
cargo build
cargo fmt --check             # must pass (rustfmt.toml: max_width = 120)
cargo clippy -- -D warnings   # must pass
cargo test                    # must pass
./install.sh                  # only when the user asks (also companion/install.sh)
./uninstall.sh                # only when the user asks (also companion/uninstall.sh)
```

CI runs those cargo checks, `cargo clippy --all-targets -- -D warnings`, a release build,
and the companion syntax checks in a Fedora 45 container.

Build dependencies on Fedora are `gtk4-devel`, `libadwaita-devel` and
`webkitgtk6.0-devel`. Check with `pkg-config --modversion gtk4 libadwaita-1 webkitgtk-6.0`.
gtk-rs APIs change between versions: check docs.rs or the crate sources in
`~/.cargo/registry` instead of guessing.

## Architecture

- GTK, libadwaita and WebKit code lives only in `src/main.rs`. Any new parsing of agent or
  adb output, and any process handling, goes into `src/safety.rs` as a plain function
  with unit tests.
- Blocking work (HTTP, `adb`, `systemctl`, file I/O on agent-supplied paths) runs in
  `gio::spawn_blocking` inside `glib::spawn_future_local`, and the result is applied to
  widgets back on the main thread (see `run_async_then`, `refresh`).
- Shared UI state is `Rc<Cell<…>>` / `Rc<dyn Fn()>`, main thread only. Worker closures
  capture only `Send` data, never widgets.
- Every periodic poller has an in-flight guard (`busy.replace(true)` → return) so a slow
  call never stacks up.
- External programs run only through `run()`, `adb()` or `adb_raw()`, which all go
  through `safety::run_bounded` (no shell, fixed args, timeout, stdout cap). Use
  `std::process::Command` only inside `run_bounded`.
- Every phone command goes through `adb()` / `adb_raw()`, which prepend `-d` (USB device
  only). The one exception is `adb devices -l` in `fetch_status`, run through `run()`
  without `-d` because it only lists devices; its comment says so. Any further exception
  needs the user's approval and the same kind of comment.
- Agent endpoints are called only through `http_get_local` / `http_post_local` with a
  fixed path literal.
- Everything from the agent or `adb` is untrusted: cap sizes and timeouts, never panic
  while parsing, and validate paths and URIs (`safe_log_path`, `is_agent_uri`) before
  opening them.

## Code style

- All code, comments, UI strings and docs are in **English**.
- `rustfmt.toml` sets `max_width = 120`; `cargo fmt` decides layout, not you.
- Fallible blocking functions return `Result<T, String>`. The message is lowercase, has no
  trailing period and reads well after `"Error: "`, because `run_async_then` shows it in a
  toast (`"output is not a PNG"`, `"switching the panel page failed"`). HTTP helpers and
  parsers return `Option` (or a fallback such as `Status::AgentDown`) instead.
- Outside `#[cfg(test)]`: zero `unwrap()`, `expect()`, `panic!`, indexing that can go out
  of bounds, or unchecked `as` casts on untrusted numbers (clamp first, like
  `.min(100) as u8`). Use `?`, `let … else`, `unwrap_or*`, and let-chains
  (`if let … && let …`).
- `let _ =` is for fire-and-forget calls whose failure the user can't act on
  (`launch_default_for_uri`, `create_dir_all` before opening a folder). Errors the user
  should see become a toast.
- Every new fn, type, enum variant, struct field and const gets a `///` doc comment that
  says why or what limit it enforces, not what the code obviously does. Module-level `//!`
  docs stay current.
- Timeouts, intervals, size caps and thresholds are named consts at the top of the file
  (or of their `safety.rs` section). Timeouts are `Duration`; plain numbers carry the unit
  in the name: `_S` seconds (for glib's `u32` APIs), `_C` °C, `temp_c`.
- Sections: `// ====… name` banners at top level in `main.rs`, `// ----… name` inside
  `build_ui` and in `safety.rs`. Put new code in the matching section.
- Imports in three groups: `std`, external crates, then `safety::{…}`.
- Closures capture clones by shadowing in a block:
  `let (toasts, window) = (toasts.clone(), window.clone());`.

## UI and actions

- Every button and menu item is backed by a `gio::SimpleAction` added with
  `app.add_action`, named kebab-case (`app.page-next`, `app.restart-agent`) and attached
  with `set_action_name` or a `gio::Menu` entry, never a direct `connect_clicked`.
- Shortcuts are set only with `app.set_accels_for_action`, are shown in the button's
  tooltip as `(Ctrl+Shift+S)`, and are listed in the README shortcuts table and the
  `main.rs` module doc.
- Menu items use Title Case (`Open Agent Log`); toasts, banners and tooltips use sentence
  case.
- Destructive phone actions (reboot) ask first with an `adw::AlertDialog` whose confirm
  response uses `ResponseAppearance::Destructive`.

## Dependencies

- Add no new crate, and no new feature on an existing one, without the user's approval.
  The HTTP client stays `std`-only.
- When a `gtk` / `adw` / `glib` version feature (`v4_18`, `v1_5`, …) is raised, update its
  comment in `Cargo.toml` (which API needs it).

## Tests

- Every parser or validator in `safety.rs` has tests for: a full valid input, a minimal
  one, garbage, and edge values (out-of-range numbers, wrong JSON types, truncated or
  oversized data, injection attempts). Assert it returns `None` or the fallback, never
  panics.
- Tests run offline: no network, no agent, no `adb`, no phone, no display. Only coreutils
  (`echo`, `sh`, `sleep`, `head`) for `run_bounded`.
- Temp files go under `std::env::temp_dir().join(format!("pbd-test-{}", std::process::id()))`
  and are removed at the end of the test.

## Docs

The README stays short: what the app does, shortcuts, install, companion services,
the security rule, and the acknowledgement. When behavior, shortcuts or external
commands change, update the README, the `main.rs` module doc, and the Layout section
above. Architecture, the channel details and the code layout belong in this file, not
in the README. Changes in `companion/` update the README Companion services section.
Changes to CI or releases update the workflow files and, if the install path changes,
the README install section.

## Git

- Small focused commits; imperative English subject ≤ 72 chars (`Add battery temperature
  warning`).
- Run the four checks from Commands before every commit.
- Commit only source files: never `target/`, `.idea/`, `.claude/`, `.cursor/` or `.grok/`.

## Definition of done

- [ ] `cargo fmt --check`, `cargo clippy -- -D warnings` and `cargo test` pass.
- [ ] New parsing has tests in `safety.rs`; no new `unwrap`/`expect`/`panic!` outside tests.
- [ ] New blocking work is in `gio::spawn_blocking`; new commands go through `run()` / `adb()`.
- [ ] README and the `main.rs` module doc match the new behavior.
- [ ] No safety rule below was crossed.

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

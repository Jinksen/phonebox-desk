//! PhoneBox Desk: a native GNOME window for managing a PhoneBox desk panel.
//!
//! [PhoneBox](https://github.com/ersinkoc/phonebox) turns an old Android phone into a
//! desk panel. It has two parts: a desktop *agent* (here a systemd user unit,
//! `phonebox.service`) that serves a settings UI and a small local API on
//! `http://127.0.0.1:8765`, and an Android app on the phone, which in this setup is
//! connected over USB/adb only.
//!
//! This app is purely a **client** of both and never listens on the network:
//!
//! - **Header bar:** agent version and phone connection, from `GET /api/info` every 5 s.
//!   Battery and temperature come from `GET /api/charge`, with `adb dumpsys battery` as a
//!   fallback, every 30 s.
//! - **Banner:** shown when something is wrong (agent down, phone unplugged, a USB or
//!   WebView problem reported by the agent, PhoneBox app missing on the phone).
//! - **WebView:** the agent's own settings UI, locked to `127.0.0.1:8765`.
//! - **Buttons and menu:**
//!   - wake, screenshot or reboot the phone (`adb -d`),
//!   - switch panel pages (`POST /api/goto/{prev,next}`),
//!   - restart the agent (`systemctl --user`),
//!   - open the agent log or the screenshots folder.
//!
//! Everything that parses untrusted input (agent responses, adb output) lives in
//! [`safety`], which has no GTK dependency and holds the unit tests.

mod safety;

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

use adw::prelude::*;
use gtk::gio;
use webkit::prelude::*;

use safety::{
    PhoneBattery, SETTINGS_URL, http_get_local, http_post_local, is_agent_uri, looks_like_png, parse_dumpsys_battery,
    safe_log_path,
};

const APP_ID: &str = "cz.jinksen.PhoneBoxDesk";
/// How often the agent status (`/api/info`) is polled.
const STATUS_INTERVAL_S: u32 = 5;
/// How often the phone battery is polled. Less often, because it may fall back to adb.
const BATTERY_INTERVAL_S: u32 = 30;
/// Battery temperature (°C) at which the header label turns red.
const HOT_PHONE_C: f32 = 42.0;
/// Where the agent writes its log when `/api/info` doesn't report a (valid) `logPath`.
const DEFAULT_LOG: &str = ".local/share/PhoneBox/agent.log";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}

// ================================================================== PhoneBox agent API
//
// The agent's local HTTP API on 127.0.0.1:8765, as observed in the agent. It is not a
// documented, stable interface, so every field is optional and parsed defensively.

/// Agent and phone state, derived from `GET /api/info`.
#[derive(Debug, Clone)]
enum Status {
    /// No (valid) answer on 127.0.0.1:8765: the agent isn't running or is unreachable.
    AgentDown,
    Up {
        /// Agent version (`version`).
        version: String,
        /// Whether the phone is connected to the agent (`connected`).
        connected: bool,
        /// How the phone is connected, e.g. "USB" (`via`).
        via: String,
        /// First problem the agent reports (`usbProblem`, `webviewProblem`, `appMissing`).
        problem: Option<String>,
        /// Path of the agent's log file (`logPath`). Untrusted, see `safe_log_path`.
        log_path: Option<String>,
    },
}

/// Polls `GET /api/info`. Blocking; call it from `gio::spawn_blocking`.
fn fetch_status() -> Status {
    let Some(body) = http_get_local("/api/info") else {
        return Status::AgentDown;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) else {
        return Status::AgentDown;
    };
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
    let problem = ["usbProblem", "webviewProblem"].iter().find_map(|k| s(k)).or_else(|| {
        v.get("appMissing")
            .and_then(|a| a.as_array())
            .filter(|a| !a.is_empty())
            .map(|_| "The PhoneBox app is missing on the phone".to_owned())
    });
    Status::Up {
        version: s("version").unwrap_or_else(|| "?".into()),
        connected: v.get("connected").and_then(|x| x.as_bool()).unwrap_or(false),
        via: s("via").unwrap_or_default(),
        problem,
        log_path: s("logPath"),
    }
}

/// Phone battery state. The agent's `GET /api/charge` is preferred, because the phone
/// reports it itself. `adb dumpsys battery` is only a fallback. Blocking.
fn fetch_battery() -> Option<PhoneBattery> {
    if let Some(body) = http_get_local("/api/charge")
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&body)
        && let Some(phone) = v.get("phone")
        && let Some(level) = phone.get("level").and_then(|x| x.as_u64()).map(|n| n.min(100) as u8)
    {
        let temp_c = phone
            .get("temp")
            .and_then(|x| x.as_f64().or_else(|| x.as_i64().map(|i| i as f64)))
            .unwrap_or(0.0) as f32;
        let plugged = phone.get("plugged").and_then(|x| x.as_bool()).unwrap_or(false);
        return Some(PhoneBattery { level, temp_c, plugged });
    }
    let out = adb(&["exec-out", "dumpsys", "battery"]).ok()?;
    parse_dumpsys_battery(&out)
}

/// Switches the panel on the phone to the previous or next page, through the agent
/// (`POST /api/goto/prev` or `POST /api/goto/next`). Blocking.
fn goto_page(step: &str) -> Result<(), String> {
    let path = match step {
        "next" => "/api/goto/next",
        "prev" => "/api/goto/prev",
        _ => return Err("invalid page step".into()),
    };
    http_post_local(path)
        .map(|_| ())
        .ok_or_else(|| "switching the panel page failed".to_string())
}

// ================================================================== system commands
//
// External programs are run directly (no shell) with fixed arguments: `adb` for the phone
// and `systemctl --user` for the agent service. All of these block, so call them from
// `gio::spawn_blocking`.

/// Runs a command and returns its trimmed stdout on success, or its stderr on failure.
fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    match Command::new(cmd).args(args).output() {
        Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_owned()),
        Err(e) => Err(format!("{cmd}: {e}")),
    }
}

/// Runs `adb`, always with `-d`, so only the single device attached over USB is targeted.
/// Without it, a command such as `reboot` could reach a network adb device or an emulator.
fn adb(args: &[&str]) -> Result<String, String> {
    let mut all = vec!["-d"];
    all.extend_from_slice(args);
    run("adb", &all)
}

/// `~/Pictures/PhoneBox` (localized XDG Pictures dir), falling back to `~/PhoneBox`.
fn screenshots_dir() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Pictures)
        .unwrap_or_else(glib::home_dir)
        .join("PhoneBox")
}

/// Takes a screenshot of the phone (`adb -d exec-out screencap -p`) and saves it as
/// `panel_<timestamp>.png` in [`screenshots_dir`]. Returns the saved path.
fn phone_screenshot() -> Result<PathBuf, String> {
    let out = Command::new("adb")
        .args(["-d", "exec-out", "screencap", "-p"])
        .output()
        .map_err(|e| format!("adb: {e}"))?;
    if !out.status.success() || !looks_like_png(&out.stdout) {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            "output is not a PNG".into()
        } else {
            err
        });
    }
    let dir = screenshots_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = glib::DateTime::now_local()
        .and_then(|d| d.format("%Y-%m-%d_%H-%M-%S"))
        .map(|g| g.to_string())
        .unwrap_or_else(|_| "screenshot".into());
    // create_new: never overwrite an existing file or follow a planted symlink. Two shots
    // within one second get a numeric suffix.
    for n in 0..100 {
        let name = if n == 0 {
            format!("panel_{stamp}.png")
        } else {
            format!("panel_{stamp}_{n}.png")
        };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(&out.stdout).map_err(|e| e.to_string())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("could not create the screenshot file".into())
}

/// Opens a local file or folder with the desktop's default application.
fn open_path(path: &str) {
    let file = gio::File::for_path(path);
    let _ = gio::AppInfo::launch_default_for_uri(&file.uri(), None::<&gio::AppLaunchContext>);
}

// ================================================================== UI

/// Builds the main window, wires up all actions and starts the periodic polling.
fn build_ui(app: &adw::Application) {
    // ---------------------------------------------------------------- widgets

    let toasts = adw::ToastOverlay::new();
    let title = adw::WindowTitle::new("PhoneBox", "checking status…");

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));

    // Left side of the header bar: quick actions.
    let reload_btn = icon_button("view-refresh-symbolic", "Reload settings");
    let wake_btn = icon_button("display-brightness-symbolic", "Wake the phone");
    let shot_btn = icon_button(
        "camera-photo-symbolic",
        "Take a phone screenshot (saved to Pictures/PhoneBox)",
    );
    // The page buttons trigger the same app actions as Ctrl+Page Up / Page Down.
    let prev_btn = icon_button("go-previous-symbolic", "Previous panel page (Ctrl+Page Up)");
    prev_btn.set_action_name(Some("app.page-prev"));
    let next_btn = icon_button("go-next-symbolic", "Next panel page (Ctrl+Page Down)");
    next_btn.set_action_name(Some("app.page-next"));
    for b in [&reload_btn, &wake_btn, &shot_btn, &prev_btn, &next_btn] {
        header.pack_start(b);
    }

    // Right side: the main menu (pack_end: the first packed item is the rightmost).
    let menu = gio::Menu::new();
    menu.append(Some("Restart Agent"), Some("app.restart-agent"));
    menu.append(Some("Reboot Phone"), Some("app.reboot-phone"));
    menu.append(Some("Open Agent Log"), Some("app.open-log"));
    menu.append(Some("Open Screenshots Folder"), Some("app.open-shots"));
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text("More actions")
        .build();
    header.pack_end(&menu_btn);

    // Phone battery and temperature, left of the menu. Hidden until the first reading.
    let batt_label = gtk::Label::builder()
        .css_classes(["dim-label"])
        .tooltip_text("Phone battery and temperature")
        .visible(false)
        .build();
    header.pack_end(&batt_label);

    // Warning banner for problems (agent down, phone missing, …).
    let banner = adw::Banner::new("");
    banner.set_revealed(false);

    // The agent's own settings UI, locked to 127.0.0.1:8765.
    let web = webkit::WebView::new();
    web.set_vexpand(true);
    restrict_to_agent(&web);
    // Camera, microphone, location, notifications…: the agent's page needs none of them.
    web.connect_permission_request(|_, req| {
        req.deny();
        true
    });
    web.load_uri(SETTINGS_URL);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&banner);
    content.append(&web);
    toasts.set_child(Some(&content));

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("PhoneBox")
        .default_width(1200)
        .default_height(820)
        .content(&view)
        .build();

    // ---------------------------------------------------------------- buttons

    {
        let web = web.clone();
        reload_btn.connect_clicked(move |_| web.load_uri(SETTINGS_URL));
    }
    {
        let toasts = toasts.clone();
        wake_btn.connect_clicked(move |_| {
            run_async(toasts.clone(), || {
                adb(&["shell", "input", "keyevent", "KEYCODE_WAKEUP"]).map(|_| "Phone woken up".into())
            })
        });
    }
    {
        let toasts = toasts.clone();
        shot_btn.connect_clicked(move |_| {
            let toasts = toasts.clone();
            glib::spawn_future_local(async move {
                match gio::spawn_blocking(phone_screenshot).await {
                    Ok(Ok(path)) => {
                        let p = path.to_string_lossy().into_owned();
                        let t = adw::Toast::builder()
                            .title("Screenshot saved")
                            .button_label("Open")
                            .timeout(5)
                            .build();
                        t.connect_button_clicked(move |_| open_path(&p));
                        toasts.add_toast(t);
                    }
                    Ok(Err(e)) => toasts.add_toast(adw::Toast::new(&format!("Screenshot failed: {e}"))),
                    Err(_) => toasts.add_toast(adw::Toast::new("Screenshot failed")),
                }
            });
        });
    }

    // ---------------------------------------------------------------- app actions

    // Panel pages: used by the header buttons and the keyboard shortcuts.
    for (name, step) in [("page-prev", "prev"), ("page-next", "next")] {
        let action = gio::SimpleAction::new(name, None);
        let toasts = toasts.clone();
        action.connect_activate(move |_, _| {
            let toasts = toasts.clone();
            glib::spawn_future_local(async move {
                if let Ok(Err(e)) = gio::spawn_blocking(move || goto_page(step)).await {
                    toasts.add_toast(adw::Toast::new(&format!("Error: {e}")));
                }
            });
        });
        app.add_action(&action);
    }

    // Restart the agent's systemd user unit, then reload the settings once it is back up.
    let restart_agent = gio::SimpleAction::new("restart-agent", None);
    {
        let (toasts, web) = (toasts.clone(), web.clone());
        restart_agent.connect_activate(move |_, _| {
            let web = web.clone();
            run_async_then(
                toasts.clone(),
                || run("systemctl", &["--user", "restart", "phonebox.service"]).map(|_| "Agent restarted".into()),
                move || {
                    let web = web.clone();
                    glib::timeout_add_seconds_local_once(3, move || web.load_uri(SETTINGS_URL));
                },
            )
        });
    }
    app.add_action(&restart_agent);

    // Reboot the phone over adb, after a confirmation dialog.
    let reboot_phone = gio::SimpleAction::new("reboot-phone", None);
    {
        let (toasts, window) = (toasts.clone(), window.clone());
        reboot_phone.connect_activate(move |_, _| {
            let dlg = adw::AlertDialog::new(
                Some("Reboot the phone?"),
                Some("The phone will reboot via adb, and the panel reconnects by itself once it starts up."),
            );
            dlg.add_responses(&[("cancel", "Cancel"), ("reboot", "Reboot")]);
            dlg.set_response_appearance("reboot", adw::ResponseAppearance::Destructive);
            dlg.set_close_response("cancel");
            let toasts = toasts.clone();
            dlg.connect_response(None, move |_, resp| {
                if resp == "reboot" {
                    run_async(toasts.clone(), || {
                        adb(&["reboot"]).map(|_| "Phone is rebooting…".into())
                    });
                }
            });
            dlg.present(Some(&window));
        });
    }
    app.add_action(&reboot_phone);

    // Open the agent log: use the path the agent reports, but only after validation.
    let open_log = gio::SimpleAction::new("open-log", None);
    open_log.connect_activate(|_, _| {
        // Off the main thread (the HTTP call may take seconds); don't trust the path blindly.
        glib::spawn_future_local(async {
            let path = gio::spawn_blocking(|| {
                let home = glib::home_dir();
                let reported = match fetch_status() {
                    Status::Up { log_path: Some(p), .. } => safe_log_path(&p, &home),
                    _ => None,
                };
                reported.unwrap_or_else(|| home.join(DEFAULT_LOG))
            })
            .await;
            if let Ok(p) = path {
                open_path(&p.to_string_lossy());
            }
        });
    });
    app.add_action(&open_log);

    let open_shots = gio::SimpleAction::new("open-shots", None);
    open_shots.connect_activate(|_, _| {
        let dir = screenshots_dir();
        let _ = std::fs::create_dir_all(&dir);
        open_path(&dir.to_string_lossy());
    });
    app.add_action(&open_shots);

    app.set_accels_for_action("window.close", &["<Ctrl>w", "<Ctrl>q"]);
    app.set_accels_for_action("app.page-prev", &["<Ctrl>Page_Up"]);
    app.set_accels_for_action("app.page-next", &["<Ctrl>Page_Down"]);

    // ---------------------------------------------------------------- polling

    // Agent status → title and banner. When the agent comes back up after being down,
    // reload the WebView so the settings page reappears.
    let refresh = {
        let (title, banner, web) = (title.clone(), banner.clone(), web.clone());
        let was_down = std::rc::Rc::new(std::cell::Cell::new(false));
        move || {
            let (title, banner, web, was_down) = (title.clone(), banner.clone(), web.clone(), was_down.clone());
            glib::spawn_future_local(async move {
                let st = gio::spawn_blocking(fetch_status).await.unwrap_or(Status::AgentDown);
                apply_status(&st, &title, &banner);
                let down = matches!(st, Status::AgentDown);
                if was_down.get() && !down {
                    web.load_uri(SETTINGS_URL);
                }
                was_down.set(down);
            });
        }
    };
    refresh();
    glib::timeout_add_seconds_local(STATUS_INTERVAL_S, move || {
        refresh();
        glib::ControlFlow::Continue
    });

    // Phone battery and temperature → header label.
    let refresh_batt = {
        let batt_label = batt_label.clone();
        move || {
            let batt_label = batt_label.clone();
            glib::spawn_future_local(async move {
                let batt = gio::spawn_blocking(fetch_battery).await.ok().flatten();
                apply_battery(batt.as_ref(), &batt_label);
            });
        }
    };
    refresh_batt();
    glib::timeout_add_seconds_local(BATTERY_INTERVAL_S, move || {
        refresh_batt();
        glib::ControlFlow::Continue
    });

    window.present();
}

/// Shows the agent status in the window subtitle and the warning banner.
fn apply_status(st: &Status, title: &adw::WindowTitle, banner: &adw::Banner) {
    match st {
        Status::AgentDown => {
            title.set_subtitle("agent not running");
            banner.set_title("The PhoneBox agent is not responding on 127.0.0.1:8765. Try Menu › Restart Agent.");
            banner.set_revealed(true);
        }
        Status::Up {
            version,
            connected,
            via,
            problem,
            ..
        } => {
            let phone = if *connected {
                format!("phone connected via {via}")
            } else {
                "phone not connected".to_owned()
            };
            title.set_subtitle(&format!("agent {version} · {phone}"));
            match problem {
                Some(p) => {
                    banner.set_title(p);
                    banner.set_revealed(true);
                }
                None if !connected => {
                    banner.set_title("The phone is not connected. Check the cable and USB debugging.");
                    banner.set_revealed(true);
                }
                None => banner.set_revealed(false),
            }
        }
    }
}

/// Shows the phone battery level and temperature in the header (red when the phone is hot).
fn apply_battery(batt: Option<&PhoneBattery>, label: &gtk::Label) {
    let Some(b) = batt else {
        label.set_visible(false);
        return;
    };
    let plug = if b.plugged { " · charging" } else { "" };
    let hot = b.temp_c >= HOT_PHONE_C;
    label.set_text(&format!("{} % · {:.1} °C", b.level, b.temp_c));
    label.set_tooltip_text(Some(&format!(
        "Phone battery: {} %{}\nTemperature: {:.1} °C{}",
        b.level,
        plug,
        b.temp_c,
        if hot { "\nWarning: the phone is hot." } else { "" }
    )));
    if hot {
        label.add_css_class("error");
    } else {
        label.remove_css_class("error");
    }
    label.set_visible(true);
}

/// Keeps the WebView on the local agent's pages. Navigation anywhere else is blocked. An
/// external http(s) link opens in the default browser, but only when the user clicked it.
fn restrict_to_agent(web: &webkit::WebView) {
    web.connect_decide_policy(|_, decision, kind| {
        // Responses (MIME type decisions) keep WebKit's default handling.
        if kind != webkit::PolicyDecisionType::NavigationAction && kind != webkit::PolicyDecisionType::NewWindowAction {
            return false;
        }
        let Some(nav) = decision.downcast_ref::<webkit::NavigationPolicyDecision>() else {
            return false;
        };
        let Some(action) = nav.navigation_action() else {
            decision.ignore();
            return true;
        };
        let user_gesture = action.is_user_gesture();
        let uri = action
            .request()
            .and_then(|r| r.uri())
            .map(|u| u.to_string())
            .unwrap_or_default();
        // Parsed scheme/host/port, not a string prefix (see safety::is_agent_uri).
        let local = is_agent_uri(&uri) || uri == "about:blank" || uri == "about:srcdoc";
        if local && kind == webkit::PolicyDecisionType::NavigationAction {
            return false; // default handling = allow
        }
        // Open external links in the browser only after a user click, never for JS
        // redirects or window.open (which could spam windows or open arbitrary URLs).
        if !local
            && user_gesture
            && glib::Uri::parse_scheme(&uri)
                .is_some_and(|s| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https"))
        {
            let _ = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>);
        }
        // Everything else, including new windows for local pages, is dropped.
        decision.ignore();
        true
    });
}

/// A flat icon button with a tooltip.
fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).build()
}

/// Runs a blocking command on a worker thread and reports the result as a toast.
fn run_async<F>(toasts: adw::ToastOverlay, f: F)
where
    F: FnOnce() -> Result<String, String> + Send + 'static,
{
    run_async_then(toasts, f, || {});
}

/// Like [`run_async`], then calls `on_ok` on the main thread if the command succeeded.
fn run_async_then<F, G>(toasts: adw::ToastOverlay, f: F, on_ok: G)
where
    F: FnOnce() -> Result<String, String> + Send + 'static,
    G: FnOnce() + 'static,
{
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(f).await {
            Ok(Ok(msg)) => {
                toasts.add_toast(adw::Toast::new(&msg));
                on_ok();
            }
            Ok(Err(e)) => toasts.add_toast(adw::Toast::new(&format!("Error: {e}"))),
            Err(_) => toasts.add_toast(adw::Toast::new("Failed to run the command")),
        }
    });
}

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
//!   Battery (and temperature, when known) come from `GET /api/charge`, with
//!   `adb dumpsys battery` as a fallback, every 30 s. A poll is skipped while the previous
//!   one is still running.
//! - **Banner:** shown when something is wrong (agent down, with a *Restart Agent* button;
//!   phone unplugged, unauthorized or offline in `adb devices -l`; a USB or WebView problem
//!   reported by the agent; PhoneBox app missing on the phone).
//! - **WebView:** the agent's own settings UI, locked to `127.0.0.1:8765`. Downloads from
//!   that page are cancelled. It is reloaded once the agent answers again after being down
//!   or restarted.
//! - **Buttons, menu and shortcuts** (all app actions):
//!   - reload the settings (Ctrl+R, F5),
//!   - wake the phone (Ctrl+Shift+W), take a screenshot (Ctrl+Shift+S) or reboot it
//!     (`adb -d`),
//!   - switch panel pages (Ctrl+Page Up/Down, `POST /api/goto/{prev,next}`),
//!   - restart the agent (`systemctl --user`),
//!   - open the agent log or the screenshots folder, show the About dialog.
//!
//! Every external command runs with a timeout and an output cap. Only one window exists:
//! activating the app again presents it.
//!
//! Everything that parses untrusted input (agent responses, adb output) lives in
//! [`safety`], which has no GTK dependency and holds the unit tests.

mod safety;

use std::cell::Cell;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::gio;
use webkit::prelude::*;

use safety::{
    PhoneBattery, SETTINGS_URL, Status, UsbState, http_get_local, http_post_local, is_agent_uri, looks_like_png,
    parse_adb_devices, parse_charge, parse_dumpsys_battery, parse_info, run_bounded, safe_log_path,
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

/// Timeout for ordinary `adb` commands.
const ADB_TIMEOUT: Duration = Duration::from_secs(10);
/// Timeout for `adb exec-out screencap -p`, which transfers a whole PNG.
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(20);
/// Largest screenshot accepted from the phone.
const MAX_SCREENSHOT: usize = 64 * 1024 * 1024;
/// Timeout for `systemctl --user restart` (it waits for the unit to stop and start).
const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(60);
/// Cap on the stdout of text commands (`adb shell …`, `adb devices`, `systemctl`).
const MAX_TEXT_OUTPUT: usize = 1024 * 1024;

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}

// ================================================================== PhoneBox agent API
//
// The agent's local HTTP API on 127.0.0.1:8765, as observed in the agent. It is not a
// documented, stable interface, so it is parsed defensively in `safety`.

/// Polls `GET /api/info`. When the agent is up but has no phone, also asks `adb devices -l`
/// why, so the banner can say what to do. Blocking; call it from `gio::spawn_blocking`.
fn fetch_status() -> Status {
    let mut st = http_get_local("/api/info")
        .map(|b| parse_info(&b))
        .unwrap_or(Status::AgentDown);
    if let Status::Up {
        connected: false, usb, ..
    } = &mut st
        // Not through `adb()`: `devices` only lists, it never talks to a device, and
        // `parse_adb_devices` keeps only USB-attached entries anyway.
        && let Ok(out) = run("adb", &["devices", "-l"], ADB_TIMEOUT)
    {
        *usb = Some(parse_adb_devices(&out));
    }
    st
}

/// Phone battery state. The agent's `GET /api/charge` is preferred, because the phone
/// reports it itself. `adb dumpsys battery` is only a fallback. Blocking.
fn fetch_battery() -> Option<PhoneBattery> {
    if let Some(b) = http_get_local("/api/charge").and_then(|b| parse_charge(&b)) {
        return Some(b);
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
// External programs are run directly (no shell) with fixed arguments, a timeout and an
// output cap (`safety::run_bounded`): `adb` for the phone and `systemctl --user` for the
// agent service. All of these block, so call them from `gio::spawn_blocking`.

/// Runs a text command and returns its trimmed stdout on success, or an error message
/// (stderr, timeout, oversized output) on failure.
fn run(cmd: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    run_bounded(cmd, args, timeout, MAX_TEXT_OUTPUT).map(|o| String::from_utf8_lossy(&o).trim().to_owned())
}

/// Runs `adb` with `-d` prepended, so only the single device attached over USB is targeted,
/// and returns raw stdout. Without `-d`, a command such as `reboot` could reach a network
/// adb device or an emulator. This is the only place that adds `-d`.
fn adb_raw(args: &[&str], timeout: Duration, max_stdout: usize) -> Result<Vec<u8>, String> {
    let mut all = vec!["-d"];
    all.extend_from_slice(args);
    run_bounded("adb", &all, timeout, max_stdout)
}

/// Runs a text `adb -d` command (see [`adb_raw`]) and returns its trimmed stdout.
fn adb(args: &[&str]) -> Result<String, String> {
    adb_raw(args, ADB_TIMEOUT, MAX_TEXT_OUTPUT).map(|o| String::from_utf8_lossy(&o).trim().to_owned())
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
    let png = adb_raw(&["exec-out", "screencap", "-p"], SCREENSHOT_TIMEOUT, MAX_SCREENSHOT)?;
    if !looks_like_png(&png) {
        return Err("output is not a PNG".into());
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
                f.write_all(&png).map_err(|e| e.to_string())?;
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

/// Builds the main window, wires up all actions and starts the periodic polling. If the
/// window already exists (the app was activated again), it is only presented.
fn build_ui(app: &adw::Application) {
    if let Some(w) = app.active_window() {
        w.present();
        return;
    }

    // ---------------------------------------------------------------- widgets

    let toasts = adw::ToastOverlay::new();
    let title = adw::WindowTitle::new("PhoneBox", "checking status…");

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));

    // Left side of the header bar: quick actions, all backed by app actions (see below).
    let buttons = [
        ("view-refresh-symbolic", "Reload settings (Ctrl+R)", "app.reload"),
        (
            "display-brightness-symbolic",
            "Wake the phone (Ctrl+Shift+W)",
            "app.wake",
        ),
        (
            "camera-photo-symbolic",
            "Take a phone screenshot, saved to Pictures/PhoneBox (Ctrl+Shift+S)",
            "app.screenshot",
        ),
        (
            "go-previous-symbolic",
            "Previous panel page (Ctrl+Page Up)",
            "app.page-prev",
        ),
        ("go-next-symbolic", "Next panel page (Ctrl+Page Down)", "app.page-next"),
    ];
    for (icon, tooltip, action) in buttons {
        let b = icon_button(icon, tooltip);
        b.set_action_name(Some(action));
        header.pack_start(&b);
    }

    // Right side: the main menu (pack_end: the first packed item is the rightmost).
    let actions_section = gio::Menu::new();
    actions_section.append(Some("Restart Agent"), Some("app.restart-agent"));
    actions_section.append(Some("Reboot Phone"), Some("app.reboot-phone"));
    actions_section.append(Some("Open Agent Log"), Some("app.open-log"));
    actions_section.append(Some("Open Screenshots Folder"), Some("app.open-shots"));
    let about_section = gio::Menu::new();
    about_section.append(Some("About PhoneBox Desk"), Some("app.about"));
    let menu = gio::Menu::new();
    menu.append_section(None, &actions_section);
    menu.append_section(None, &about_section);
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

    // Warning banner for problems (agent down, phone missing, …). Its button (only shown
    // while a button label is set, i.e. when the agent is down) restarts the agent.
    let banner = adw::Banner::new("");
    banner.set_action_name(Some("app.restart-agent"));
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
    // The settings page does not download files. A process squatting on the agent port
    // must not be able to write one through the WebView.
    if let Some(session) = webkit::NetworkSession::default() {
        session.connect_download_started(|_, download| download.cancel());
    }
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

    // ---------------------------------------------------------------- status polling

    // Agent status → title and banner. While the agent is down (or after a restart), the
    // WebView is marked for reload, and it is reloaded as soon as the agent answers again.
    let needs_reload = Rc::new(Cell::new(false));
    let refresh: Rc<dyn Fn()> = {
        let (title, banner, web, needs_reload) = (title.clone(), banner.clone(), web.clone(), needs_reload.clone());
        let busy = Rc::new(Cell::new(false));
        Rc::new(move || {
            // Skip this tick if the previous fetch hasn't finished yet.
            if busy.replace(true) {
                return;
            }
            let (title, banner, web, needs_reload, busy) = (
                title.clone(),
                banner.clone(),
                web.clone(),
                needs_reload.clone(),
                busy.clone(),
            );
            glib::spawn_future_local(async move {
                let st = gio::spawn_blocking(fetch_status).await.unwrap_or(Status::AgentDown);
                busy.set(false);
                apply_status(&st, &title, &banner);
                if matches!(st, Status::AgentDown) {
                    needs_reload.set(true);
                } else if needs_reload.replace(false) {
                    web.load_uri(SETTINGS_URL);
                }
            });
        })
    };

    // ---------------------------------------------------------------- app actions

    // Reload the agent's settings page.
    let reload = gio::SimpleAction::new("reload", None);
    {
        let web = web.clone();
        reload.connect_activate(move |_, _| web.load_uri(SETTINGS_URL));
    }
    app.add_action(&reload);

    // Wake the phone's screen.
    let wake = gio::SimpleAction::new("wake", None);
    {
        let toasts = toasts.clone();
        wake.connect_activate(move |_, _| {
            run_async(toasts.clone(), || {
                adb(&["shell", "input", "keyevent", "KEYCODE_WAKEUP"]).map(|_| "Phone woken up".into())
            })
        });
    }
    app.add_action(&wake);

    // Take a phone screenshot; the toast offers to open it.
    let screenshot = gio::SimpleAction::new("screenshot", None);
    {
        let toasts = toasts.clone();
        screenshot.connect_activate(move |_, _| {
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
    app.add_action(&screenshot);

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

    // Restart the agent's systemd user unit. On success, mark the WebView for reload and
    // check the status shortly after, so the settings page comes back as soon as the agent
    // answers (even if no poll ever saw it down).
    let restart_agent = gio::SimpleAction::new("restart-agent", None);
    {
        let (toasts, needs_reload, refresh) = (toasts.clone(), needs_reload.clone(), refresh.clone());
        restart_agent.connect_activate(move |_, _| {
            let (needs_reload, refresh) = (needs_reload.clone(), refresh.clone());
            run_async_then(
                toasts.clone(),
                || {
                    run(
                        "systemctl",
                        &["--user", "restart", "phonebox.service"],
                        SYSTEMCTL_TIMEOUT,
                    )
                    .map(|_| "Agent restarted".into())
                },
                move || {
                    needs_reload.set(true);
                    glib::timeout_add_seconds_local_once(1, move || {
                        refresh();
                    });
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
                let reported = match http_get_local("/api/info").map(|b| parse_info(&b)) {
                    Some(Status::Up { log_path: Some(p), .. }) => safe_log_path(&p, &home),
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

    let about = gio::SimpleAction::new("about", None);
    {
        let window = window.clone();
        about.connect_activate(move |_, _| {
            let dlg = adw::AboutDialog::builder()
                .application_name("PhoneBox Desk")
                .application_icon(APP_ID)
                .version(env!("CARGO_PKG_VERSION"))
                .developer_name("jinksen")
                .license_type(gtk::License::MitX11)
                .comments("A native GNOME window for the PhoneBox desk panel. Not affiliated with PhoneBox.")
                .build();
            // "Name URL": libadwaita shows the name as a link to the URL.
            dlg.add_acknowledgement_section(
                Some("Built for"),
                &["PhoneBox by ersinkoc https://github.com/ersinkoc/phonebox"],
            );
            dlg.present(Some(&window));
        });
    }
    app.add_action(&about);

    app.set_accels_for_action("window.close", &["<Ctrl>w", "<Ctrl>q"]);
    app.set_accels_for_action("app.reload", &["<Ctrl>r", "F5"]);
    app.set_accels_for_action("app.wake", &["<Ctrl><Shift>w"]);
    app.set_accels_for_action("app.screenshot", &["<Ctrl><Shift>s"]);
    app.set_accels_for_action("app.page-prev", &["<Ctrl>Page_Up"]);
    app.set_accels_for_action("app.page-next", &["<Ctrl>Page_Down"]);

    // ---------------------------------------------------------------- timers

    refresh();
    glib::timeout_add_seconds_local(STATUS_INTERVAL_S, move || {
        refresh();
        glib::ControlFlow::Continue
    });

    // Phone battery and temperature → header label.
    let refresh_batt = {
        let batt_label = batt_label.clone();
        let busy = Rc::new(Cell::new(false));
        move || {
            // Skip this tick if the previous fetch (possibly a slow adb call) is still running.
            if busy.replace(true) {
                return;
            }
            let (batt_label, busy) = (batt_label.clone(), busy.clone());
            glib::spawn_future_local(async move {
                let batt = gio::spawn_blocking(fetch_battery).await.ok().flatten();
                busy.set(false);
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
            banner.set_title("The PhoneBox agent is not responding on 127.0.0.1:8765.");
            banner.set_button_label(Some("Restart Agent"));
            banner.set_revealed(true);
        }
        Status::Up {
            version,
            connected,
            via,
            problem,
            usb,
            ..
        } => {
            banner.set_button_label(None);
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
                    banner.set_title(match usb {
                        Some(UsbState::Unauthorized) => {
                            "Allow USB debugging on the phone: confirm the prompt on its screen."
                        }
                        Some(UsbState::Offline) => "The phone is offline in adb. Replug the cable or restart adb.",
                        Some(UsbState::Ready) => {
                            "The phone is visible to adb, but the agent has not connected to it yet."
                        }
                        _ => "The phone is not connected. Check the cable and USB debugging.",
                    });
                    banner.set_revealed(true);
                }
                None => banner.set_revealed(false),
            }
        }
    }
}

/// Shows the phone battery level (and temperature, if known) in the header, red when the
/// phone is hot.
fn apply_battery(batt: Option<&PhoneBattery>, label: &gtk::Label) {
    let Some(b) = batt else {
        label.set_visible(false);
        return;
    };
    let plug = if b.plugged { " · charging" } else { "" };
    let hot = b.temp_c.is_some_and(|t| t >= HOT_PHONE_C);
    let mut tooltip = format!("Phone battery: {} %{plug}", b.level);
    match b.temp_c {
        Some(t) => {
            label.set_text(&format!("{} % · {t:.1} °C", b.level));
            tooltip.push_str(&format!("\nTemperature: {t:.1} °C"));
        }
        None => label.set_text(&format!("{} %", b.level)),
    }
    if hot {
        tooltip.push_str("\nWarning: the phone is hot.");
        label.add_css_class("error");
    } else {
        label.remove_css_class("error");
    }
    label.set_tooltip_text(Some(&tooltip));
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

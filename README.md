# PhoneBox Desk

A native GNOME companion for a [PhoneBox](https://github.com/ersinkoc/phonebox) desk panel.
It shows the agent's own settings page and adds a few controls for the phone on the USB cable.

This is an individual build, written for one desk. It is not an official PhoneBox app.

[![CI](https://github.com/Jinksen/phonebox-desk/actions/workflows/ci.yml/badge.svg)](https://github.com/Jinksen/phonebox-desk/actions/workflows/ci.yml)

## Features

- Agent status, and a banner when the agent is down or the phone is unplugged or not yet authorized.
- The agent's settings UI, locked to `127.0.0.1:8765`.
- Wake the phone, take a screenshot, reboot after a confirmation, and switch panel pages.
- Phone battery and temperature. The temperature turns red at 42 °C.
- Restart the agent, open its log, or open the screenshots folder.

| Shortcut | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>R</kbd> or <kbd>F5</kbd> | Reload the settings |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>W</kbd> | Wake the phone |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | Screenshot |
| <kbd>Ctrl</kbd>+<kbd>Page Up</kbd> / <kbd>Ctrl</kbd>+<kbd>Page Down</kbd> | Previous / next page |
| <kbd>Ctrl</kbd>+<kbd>W</kbd> or <kbd>Ctrl</kbd>+<kbd>Q</kbd> | Close the window |

Screenshots go to `~/Pictures/PhoneBox`. Starting the app again focuses the window that is already open.

## Install

You need a running PhoneBox agent, `adb` on `PATH`, and the phone connected over USB with USB debugging enabled. The restart action expects the agent as the user service `phonebox.service`.

On Fedora, install the build dependencies, then install the app for your user:

```sh
sudo dnf install -y gtk4-devel libadwaita-devel webkitgtk6.0-devel
./install.sh
```

On Debian or Ubuntu the packages are `libgtk-4-dev`, `libadwaita-1-dev` and `libwebkitgtk-6.0-dev`. `./install.sh --autostart` also starts the app at login. `./uninstall.sh` removes it and keeps the screenshots.

A tagged release attaches a Fedora 45 binary. On any other distribution, build with `./install.sh`.

## Companion services

Optional user services turn the phone screen off when the PC shuts down, then wake the phone and open the panel after login. The screen is turned off rather than the phone powered down, because the Galaxy J5 used here does not power itself back on.

```sh
./companion/install.sh
phonebox-power-sync status
./companion/uninstall.sh
```

`./install.sh --with-companion` installs them together with the app. These services are Linux only.

## Security

The app talks only to `127.0.0.1:8765` and only to the USB phone (`adb -d`). It does not listen on the network and does not read the PhoneBox configuration file. Do not expose the agent's port. Details and how to report a problem are in [SECURITY.md](SECURITY.md).

## Acknowledgements

This app was built for **[PhoneBox](https://github.com/ersinkoc/phonebox)** by [ersinkoc](https://github.com/ersinkoc). PhoneBox is the project that turns an old Android phone into a desk panel: the agent, the settings page, the Android app, and the local API this window talks to. PhoneBox Desk only adds a native place to keep that panel within reach. Many thanks to the PhoneBox author and contributors.

## License

[MIT](LICENSE) © 2026 jinksen

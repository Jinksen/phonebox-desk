# Security

PhoneBox Desk is a local GNOME client for a PhoneBox agent on `127.0.0.1:8765` and for a
phone attached over USB. It never listens on the network.

## Reporting a problem

Please do not open a public issue for a vulnerability. Contact the author through the
GitHub profile [Jinksen](https://github.com/Jinksen). If private vulnerability reporting
is enabled on this repository, you can use that instead.

Include the affected version or commit, what you did, and what happened. Do not include
tokens, contents of `~/.config/PhoneBox/config.json`, or screenshots of that file.

## Scope

In scope: this app, its install scripts, and the optional `companion/` power-sync units.

Out of scope: PhoneBox itself, the Android app, and the agent. Report those to
[ersinkoc/phonebox](https://github.com/ersinkoc/phonebox).

## Hard rules this project keeps

- The agent's port stays on loopback. No proxy, port forward, `adb reverse` of 8765, or
  firewall change belongs in this project.
- Phone commands use `adb -d`, so they reach the USB device only.
- Agent responses and `adb` output are untrusted: sizes and timeouts are capped, parsing
  does not panic, and paths and URIs are validated before they are opened.
- The app does not read PhoneBox configuration files.

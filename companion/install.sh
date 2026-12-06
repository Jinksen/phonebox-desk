#!/usr/bin/env bash
# Installs the PhoneBox companion services for the current user (no root needed):
# the two scripts into ~/.local/bin, the notification card into ~/.local/share/phonebox,
# and three systemd user units, which are then enabled and started.
set -euo pipefail
cd "$(dirname "$0")"

bin_dir="$HOME/.local/bin"
share_dir="$HOME/.local/share/phonebox"
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
units=(
  phonebox-notify-bridge.service
  phonebox-power-sync-boot.service
  phonebox-power-sync-shutdown.service
)

install -Dm755 bin/phonebox-power-sync "$bin_dir/phonebox-power-sync"
install -Dm755 bin/phonebox-notify-bridge "$bin_dir/phonebox-notify-bridge"
install -Dm644 share/notify-card.html "$share_dir/notify-card.html"
for unit in "${units[@]}"; do
  install -Dm644 "systemd/$unit" "$unit_dir/$unit"
done

systemctl --user daemon-reload
systemctl --user enable --now "${units[@]}"
# enable --now leaves running units alone; restart the long-running ones so an upgrade
# takes effect. The boot oneshot is not restarted, so a reinstall doesn't wake the phone.
systemctl --user try-restart phonebox-notify-bridge.service phonebox-power-sync-shutdown.service

echo "Installed: phonebox-power-sync, phonebox-notify-bridge and their user units"
echo "Check with: phonebox-power-sync status"
echo "To add the notification page to the panel, run once: phonebox-notify-bridge --ensure-page"

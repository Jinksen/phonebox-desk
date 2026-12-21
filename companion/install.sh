#!/usr/bin/env bash
# Installs the PhoneBox companion services for the current user (no root needed):
# phonebox-power-sync into ~/.local/bin and two systemd user units, which are then
# enabled and started.
set -euo pipefail
cd "$(dirname "$0")"

bin_dir="$HOME/.local/bin"
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
units=(
  phonebox-power-sync-boot.service
  phonebox-power-sync-shutdown.service
)

install -Dm755 bin/phonebox-power-sync "$bin_dir/phonebox-power-sync"
for unit in "${units[@]}"; do
  install -Dm644 "systemd/$unit" "$unit_dir/$unit"
done

systemctl --user daemon-reload
systemctl --user enable --now "${units[@]}"
# enable --now leaves running units alone; restart the long-running one so an upgrade
# takes effect. The boot oneshot is not restarted, so a reinstall doesn't wake the phone.
systemctl --user try-restart phonebox-power-sync-shutdown.service

echo "Installed: phonebox-power-sync and its user units"
echo "Check with: phonebox-power-sync status"

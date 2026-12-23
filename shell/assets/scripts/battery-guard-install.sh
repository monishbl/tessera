#!/usr/bin/env bash
# Turns the critical-battery guard (battery-guard.py) on or off as a systemd
# user service, so it keeps watching even when the shell isn't running. Run
# by the shell (services/Power.qml) at start and when the setting changes;
# it only touches its own unit, and only rewrites it when it changed.
#   battery-guard-install.sh enable | disable | status
set -uo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
units="$HOME/.config/systemd/user" # the user manager's own folder, whatever the session's XDG_CONFIG_HOME
unit="$units/tessera-battery-guard.service"
command -v systemctl >/dev/null || { echo "no systemd"; exit 1; }
case "${1:-status}" in
    enable)
        mkdir -p "$units"
        # (the script's own sum, so an update that changes only the script
        # restarts a guard still running the old one; 24 Dec)
        sum=$(cksum <"$here/battery-guard.py" 2>/dev/null | cut -d' ' -f1)
        new=$(cat <<EOF
[Unit]
Description=Tessera: sleep before the battery runs out
After=upower.service
# (a guard that can't start, its script gone, gives up instead of trying
# every 30 s for ever)
StartLimitIntervalSec=10min
StartLimitBurst=5

[Service]
ExecStart=/usr/bin/env python3 -I "$here/battery-guard.py" --sleep-at 3
# battery-guard.py $sum
Restart=on-failure
RestartSec=30

[Install]
WantedBy=default.target
EOF
)
        if [[ ! -f $unit || $(cat "$unit") != "$new" ]]; then
            printf '%s\n' "$new" >"$unit"
            systemctl --user daemon-reload
            systemctl --user try-restart tessera-battery-guard.service 2>/dev/null
        fi
        systemctl --user enable --now tessera-battery-guard.service >/dev/null 2>&1
        systemctl --user is-active tessera-battery-guard.service ;;
    disable)
        systemctl --user disable --now tessera-battery-guard.service >/dev/null 2>&1
        echo inactive ;;
    status)
        systemctl --user is-active tessera-battery-guard.service ;;
esac

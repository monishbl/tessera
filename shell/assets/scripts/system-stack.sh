#!/usr/bin/env bash
# What this computer uses for networking, energy modes and Bluetooth, for
# services/Backends.qml: one key=value per line. Read-only and quick (a few
# busctl calls); systemd is asked over D-Bus, which also works from the dev
# sandbox's container, where systemctl can't reach it.

export LC_ALL=C.UTF-8
SYS=${TESSERA_SYSTEM_ROOT:-}/sys # (tests: a stand-in /sys)
# The system bus's names: busctl (systemd), else dbus-send or gdbus (a
# computer without systemd: Artix, Void, Gentoo with OpenRC…)
bus_names() { # ListNames | ListActivatableNames
    if command -v dbus-send >/dev/null 2>&1; then
        dbus-send --system --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus "org.freedesktop.DBus.$1" 2>/dev/null |
            sed -n 's/^ *string "\(.*\)"$/\1/p'
    elif command -v gdbus >/dev/null 2>&1; then
        gdbus call --system --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method "org.freedesktop.DBus.$1" 2>/dev/null |
            grep -o "'[^']*'" | tr -d "'"
    fi
}
if command -v busctl >/dev/null 2>&1; then
    acquired=$(busctl --system list --acquired --no-legend --no-pager 2>/dev/null | awk '{ print $1 }')
    activatable=$(busctl --system list --activatable --no-legend --no-pager 2>/dev/null | awk '{ print $1 }')
else
    acquired=$(bus_names ListNames | grep -v '^:')
    activatable=$(bus_names ListActivatableNames)
fi
owned() { grep -qxF "$1" <<<"$acquired"; }
startable() { grep -qxF "$1" <<<"$activatable"; }

# systemd's object path for a unit: everything but [A-Za-z0-9] as _xx
esc() {
    local s="$1" o="" c i
    for ((i = 0; i < ${#s}; i++)); do
        c="${s:i:1}"
        if [[ "$c" =~ [A-Za-z0-9] ]]; then o+="$c"; else o+=$(printf '_%02x' "'$c"); fi
    done
    printf '%s' "$o"
}
# "<ActiveState> <LoadState>" of a system unit, e.g. "active loaded",
# "inactive not-found", "inactive masked"
unit() {
    local out
    out=$(busctl --system get-property org.freedesktop.systemd1 "/org/freedesktop/systemd1/unit/$(esc "$1")" \
        org.freedesktop.systemd1.Unit ActiveState LoadState 2>/dev/null | awk '{ gsub(/"/, "", $2); print $2 }' | paste -sd' ')
    if [[ -z "$out" ]] && command -v systemctl >/dev/null; then
        out="$(systemctl is-active "$1" 2>/dev/null | head -1) $(systemctl show -p LoadState --value "$1" 2>/dev/null)"
    fi
    printf '%s' "${out:-unknown unknown}"
}
active() { [[ "$(unit "$1")" == "active "* ]]; }
installed() { local s; s=$(unit "$1"); [[ "$s" != *" not-found" && "$s" != *" unknown" ]]; }
first_cmd() { for c in "$@"; do command -v "$c" >/dev/null 2>&1 && { echo "$c"; return; }; done; }

# The first active service of those that run a network without a name on the
# bus (dhcpcd, netctl, wicked, wpa_supplicant for one card), as "dhcpcd".
# (29 Dec: they read as "no network service", with a Start NetworkManager
# button that would have fought them for the connection)
silent_network() {
    local pats=('dhcpcd.service' 'dhcpcd@*.service' 'netctl@*.service' 'netctl-auto@*.service' 'netctl-ifplugd@*.service'
        'wicked.service' 'wpa_supplicant@*.service' 'wpa_supplicant-nl80211@*.service' 'wpa_supplicant-wired@*.service') found
    found=$(busctl --system call org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.systemd1.Manager \
        ListUnitsByPatterns asas 1 active ${#pats[@]} "${pats[@]}" 2>/dev/null | grep -oE '"[A-Za-z0-9@:_.\\-]+\.service"' | tr -d '"')
    [[ -n "$found" ]] || found=$(systemctl list-units --type=service --state=active --plain --no-legend "${pats[@]}" 2>/dev/null | awk '{ print $1 }')
    found=${found%%$'\n'*}
    found=${found%.service}
    printf '%s' "${found%%@*}"
}

# ── Network ─────────────────────────────────────────────────────────────
net=none
if owned org.freedesktop.NetworkManager; then net=networkmanager
elif owned net.connman; then net=connman
elif owned net.connman.iwd; then net=iwd
elif owned fi.w1.wpa_supplicant1; then net=wpa_supplicant
elif owned org.freedesktop.network1; then net=systemd-networkd
else
    net=$(silent_network)
    case "$net" in
        netctl*) net=netctl ;;
        wpa_supplicant*) net=wpa_supplicant ;;
        "") net=none ;;
    esac
fi
echo "net=$net"
installed NetworkManager.service && echo "nm_installed=1"
# An app for the Wi-Fi of whatever manages it (a terminal one runs in a terminal)
app=""; term=0
case "$net" in
    iwd) app=$(first_cmd iwgtk iwgui); [[ -z "$app" ]] && { app=$(first_cmd impala iwctl); term=1; } ;;
    connman) app=$(first_cmd cmst connman-gtk); [[ -z "$app" ]] && { app=$(first_cmd connmanctl); term=1; } ;;
    wpa_supplicant | systemd-networkd) app=$(first_cmd wpa_gui); [[ -z "$app" ]] && { app=$(first_cmd impala iwctl wpa_cli); term=1; } ;;
esac
[[ -z "$app" ]] && term=0
echo "wifi_app=$app"
echo "wifi_app_terminal=$term"
# (every Wi-Fi card, the connected one first: with two, the first by name was
# taken for the only one; not Quick Share's or Wi-Fi Direct's own links)
wifi="" up=""
for d in "$SYS"/class/net/*; do
    [[ -d "$d/wireless" || -e "$d/phy80211" ]] || continue
    n=${d##*/}
    case "$n" in p2p-* | qs*) continue ;; esac
    [[ -n "$wifi" ]] || wifi=$n
    [[ -z "$up" && "$(cat "$d/operstate" 2>/dev/null)" == up ]] && up=$n
done
[[ -n "$wifi" ]] && echo "wifi_iface=${up:-$wifi}"
[[ -n "$up" ]] && echo "wifi_up=1"

# ── Energy modes ────────────────────────────────────────────────────────
powerd=""
if active tlp.service; then powerd=tlp
elif active auto-cpufreq.service; then powerd=auto-cpufreq
elif owned com.system76.PowerDaemon; then powerd=system76-power
elif owned com.redhat.tuned || active tuned.service; then powerd=tuned
fi
echo "powerd=$powerd"
ppd=0
if owned net.hadess.PowerProfiles || owned org.freedesktop.UPower.PowerProfiles; then
    ppd=1
elif [[ -z "$powerd" ]] && { startable net.hadess.PowerProfiles || startable org.freedesktop.UPower.PowerProfiles; } &&
    [[ "$(unit power-profiles-daemon.service)" != *" masked" ]]; then
    ppd=1 # stopped but D-Bus starts it on first use
fi
echo "ppd=$ppd"
installed power-profiles-daemon.service && echo "ppd_installed=1"

# ── Bluetooth ───────────────────────────────────────────────────────────
owned org.bluez && echo "bt_running=1"
if installed bluetooth.service || command -v bluetoothd >/dev/null 2>&1 || [[ -x /usr/lib/bluetooth/bluetoothd || -x /usr/libexec/bluetooth/bluetoothd ]]; then
    echo "bt_installed=1"
fi
# (the Rust shell switches and pairs with bluetoothctl: bluez-utils on Arch)
command -v bluetoothctl >/dev/null 2>&1 && echo "bt_ctl=1" || echo "bt_ctl=0"
# Blocked only when no adapter is free: a USB one works beside a built-in one
# that's switched off. A soft block is said before a hard one: lifting it can
# lift the other (Dell's firmware blocks the radio itself for a soft block:
# radio.rs before_on)
ls "$SYS/class/bluetooth" 2>/dev/null | grep -q '^hci' && echo "bt_hardware=1"
free="" soft="" hard=""
for r in "$SYS"/class/rfkill/rfkill*; do
    [[ "$(cat "$r/type" 2>/dev/null)" == bluetooth ]] || continue
    echo "bt_hardware=1"
    s=$(cat "$r/soft" 2>/dev/null) h=$(cat "$r/hard" 2>/dev/null)
    [[ "$s" == 1 ]] && soft=1
    [[ "$h" == 1 ]] && hard=1
    [[ "$(cat "$r/name" 2>/dev/null)" == hci* && "$s" != 1 && "$h" != 1 ]] && free=1
done
if [[ -z "$free" ]]; then
    if [[ -n "$soft" ]]; then echo "bt_soft=1"; elif [[ -n "$hard" ]]; then echo "bt_hard=1"; fi
fi
exit 0

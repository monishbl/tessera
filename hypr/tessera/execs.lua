-- Programs started with the session.
-- (a path as one shell word, whatever it holds: a space, a quote)
local function q(s)
    return "'" .. (s:gsub("'", "'\\''")) .. "'"
end
hl.on("hyprland.start", function()
    -- optional plugins (hyprbars), only when some are added: with none,
    -- hyprpm's reload said "run hyprpm update" on screen at every login
    hl.exec_cmd([[command -v hyprpm >/dev/null && awk '/^\[/ && $0 != "[state]" { f = 1 } END { exit !f }' "/var/cache/hyprpm/$(id -un)/state.toml" 2>/dev/null && hyprpm reload -n]])
    local cfg = (os.getenv("XDG_CONFIG_HOME") ~= nil and os.getenv("XDG_CONFIG_HOME") ~= "") and os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")
    -- (launch-shell.sh picks the icon theme; with rust.standalone set in Settings'
    -- config it starts `tessera-ui --standalone` instead of Quickshell, and falls
    -- back to Quickshell when that binary is missing)
    hl.exec_cmd(q(cfg .. "/quickshell/tessera/assets/scripts/launch-shell.sh") .. " -c tessera")
    -- (started again when it ends, or nothing copied is kept until the next
    -- login; a pause between, and none once this Hyprland is gone. 24 Dec)
    hl.exec_cmd(q(cfg .. "/quickshell/tessera/assets/scripts/clipboard-watch.sh"))
    -- Passwords for apps (the Secret Service), unless something already
    -- provides it: a keyring unlocked at login (PAM), KWallet, KeePassXC
    hl.exec_cmd("busctl --user status org.freedesktop.secrets >/dev/null 2>&1 || gnome-keyring-daemon --start --components=secrets")
    -- launch-shell starts the session-specific idle/sleep locker.
    hl.exec_cmd("dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP QT_QPA_PLATFORMTHEME QT_QPA_PLATFORM ELECTRON_OZONE_PLATFORM_HINT XDG_MENU_PREFIX CLAUDE_PASSWORD_STORE")
    -- Apps that start with your session (~/.config/autostart, /etc/xdg/autostart),
    -- once the shell's tray is there for them; once per session
    hl.exec_cmd("python3 -I " .. q(cfg .. "/quickshell/tessera/assets/scripts/xdg-autostart.py") .. " --wait-tray 15")
end)

-- If the shell ever stops (a crash), it comes back within ~10 s (~5 s
-- while the screen is locked). A check is two pgreps, nothing more
do
    local cfg = (os.getenv("XDG_CONFIG_HOME") ~= nil and os.getenv("XDG_CONFIG_HOME") ~= "") and os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")
    -- (the timer only once Hyprland is running, as in findpointer.lua: one
    -- made while Hyprland first reads its config crashes 0.57 in
    -- CEventLoopManager::scheduleRecalc; `Hyprland --verify-config`, which
    -- the installer runs, crashed on it every time, 22 Nov. A reload, with a
    -- monitor there, makes it at once)
    local function start()
        hl.timer(function() hl.exec_cmd(q(cfg .. "/quickshell/tessera/assets/scripts/keep-shell.sh") .. " -c tessera") end, { timeout = 5000, type = "repeat" })
    end
    local ok, mon = pcall(hl.get_active_monitor)
    if ok and mon then
        start()
    else
        hl.on("hyprland.start", start)
    end
end

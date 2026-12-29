-- Tessera look: gaps, borders, rounding, blur (for frosted glass) and motion.

-- KDE's platform theme loads the application palette before graphics views
-- are constructed. Applying a scheme later leaves Dolphin's cached item text
-- black until the next palette-change event. Respect an explicit user choice.
-- qt6ct instead when you've set it up (~/.config/qt6ct/qt6ct.conf, with
-- qt6ct installed) and either KDE's theme isn't installed (plasma-integration)
-- or your environment.d asks for qt6ct (Hyprland doesn't read environment.d
-- itself). launch-shell.sh follows the same rule.
local function qt6ct_chosen()
    local function has(path)
        local f = io.open(path, "r")
        if f then f:close() end
        return f ~= nil
    end
    local cfg = (os.getenv("XDG_CONFIG_HOME") ~= nil and os.getenv("XDG_CONFIG_HOME") ~= "") and os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")
    local plugins = "/usr/lib/qt6/plugins/platformthemes/"
    if not has(cfg .. "/qt6ct/qt6ct.conf") or not has(plugins .. "libqt6ct.so") then return false end
    if not has(plugins .. "KDEPlasmaPlatformTheme6.so") then return true end
    local ok, p = pcall(io.popen, "grep -lsE '^[[:space:]]*QT_QPA_PLATFORMTHEME=\"?qt6ct' '" .. cfg .. "'/environment.d/*.conf")
    if not ok or not p then return false end
    local out = p:read("a") or ""
    p:close()
    return out ~= ""
end
local qtTheme = os.getenv("QT_QPA_PLATFORMTHEME")
if not qtTheme or qtTheme == "" then hl.env("QT_QPA_PLATFORMTHEME", qt6ct_chosen() and "qt6ct" or "kde") end

-- Apps run natively on Wayland where they can (as end4 had it). Without the
-- hint, Electron apps (WhatsApp, Discord, Claude, Slack, VS Code…) start under
-- XWayland: files dragged in from Wayland apps like Dolphin don't drop, and
-- their windows behave a little differently. Qt apps likewise prefer Wayland,
-- with X11 as the fallback. A desktop menu prefix gives Dolphin its full
-- "Open with" list: Plasma's when it's installed, else Arch's (archlinux-xdg-menu).
-- An explicit choice in the environment wins.
local function default_env(name, value)
    local v = os.getenv(name)
    if not v or v == "" then hl.env(name, value) end
end
local function exists(path)
    local f = io.open(path, "r")
    if f then f:close() end
    return f ~= nil
end
default_env("ELECTRON_OZONE_PLATFORM_HINT", "auto")
default_env("QT_QPA_PLATFORM", "wayland;xcb")
if exists("/etc/xdg/menus/plasma-applications.menu") then
    default_env("XDG_MENU_PREFIX", "plasma-")
elseif exists("/etc/xdg/menus/arch-applications.menu") then
    default_env("XDG_MENU_PREFIX", "arch-")
end
-- Claude Desktop keeps its sign-in in the keyring (the Secret Service) when
-- the login unlocks it: gnome-keyring's line in a login's PAM file, which the
-- installer adds. Otherwise in its own file ("basic"): a keyring that isn't
-- unlocked at login asked for its password at every start. That file is only
-- obscured, not locked by your password, so anything running as you can
-- read it (#658). To choose yourself, set it in ~/.config/hypr/custom.lua
-- (loaded after this), e.g. hl.env("CLAUDE_PASSWORD_STORE", "kwallet6").
-- (TESSERA_SYSTEM_ROOT: a stand-in / for the tests)
local function keyring_at_login()
    local root = os.getenv("TESSERA_SYSTEM_ROOT") or ""
    if not exists(root .. "/usr/lib/security/pam_gnome_keyring.so") then return false end
    for _, name in ipairs({ "greetd", "login", "system-login", "system-local-login", "sddm", "gdm-password", "lightdm", "ly" }) do
        local f = io.open(root .. "/etc/pam.d/" .. name, "r")
        if f then
            for line in f:lines() do
                if line:match("^%s*%-?auth%s.*pam_gnome_keyring%.so") then
                    f:close()
                    return true
                end
            end
            f:close()
        end
    end
    return false
end
default_env("CLAUDE_PASSWORD_STORE", keyring_at_login() and "gnome-libsecret" or "basic")

hl.config({
    general = {
        gaps_in = 5,
        gaps_out = 10,
        border_size = 1,
        col = {
            active_border = "rgba(ffffff38)",
            inactive_border = "rgba(ffffff10)"
        },
        resize_on_border = true,
        layout = "dwindle"
    },
    decoration = {
        rounding = 20, -- Settings → Appearance → Window corners changes this live
        rounding_power = 4.0, -- continuous (squircle) corners, like macOS and iOS
        active_opacity = 1.0,
        inactive_opacity = 1.0,
        shadow = {
            enabled = true,
            range = 24,
            render_power = 3,
            offset = { 0, 6 },
            color = "rgba(00000045)"
        },
        blur = {
            enabled = true,
            xray = false, -- frosted glass must see the windows behind it
            new_optimizations = true,
            size = 8,
            passes = 3,
            noise = 0.02,
            contrast = 1.0,
            brightness = 1.0,
            vibrancy = 0.2,
            -- Pop-up menus (Tessera's dropdowns, and apps' translucent menus) are
            -- frosted glass too; fully opaque menus look the same as before
            popups = true,
            popups_ignorealpha = 0.2 -- (not their soft shadows)
        }
    },
    animations = { enabled = true },
    render = {
        -- Triple-buffer only when a frame would be missed (a busy GPU), so a
        -- heavy moment costs a frame of latency instead of a stutter
        new_render_scheduling = true,
        -- A fullscreen game goes to the screen as it is, with no compositing
        direct_scanout = 2
    },
    dwindle = { preserve_split = true },
    misc = {
        -- No paste on a middle click (a three-finger click on a trackpad) of
        -- the last text selected anywhere, as on macOS: it pasted text the
        -- user never meant to copy (22 Nov). Settings → Mouse turns it on.
        middle_click_paste = false,
        disable_hyprland_logo = true,
        disable_splash_rendering = true,
        force_default_wallpaper = 0,
        -- Black until the wallpaper fades in (the shell's background is black too)
        background_color = 0xff000000,
        -- Give newly opened or activated app windows keyboard focus immediately.
        focus_on_activate = true,
        -- If the shell restarts while the screen is locked, its new copy takes
        -- the lock back (instead of Hyprland's "lockscreen app died" screen)
        allow_session_lock_restore = true,
        -- ...and gets 5 s to do it (Hyprland's maximum; the watchers notice
        -- within 2-5 s, a start takes 1-3 s): the screen stays black
        -- meanwhile, not the "lockscreen app died" screen after 1 s
        lockdead_screen_delay = 5000,
        -- Hyprland's "not responding" dialog after 15 missed pings (~15 s),
        -- not 5: a laptop busy for a few seconds isn't a frozen app
        anr_missed_pings = 15,
        -- A scale that would leave part of a pixel (1.75 on 1920x1080) is
        -- rounded to the nearest that fits, without a red notice at each login
        disable_scale_notification = true
    }
})

-- No graphics card that draws (a virtual machine without 3D, "nomodeset", a
-- server's display chip): the processor draws every frame. The cheapest blur,
-- as Cool-down's, and no shadows, so the desktop stays usable.
local function draws_on_cpu()
    local sys = os.getenv("TESSERA_SYSFS") or "/sys"
    local ok, p = pcall(io.popen, "ls '" .. sys .. "/class/drm' 2>/dev/null")
    if not ok or not p then return false end
    local out = p:read("*a") or ""
    p:close()
    return out:find("card%d") ~= nil and not out:find("renderD%d")
end
if draws_on_cpu() then
    hl.config({ decoration = { shadow = { enabled = false }, blur = { passes = 1, size = 5, popups = false } } })
end

-- Motion: quick, decelerating, a touch of spring on windows
hl.curve("tessera", { type = "bezier", points = { { 0.2, 0.9 }, { 0.1, 1.0 } } })
hl.curve("tesseraSpring", { type = "bezier", points = { { 0.25, 1.15 }, { 0.5, 1.0 } } })
hl.animation({ leaf = "windowsIn", enabled = true, speed = 3.5, bezier = "tesseraSpring", style = "popin 92%" })
hl.animation({ leaf = "windowsOut", enabled = true, speed = 2.5, bezier = "tessera", style = "popin 92%" })
hl.animation({ leaf = "windowsMove", enabled = true, speed = 3.5, bezier = "tessera" })
hl.animation({ leaf = "fade", enabled = true, speed = 2.5, bezier = "tessera" })
hl.animation({ leaf = "layers", enabled = true, speed = 2.5, bezier = "tessera", style = "fade" })
hl.animation({ leaf = "workspaces", enabled = true, speed = 4.0, bezier = "tessera", style = "slide" })
-- Apple's springs (24 Dec): an app window pops in, moves and resizes fast and
-- stops dead, never past its size (bounce 0): the app has drawn no pixels
-- there, and Hyprland smeared its right and bottom edges out to fill it, a
-- strange border while it opened. A space slides in with a hint of bounce. They are
-- SwiftUI's (duration, bounce): stiffness = (2 pi / duration)^2,
-- damping = 2 (1 - bounce) sqrt(stiffness). Hyprland 0.57 has springs; an
-- older one keeps the curves above (asked by version: a curve it doesn't know
-- puts its error on the screen even inside pcall).
local major, minor = tostring(hl.version and hl.version() or ""):match("(%d+)%.(%d+)")
if major and (tonumber(major) > 0 or tonumber(minor) >= 57) then
    hl.curve("tesseraPop", { type = "spring", mass = 1, stiffness = 305, damping = 34.9 })     -- 0.36 s, 0
    hl.curve("tesseraSettle", { type = "spring", mass = 1, stiffness = 305, damping = 34.9 })  -- 0.36 s, 0
    hl.curve("tesseraSlide", { type = "spring", mass = 1, stiffness = 247, damping = 28.3 })   -- 0.40 s, 0.1
    hl.animation({ leaf = "windowsIn", enabled = true, speed = 3.5, spring = "tesseraPop", style = "popin 80%" })
    hl.animation({ leaf = "windowsMove", enabled = true, speed = 3.5, spring = "tesseraSettle" })
    hl.animation({ leaf = "workspaces", enabled = true, speed = 4.0, spring = "tesseraSlide", style = "slide" })
end

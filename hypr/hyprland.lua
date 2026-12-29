-- Tessera Hyprland config. Your own changes go in ~/.config/hypr/custom.lua,
-- which is loaded last and survives Tessera updates.
local cfg = (os.getenv("XDG_CONFIG_HOME") ~= nil and os.getenv("XDG_CONFIG_HOME") ~= "") and os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")
local dir = cfg .. "/hypr"
TESSERA_HYPR_DIR = dir .. "/tessera"
TESSERA_USER_DIR = cfg .. "/tessera"

-- (which GPU draws: decided before anything else, as Hyprland starts)
pcall(dofile, dir .. "/tessera/discrete-gpu.lua") -- Settings → Displays → Draw on the NVIDIA GPU (off by default)
hl.monitor({ output = "", mode = "preferred", position = "auto", scale = "auto" })
pcall(dofile, TESSERA_USER_DIR .. "/monitors.lua") -- per-display settings from Settings → Displays
pcall(dofile, dir .. "/tessera/displays.lua") -- one display always on; the closed lid
hl.config({
    input = {
        kb_layout = "us", -- (only until keyboard.lua, below, sets yours)
        follow_mouse = 1,
        repeat_delay = 250,
        repeat_rate = 35,
        numlock_by_default = true,
        off_window_axis_events = 2, -- (end4) scrolling outside a window goes to the nearest one
        touchpad = { natural_scroll = true, disable_while_typing = false, clickfinger_behavior = true, scroll_factor = 0.7 }
    }
})
pcall(dofile, dir .. "/tessera/keyboard.lua") -- your keyboard layout (written by the installer, from localectl)
pcall(dofile, TESSERA_USER_DIR .. "/keyboard-layouts.lua") -- your layouts from Settings → Keyboard, once kept there

dofile(dir .. "/tessera/look.lua")
pcall(dofile, dir .. "/tessera/cursor.lua") -- macOS cursor when installed
pcall(dofile, dir .. "/tessera/findpointer.lua") -- shake to find the pointer
pcall(dofile, dir .. "/tessera/tabs.lua") -- window tabs
pcall(dofile, dir .. "/tessera/vm.lua") -- only in a virtual machine (written by the installer)
-- Only with an NVIDIA GPU (written by the installer), and only while NVIDIA's
-- own driver runs it: on nouveau, or after the card or the driver went, apps
-- asked for NVIDIA's OpenGL and video decoding, which aren't there
local nvidia = io.open((os.getenv("TESSERA_SYSFS") or "/sys") .. "/module/nvidia/version", "r")
if nvidia then
    nvidia:close()
    pcall(dofile, dir .. "/tessera/gpu.lua")
end
dofile(dir .. "/tessera/rules.lua")
pcall(dofile, TESSERA_USER_DIR .. "/window-rules.lua") -- per-app rules from Settings → Window Rules
-- (a broken entry in your keybinds.json is reported, never stops the rest:
-- the shell is started below)
for _, name in ipairs({ "keybinds.lua", "gestures.lua" }) do
    local ok, err = pcall(dofile, dir .. "/tessera/" .. name)
    if not ok then print("Tessera: error in " .. name .. ": " .. tostring(err)) end
end
dofile(dir .. "/tessera/execs.lua")
pcall(dofile, dir .. "/tessera/titlebars.lua") -- only does anything with hyprbars
pcall(dofile, dir .. "/tessera/glass.lua") -- Liquid Glass plugin, if built

-- Your old hyprland.conf's settings, all turned off until you uncomment one
-- (written once by the installer)
pcall(dofile, dir .. "/tessera/from-your-old-config.lua")

-- Your tweaks. Errors here are reported but don't break the rest of the config.
local custom = dir .. "/custom.lua"
local f = io.open(custom, "r")
if f then
    f:close()
    local ok, err = pcall(dofile, custom)
    if not ok then
        print("Tessera: error in custom.lua: " .. tostring(err))
    end
end
-- Settings → Keyboard: Caps Lock as the main key, Alt and Super swapped, added
-- to your keyboard options above (tessera/main-key.lua)
if TESSERA_MAIN_KEY_APPLY then pcall(TESSERA_MAIN_KEY_APPLY) end

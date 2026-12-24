-- Cursor (Settings → Appearance → Pointer): Bibata Modern Classic in both
-- looks; the macOS pointer (apple_cursor, apple_hyprcursor) only where it was
-- chosen before and is still installed; else the system's. Same size
-- everywhere (appearance.cursorSize). The shell switches it live; this sets it at login.
local function installed(name)
    for _, dir in ipairs({ "/usr/share/icons/", (os.getenv("HOME") or "") .. "/.local/share/icons/", (os.getenv("HOME") or "") .. "/.icons/" }) do
        local f = io.open(dir .. name .. "/index.theme", "r") or io.open(dir .. name .. "/manifest.hl", "r")
        if f then
            f:close()
            return true
        end
    end
    return false
end

local cfg = (os.getenv("XDG_CONFIG_HOME") ~= nil and os.getenv("XDG_CONFIG_HOME") ~= "") and os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")
local f = io.open((TESSERA_USER_DIR or (cfg .. "/tessera")) .. "/config.json", "r")
local choice, size = "bibata", 24
if f then
    local text = f:read("*a")
    choice = text:match('"cursor"%s*:%s*"(%w+)"') or "bibata"
    -- Settings → Accessibility → Pointer size
    size = math.max(24, math.min(96, tonumber(text:match('"cursorSize"%s*:%s*(%d+)')) or 24))
    f:close()
end

hl.env("XCURSOR_SIZE", string.format("%d", size))
hl.env("HYPRCURSOR_SIZE", string.format("%d", size))
hl.exec_cmd("gsettings set org.gnome.desktop.interface cursor-size " .. string.format("%d", size))
local theme, hyprTheme
if (choice ~= "macos" or not installed("macOS")) and installed("Bibata-Modern-Classic") then
    theme = "Bibata-Modern-Classic"
elseif installed("macOS") then
    theme = "macOS"
    if installed("macOS-hypr") then hyprTheme = "macOS-hypr" end
end
if theme then
    hl.env("XCURSOR_THEME", theme)
    hl.exec_cmd("gsettings set org.gnome.desktop.interface cursor-theme " .. theme)
end
if hyprTheme then
    hl.env("HYPRCURSOR_THEME", hyprTheme)
end

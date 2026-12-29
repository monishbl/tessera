-- One display is always on, whatever the shell is doing (24 Dec).
--
-- The built-in display leaves the desktop while the lid is closed and another
-- display is on. The shell asks for that here (TESSERA_LID_CLOSE), and this
-- file undoes it without the shell: the other display goes or blinks off, or
-- the lid opens. It is never written to a file, so a login, a config reload
-- and the login screen all start with the display on. A display saved as off
-- in Settings that turns out to be the only one comes on too.

local away = nil -- the built-in display's own settings, while the lid has it off
local waking = nil -- the display just turned on again (its backlight too)

local function real(name)
    return type(name) == "string" and name ~= "FALLBACK" and not name:find("^HEADLESS") and not name:find("^TESSERA%-")
end

local function built_in(name)
    return name:find("^eDP") ~= nil or name:find("^LVDS") ~= nil or name:find("^DSI") ~= nil
end

-- Hyprland 0.56: get_monitors lists only the displays that are on, and
-- doesn't say `enabled` (0.57 has both). Taken for off, the built-in display
-- was turned on again at each login with none of its saved settings (29 Dec)
local major, minor = tostring(hl.version and hl.version() or ""):match("(%d+)%.(%d+)")
local lists_off = not major or tonumber(major) > 0 or tonumber(minor) >= 57

-- The connectors with a display on them, as the kernel says (0.56: the ones off)
local function plugged()
    local out, sys = {}, os.getenv("TESSERA_SYSFS") or "/sys"
    local ok, p = pcall(io.popen, "grep -lx connected '" .. sys .. "'/class/drm/card*-*/status 2>/dev/null")
    if not ok or not p then return out end
    for l in p:lines() do table.insert(out, l:match("/card%d+%-([^/]+)/status$")) end
    p:close()
    return out
end

-- The displays connected, on or off
local function outputs()
    local out, seen = {}, {}
    local ok, list = pcall(hl.get_monitors, { all = true })
    if not ok or type(list) ~= "table" then return out end
    for _, m in ipairs(list) do
        pcall(function()
            if real(m.name) then
                seen[m.name] = true
                table.insert(out, { name = m.name, on = not lists_off or m.enabled == true })
            end
        end)
    end
    if not lists_off then
        for _, name in ipairs(plugged()) do
            if not seen[name] and real(name) then table.insert(out, { name = name, on = false }) end
        end
    end
    return out
end

local function on_again(name, spec)
    local s = {}
    for k, v in pairs(spec) do s[k] = v end
    s.disabled = false
    waking = name
    hl.monitor(s)
end

-- Never none: the built-in display first, else the first there is
local function keep_one_on()
    if (os.getenv("TESSERA_SANDBOX") or "") ~= "" then return end -- (its display isn't a real one)
    local list, pick = outputs(), nil
    for _, m in ipairs(list) do
        if m.on then return end
        if not pick or (built_in(m.name) and not built_in(pick)) then pick = m.name end
    end
    if not pick then return end
    if away and away.name == pick then
        on_again(pick, away.spec)
    else
        on_again(pick, { output = pick, mode = "preferred", position = "auto", scale = "auto" })
    end
    away = nil
    -- (still none two seconds on: the config read again applies it at once)
    hl.exec_cmd("sleep 2; hyprctl monitors | grep '^Monitor ' | grep -qvE '^Monitor (FALLBACK|HEADLESS|TESSERA-)' || hyprctl reload config-only")
end

-- The lid closed: `name` (the built-in display) off, `spec` how it is when on.
-- Only beside another display that is on
function TESSERA_LID_CLOSE(name, spec)
    for _, m in ipairs(outputs()) do
        if m.on and m.name ~= name then
            away = { name = name, spec = spec }
            hl.monitor({ output = spec.output, disabled = true })
            return true
        end
    end
    return false
end

-- The lid opened
function TESSERA_LID_OPEN()
    if not away then return false end
    local a = away
    away = nil
    on_again(a.name, a.spec)
    return true
end

hl.on("hyprland.start", keep_one_on)
hl.on("monitor.removed", keep_one_on)
hl.on("monitor.added", function(m)
    local ok, name = pcall(function() return m.name end)
    if ok and waking and name == waking then
        -- (it may have been dark when it went off: a display keeps that)
        waking = nil
        hl.dispatch(hl.dsp.dpms({ action = "enable", monitor = name }))
    end
    -- (Hyprland's stand-in display comes when no real one is on)
    if ok and not real(name) then keep_one_on() end
end)

-- The lid as Hyprland itself hears it, so opening it works with the shell gone
-- (Hyprland knows a switch by its device's name only: ACPI's is "Lid Switch",
-- others are gpio-keys, "Apple SMC power/lid events", "cros_ec_buttons"…; the
-- kernel lists which has a lid: bit 0 of its switches. 29 Dec)
local lids, tablets, name = { ["Lid Switch"] = true }, {}, nil
local devices = io.open((os.getenv("TESSERA_SYSTEM_ROOT") or "") .. "/proc/bus/input/devices")
if devices then
    for line in devices:lines() do
        name = line:match('^N: Name="(.*)"$') or name
        local last = line:match("^B: SW=.*(%x)%s*$")
        if last and name and tonumber(last, 16) % 2 == 1 then lids[name] = true end
        if last and name and tonumber(last, 16) % 4 >= 2 then tablets[name] = true end
    end
    devices:close()
end
for lid in pairs(lids) do
    pcall(hl.bind, "switch:off:" .. lid, function() TESSERA_LID_OPEN() end, { locked = true, dont_inhibit = true, submap_universal = true, non_consuming = true })
end

-- Folded into a tablet, or open again (bit 1: SW_TABLET_MODE): said to the
-- shell as an event of Hyprland's, for the screen that turns by itself
-- (host/system/src/input/rotation.rs). Folded already at login: libinput
-- says so when it starts. The screen is never turned here (30 Dec)
for tablet in pairs(tablets) do
    for state, folded in pairs({ on = "1", off = "0" }) do
        pcall(hl.bind, "switch:" .. state .. ":" .. tablet, function() hl.dispatch(hl.dsp.event("tessera-tablet," .. folded)) end,
            { locked = true, dont_inhibit = true, submap_universal = true, non_consuming = true })
    end
end

-- A display whose size isn't known, or that's small and sharp: a scale that
-- leaves room (the shell's display-scale.lua; the login screen uses it too)
local root = os.getenv("TESSERA_ROOT")
local config = os.getenv("XDG_CONFIG_HOME")
if config == nil or config == "" then config = (os.getenv("HOME") or "") .. "/.config" end
pcall(dofile, (root and root ~= "" and root .. "/shell" or config .. "/quickshell/tessera") .. "/assets/scripts/display-scale.lua")

-- A sensible scale for displays Hyprland's own "auto" gets wrong (29 Dec).
-- Loaded by hypr/tessera/displays.lua, and by the login screen
-- (hypr/greeter.lua), so it works with the shell gone too.
--
-- Hyprland picks 2 over 200 pixels an inch, 1.5 over 140, else 1
-- (CMonitor::getDefaultScale, src/output/Monitor.cpp, 0.56 and 0.57):
--   * a display that doesn't say its size (a projector, no EDID, most virtual
--     machines) comes out as infinitely sharp: twice as large, a 1024x768
--     projector left with 512x384;
--   * a TV may give its shape, 16 x 9 cm, as its size: the same;
--   * a small sharp one (a handheld's 7" 1280x800, a 10" laptop) is left too
--     little room for a window.
-- Only for a display running on "auto": one with its own settings, from
-- Settings → Displays (monitors.lua) or your custom.lua, is never touched.

-- The size is made up: none, or the shape in cm or mm instead (the pairs
-- GNOME's mutter knows: meta_monitor_has_aspect_as_size)
local function made_up(w, h)
    if w <= 0 or h <= 0 then return true end
    for _, p in ipairs({ { 1600, 900 }, { 1600, 1000 }, { 160, 90 }, { 160, 100 }, { 16, 9 }, { 16, 10 } }) do
        if w == p[1] and h == p[2] then return true end
    end
    return false
end

-- (whole pixels at this scale: Hyprland refuses others)
local function clean(w, h, s)
    local x, y = w / s, h / s
    return x == math.floor(x) and y == math.floor(y)
end

-- What Hyprland's "auto" gives (before it rounds it to a clean one)
local function auto(w, h, mw, mh)
    local inches = math.sqrt((mw / 25.4) ^ 2 + (mh / 25.4) ^ 2)
    local ppi = inches > 0 and math.sqrt(w * w + h * h) / inches or math.huge
    return ppi > 200 and 2 or ppi > 140 and 1.5 or 1
end

-- The scale for a display of w x h pixels and mw x mh mm, or nil: "auto" is fine
function TESSERA_DISPLAY_SCALE(w, h, mw, mh)
    if not w or not h or w <= 0 or h <= 0 then return nil end
    mw, mh = mw or 0, mh or 0
    local long, short = math.max(w, h), math.min(w, h)
    local was = auto(w, h, mw, mh)
    -- (no size to go by: twice as large from 4K and a laptop's 2880x1800 on)
    local want = was
    if made_up(mw, mh) then want = short >= 1800 and clean(w, h, 2) and 2 or 1 end
    if want > 1 and (long / want < 1024 or short / want < 576) then
        local fits = 1
        for _, s in ipairs({ 1.25, 1.5 }) do
            if s < want and clean(w, h, s) and long / s >= 1024 and short / s >= 576 then fits = s end
        end
        want = fits
    end
    if want == was then return nil end
    return want
end

-- Has it settings of its own in this file? Its connector, or its description
-- as "desc:" takes it (the start of it); in custom.lua also a rule for all
local function named(path, name, desc, all)
    local f = path and io.open(path, "r")
    if not f then return false end
    local found = false
    for line in f:lines() do
        if not line:match("^%s*%-%-") then
            for q, out in line:gmatch("output%s*=%s*([\"'])(.-)%1") do
                local d = out:match("^desc:(.*)$")
                if (out == "" and all) or (out ~= "" and out == name) or (d and d ~= "" and desc ~= "" and (desc:sub(1, #d) == d or d:sub(1, #desc) == desc)) then
                    found = true
                end
            end
        end
    end
    f:close()
    return found
end

local ours = {} -- the connectors given a scale here
local function look(m)
    local ok, name, desc, w, h, mw, mh = pcall(function() return m.name, m.description or "", m.width, m.height, m.physical_width, m.physical_height end)
    -- (only real outputs: a nested Hyprland's window, a headless one are sized by hand)
    if not ok or type(name) ~= "string" or name == "FALLBACK" or name:find("^HEADLESS") or name:find("^WAYLAND") or name:find("^X11") or name:find("^TESSERA%-") then return end
    if named(TESSERA_USER_DIR and TESSERA_USER_DIR .. "/monitors.lua", name, desc, false) then return end
    if named(TESSERA_HYPR_DIR and TESSERA_HYPR_DIR:match("^(.*)/[^/]*$") .. "/custom.lua", name, desc, true) then return end
    local scale = TESSERA_DISPLAY_SCALE(w, h, mw, mh)
    if scale then
        ours[name] = true
        hl.monitor({ output = name, mode = "preferred", position = "auto", scale = scale })
    elseif ours[name] then
        -- (another display on that connector since)
        ours[name] = nil
        hl.monitor({ output = name, mode = "preferred", position = "auto", scale = "auto" })
    end
end

-- (at a config reload its rules are gone: said again for those there; at the
-- start there are none yet)
local ok, list = pcall(hl.get_monitors)
if ok and type(list) == "table" then for _, m in ipairs(list) do look(m) end end
hl.on("monitor.added", look)

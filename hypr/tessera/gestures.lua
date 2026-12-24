-- Touchpad gestures. The defaults are data (gestures.json next to this file:
-- end4's set plus Tessera's on spare finger counts); your changes from
-- Settings → Trackpad live in ~/.config/tessera/keybinds.json under
-- "gestures": { changes = { id = { fingers, direction, action, disabled } },
-- custom = [ ... ] }. An action is a Hyprland gesture action ("workspace",
-- "move", "fullscreen", "close", "float", ...) or { shell = name }.
-- Scroll on the menu bar's island (or Super+scroll) also steps through spaces.
local here = TESSERA_HYPR_DIR or (debug.getinfo(1, "S").source:match("^@(.*)/[^/]*$") or ".")
local cfg = (os.getenv("XDG_CONFIG_HOME") ~= nil and os.getenv("XDG_CONFIG_HOME") ~= "") and os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")
local userDir = TESSERA_USER_DIR or (cfg .. "/tessera")
local json = dofile(here .. "/json.lua")

local function log(msg)
    io.stderr:write("[tessera gestures] " .. msg .. "\n")
end

local function actionOf(a)
    if type(a) == "string" then return a end
    if type(a) == "table" and a.shell then
        local name = a.shell
        -- (Circle to Search from the trackpad ripples out from the pointer:
        -- tessera-ui's own name for it; the QML shell knows only circleSearch)
        if name == "circleSearch" and TESSERA_UI_STANDALONE then name = "circleSearchPointer" end
        return function() hl.dispatch(hl.dsp.global("tessera:" .. name)) end
    end
    return nil
end

-- Panels that follow the fingers (24 Dec). A swipe down begun with the
-- pointer on the menu bar's right end pulls Control Center down (on the
-- clock, Notification Center), whatever that swipe does elsewhere; a swipe up
-- while either is open pushes it back up; and a swipe down set to one of them
-- in Settings pulls it from anywhere. tessera-ui hears the fingers as
-- Hyprland events (core/src/swipe.rs); not swiped far or fast enough, it
-- goes back. The QML shell and an older Hyprland get the plain swipe.
local PANELS = { controlCenter = "tessera:controlcenter", notificationCenter = "tessera:notification-center" }

local BAR = "tessera:bar"

-- The layers on screen, or none if Hyprland can't say
local function layers()
    local ok, all = pcall(hl.get_layers)
    return ok and type(all) == "table" and all or {}
end

local function openPanel()
    for _, l in ipairs(layers()) do
        -- (open: it takes the keys; closed, or on its way out, it doesn't)
        if l.mapped and (l.keyboard_interactivity or 0) ~= 0 then
            for name, ns in pairs(PANELS) do
                if l.namespace == ns then return name end
            end
        end
    end
    return nil
end

-- The menu bar's width on this screen (in its own px, whatever the scale); nil: no bar
local function barWidth(screen)
    for _, l in ipairs(layers()) do
        if l.mapped and l.namespace == BAR and l.monitor and l.monitor.name == screen then return tonumber(l.w) end
    end
    return nil
end

-- What this swipe pulls: a panel ("bar": whichever is under the pointer) and
-- "open" or "close"; nil: nothing, the gesture's own action
local function pullOf(shell, direction, x, y, w)
    if direction == "up" then
        local name = openPanel()
        if name then return name, "close" end
        return nil
    end
    if openPanel() then return nil end
    if PANELS[shell] then return shell, "open" end
    if w and y >= 0 and y < 30 and x >= w / 2 + 220 then return "bar", "open" end
    return nil
end

local function pulling(shell, direction, run)
    local on = false
    local travel = 0
    local function tell(what) hl.dispatch(hl.dsp.event("tessera:pull " .. what)) end
    local function begin()
        local m, p = hl.get_monitor_at_cursor(), hl.get_cursor_pos()
        if not m or not p or not m.name then return end
        local w = barWidth(m.name)
        local x, y = p.x - m.x, p.y - m.y
        local panel, way = pullOf(shell, direction, x, y, w)
        if not panel then return end
        on, travel = true, 0
        tell(string.format("begin %s %s %.1f %.1f %s", panel, way, x, w or 0, m.name))
    end
    return {
        start = function()
            on = false
            local ok, err = pcall(begin)
            if not ok then log("pull: " .. tostring(err)) end
        end,
        update = function(e)
            if not on or type(e) ~= "table" or type(e.delta) ~= "table" then return end
            travel = travel + (tonumber(e.delta.y) or 0)
            tell(string.format("by %.1f", travel))
        end,
        finish = function(e)
            local cancelled = type(e) == "table" and e.cancelled == true
            if on then
                on = false
                tell("end " .. (cancelled and "1" or "0"))
            elseif not cancelled then
                run()
            end
        end,
    }
end

-- Hyprland's "pinchin" runs on a spread and "pinchout" on a pinch (seen on
-- a real trackpad): swapped here, so a gesture named Pinch (fingers
-- together) is one
local FINGERS = { pinchin = "pinchout", pinchout = "pinchin" }

-- Long presses ("hold": fingers resting still) aren't Hyprland gestures:
-- the tessera-glass plugin sees them and calls TESSERA_HOLD(fingers) (its
-- hold.cpp). Only Tessera actions: Hyprland's own need a swipe.
TESSERA_HOLDS = {}
function TESSERA_HOLD(fingers)
    local run = TESSERA_HOLDS[tonumber(fingers)]
    if run then run() end
end

local function addOne(g)
    local action = actionOf(g.action)
    if not action or not g.fingers or not g.direction then
        log("skipped " .. tostring(g.id))
        return
    end
    if g.direction == "hold" then
        if type(action) ~= "function" then
            log("skipped " .. tostring(g.id) .. ": a long press runs Tessera actions only")
        else
            TESSERA_HOLDS[g.fingers] = action
        end
        return
    end
    -- (asked by version, 24 Dec: Hyprland shows a refused gesture's error on
    -- screen even inside pcall; 0.56 is the oldest whose source has these)
    local major, minor = tostring(hl.version and hl.version() or ""):match("(%d+)%.(%d+)")
    local canFollow = major and (tonumber(major) > 0 or tonumber(minor) >= 56)
    if canFollow and TESSERA_UI_STANDALONE and type(action) == "function" and (g.direction == "up" or g.direction == "down") then
        local follows = pulling(g.action.shell, g.direction, action)
        if pcall(hl.gesture, { fingers = g.fingers, direction = g.direction, action = follows }) then return end
        -- (a Hyprland without gestures that follow the fingers: the plain swipe)
    end
    local ok, err = pcall(hl.gesture, { fingers = g.fingers, direction = FINGERS[g.direction] or g.direction, action = action })
    if not ok then log("couldn't add " .. tostring(g.id) .. ": " .. tostring(err)) end
end
-- (a wrong-typed entry in keybinds.json is logged and skipped, never an
-- error that stops the rest of the config)
local function add(g)
    local ok, err = pcall(addOne, g)
    if not ok then log("skipped " .. tostring(g.id) .. ": " .. tostring(err)) end
end

local defaults = json.read(here .. "/gestures.json") or {}
local file = json.read(userDir .. "/keybinds.json")
local user = type(file) == "table" and type(file.gestures) == "table" and file.gestures or {}
local changes = type(user.changes) == "table" and user.changes or {}
for _, g in ipairs(type(defaults) == "table" and defaults or {}) do
    local c = changes[g.id]
    if type(c) ~= "table" then c = nil end
    if not (c and c.disabled) then
        if c then
            for k, v in pairs(c) do g[k] = v end
        end
        add(g)
    end
end
for _, g in ipairs(type(user.custom) == "table" and user.custom or {}) do
    if type(g) == "table" and not g.disabled then add(g) end
end

-- Swiping between spaces is Hyprland's own and follows the fingers. Past a
-- third of the way it goes on to the next space (Hyprland's default asks for
-- half), as the cards and panels here; a quick swipe always does
hl.config({ gestures = { workspace_swipe_touch = true, workspace_swipe_cancel_ratio = 0.35 } })

-- Tessera keybinds. The defaults are data (keymap.json next to this file,
-- written by tools/gen-keymap.py; they follow end4); your changes from
-- Settings → Keyboard Shortcuts live in ~/.config/tessera/keybinds.json:
--   keybinds   { id = { keys = "...", disabled = true } }  changes to defaults
--   shortcuts  [ { id, keys, label, action } ]           your own shortcuts
-- Labels ("Group: Action") feed the cheatsheet and Settings. MOD is SUPER
-- normally (ALT in the nested sandbox; another main key: main-key.lua). A bad entry is skipped and logged;
-- it never stops the rest from loading.
local here = TESSERA_HYPR_DIR or (debug.getinfo(1, "S").source:match("^@(.*)/[^/]*$") or ".")
local cfg = (os.getenv("XDG_CONFIG_HOME") ~= nil and os.getenv("XDG_CONFIG_HOME") ~= "") and os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")
local userDir = TESSERA_USER_DIR or (cfg .. "/tessera")
-- The shell's folder (repair script, app launcher)
local shellDir = os.getenv("TESSERA_ROOT") and (os.getenv("TESSERA_ROOT") .. "/shell") or (cfg .. "/quickshell/tessera")
local json = dofile(here .. "/json.lua")
-- (without it, or with it broken: Super, as always)
local okMain, mainKey = pcall(function() return assert(loadfile(here .. "/main-key.lua"))(here, userDir) end)
if not okMain then
    io.stderr:write("[tessera keybinds] main key: " .. tostring(mainKey) .. "\n")
    mainKey = {}
end
local MOD = mainKey.mod or TESSERA_MOD or "SUPER"

local function log(msg)
    io.stderr:write("[tessera keybinds] " .. msg .. "\n")
end

-- Standalone: tessera-ui is the whole shell and no Quickshell listens for
-- Hyprland's global shortcuts, so a shell shortcut runs
--   tessera-ui ipc call shortcut <name>
-- instead of hl.dsp.global("tessera:<name>") (host/shell/src/shortcuts.rs
-- answers those names). It is decided as launch-shell.sh decides it: the
-- setting rust.standalone in config.json, on unless false (TESSERA_STANDALONE=1 forces it, =0
-- forbids it), and only when the tessera-ui binary is there (without it the
-- QML shell starts, and its global shortcuts are the ones to bind). Read when
-- this file loads, so a changed setting takes effect on the next reload.
-- With it off, nothing below differs from the global shortcuts.
local dataHome = (os.getenv("XDG_DATA_HOME") ~= nil and os.getenv("XDG_DATA_HOME") ~= "") and os.getenv("XDG_DATA_HOME") or (os.getenv("HOME") .. "/.local/share")
local function uiBinary()
    local env = os.getenv("TESSERA_STANDALONE")
    if env == "0" then return nil end
    if env ~= "1" then
        local c = json.read(userDir .. "/config.json")
        -- (on unless set to false: the default since 7 Nov 2026, as in launch-shell.sh)
        if type(c) == "table" and type(c.rust) == "table" and c.rust.standalone == false then return nil end
    end
    local home = os.getenv("HOME") or ""
    -- (the data folder beside the settings' one: a tty session's home is its
    -- own, and this compositor may not have XDG_DATA_HOME pointing there)
    local base = userDir:match("^(.*)/%.config/[^/]+$")
    local beside = base and (base .. "/.local/share/tessera/bin/tessera-ui") or ""
    for _, b in ipairs({ os.getenv("TESSERA_UI") or "", beside, dataHome .. "/tessera/bin/tessera-ui", home .. "/.local/share/tessera/bin/tessera-ui" }) do
        if b ~= "" then
            local f = io.open(b, "r")
            if f then
                f:close()
                return b
            end
        end
    end
    return nil
end
local UI = uiBinary()
-- (for gestures.lua: tessera-ui answers names the QML doesn't, e.g. circleSearchPointer)
TESSERA_UI_STANDALONE = UI ~= nil
-- A shell shortcut by name: Hyprland's global shortcut, both shells. tessera-ui
-- registers every name itself (hyprland-global-shortcuts-v1, as Quickshell does
-- for the QML: core/src/global_shortcuts.rs), so a key press reaches it on an
-- open connection; it once ran `tessera-ui ipc call shortcut <name>`, a whole
-- process per press (and per left click: pointerDown/pointerUp below).
-- Standalone still differs in what a release runs (superTapRelease: no
-- onReleased handler as the QML's GlobalShortcut has).
local function shortcut(name)
    return hl.dsp.global("tessera:" .. name)
end

local function keysOf(k)
    if mainKey.roles then return mainKey.real(k) end
    k = k:gsub("%$MODKEY", MOD == "SUPER" and "Super_L" or "Alt_L"):gsub("%$MOD", MOD)
    -- (with ALT as the main key, "$MOD + ALT + D" would name ALT twice, which
    -- Hyprland refuses: each key once)
    local seen, keys = {}, {}
    for part in k:gmatch("[^+]+") do
        local key = part:match("^%s*(.-)%s*$")
        if key ~= "" and not seen[key:upper()] then
            seen[key:upper()] = true
            keys[#keys + 1] = key
        end
    end
    return table.concat(keys, " + ")
end

-- A bind's action as a Hyprland dispatcher (or function)
local function zoom(step)
    return function()
        local z = (hl.get_config("cursor:zoom_factor") or 1) + step
        hl.config({ cursor = { zoom_factor = math.max(1.0, math.min(3.0, z)) } })
    end
end
-- Spaces: every display numbers its own from 1. Hyprland's ids are global, so
-- each display owns a block of 100 (the built-in panel 1..99, the first
-- external 101..199 …; shell/services/SpaceMap.js), kept by the display's
-- identity in spaces.lua in your Tessera folder (written by the shell's
-- Spaces.qml): TESSERA_SPACE_BASES = { ["desc:<description>" or "name:<connector>"] = base }.
-- The shell also pushes the connected ones as TESSERA_SPACES ({ connector = base });
-- with neither, every display counts from 0 (plain ids).
local SPACE_STRIDE = 100
pcall(dofile, userDir .. "/spaces.lua")
local function spaceBase(m)
    if not m then return 0 end
    local b = rawget(_G, "TESSERA_SPACE_BASES") or {}
    local t = rawget(_G, "TESSERA_SPACES")
    -- (the shell's map by connector first: two displays of one model with no
    -- serial share a description, and the second is keyed by its connector)
    return (type(t) == "table" and tonumber(t[m.name]))
        or tonumber(m.description and m.description ~= "" and b["desc:" .. m.description])
        or tonumber(b["name:" .. m.name]) or 0
end
-- Each display's spaces belong to it as Hyprland's own rules, so Hyprland
-- keeps them there: base+1 … base+SPACE_RULES open on that display from
-- anywhere (Super+3 on another display, a window sent there), come back to
-- it when it's plugged in again, and it starts on base+1 (also at login,
-- docked). While a display is away, tessera-ui gives its spaces ids after
-- the last of the display they landed on (24 Dec), so base + n below is the
-- n-th space there, the same one the menu bar calls n; they get their old
-- ids back with the display (host wm/dynspace.rs adopt, go_home).
local SPACE_RULES = 30
function TESSERA_SPACE_RULES(bases)
    for _, r in ipairs(rawget(_G, "TESSERA_SPACE_RULE_LIST") or {}) do
        pcall(function() r:set_enabled(false) end)
    end
    TESSERA_SPACE_RULE_LIST = {}
    for key, base in pairs(bases or {}) do
        local mon = key:match("^desc:") and key or (key:gsub("^name:", ""))
        for i = 1, SPACE_RULES do
            local ok, r = pcall(hl.workspace_rule, { workspace = tostring(base + i), monitor = mon, default = i == 1 })
            if ok and r then table.insert(TESSERA_SPACE_RULE_LIST, r) end
        end
    end
end
TESSERA_SPACE_RULES(rawget(_G, "TESSERA_SPACE_BASES"))
-- Fixed numbering (Settings: Spaces shown "Fixed number", or the QML shell):
-- go to (focus), or take the active window to (send: you stay; move: you
-- follow), space n on the display you're on (the id base + n), or the
-- next/previous one (step). With fixed numbers a new space at n is just
-- space n (new: go there; newmove: the window there, following).
function TESSERA_SPACE_FIXED(op, n, step)
    if op == "new" then op = "focus" elseif op == "newmove" then op = "move" end
    local m = hl.get_active_monitor()
    local base = spaceBase(m)
    local num = n
    if not num then
        -- the next or previous number on this display (from a space of
        -- another display staying here: from this display's first)
        local cur = hl.get_active_workspace()
        local own = (cur and tonumber(cur.id) or 0) - base
        if own < 1 or own >= SPACE_STRIDE then own = 1 - step end
        num = own + step
    end
    if num < 1 or num >= SPACE_STRIDE then return end
    local id = base + num
    if op == "focus" then
        hl.dispatch(hl.dsp.focus({ workspace = id }))
    else
        hl.dispatch(hl.dsp.window.move({ workspace = id, follow = op == "move" }))
    end
end
-- Dynamic spaces (tessera-ui with Spaces shown "Open only", the default; it
-- sets TESSERA_SPACES_DYNAMIC): a display's spaces are always 1..n with no
-- gaps, an emptied one closes up, past the last is a new one. tessera-ui
-- plans and does each key (host/desktop/src/wm/dynspace.rs), handed over as
-- its global shortcut tessera:space-<op>-<n|next|prev> (n 1..10; past that,
-- `tessera-ui ipc call spaces <op> <n>`). op: focus, send (the window, you
-- stay), move (the window, you follow), new (a new space at n, the later
-- ones one along, and go there), newmove (the same with the window).
-- Global so `hyprctl eval 'TESSERA_SPACE("focus", 2)'` does what Super+2 does.
local SPACE_OPS = { focus = true, send = true, move = true, new = true, newmove = true }
function TESSERA_SPACE(op, n, step)
    if not SPACE_OPS[op] then return end
    if rawget(_G, "TESSERA_SPACES_DYNAMIC") == true then
        local arg = n and tostring(math.floor(n)) or ((step or 0) > 0 and "next" or "prev")
        if not n or (n >= 1 and n <= 10) then
            hl.dispatch(hl.dsp.global("tessera:space-" .. op .. "-" .. arg))
            return
        end
        if UI and n >= 1 then
            hl.exec_cmd("'" .. UI .. "' ipc call spaces " .. op .. " " .. arg)
            return
        end
    end
    return TESSERA_SPACE_FIXED(op, n, step)
end
local function space(a)
    local op, n, step = a.space, tonumber(a.n), tonumber(a.step)
    if not SPACE_OPS[op] then return nil, "unknown space action" end
    if not n and not step then return nil, "space needs n or step" end
    return function() TESSERA_SPACE(op, n, step) end
end

-- Close: while one of the shell's layers can take the keyboard (Quick Look,
-- Search, the app drawer, Mission Control, emoji, clipboard, the power
-- menu …, exclusively; Control Center, Notification Center, the menus, the
-- markup editor …, on demand), the shell decides (its "dismiss" shortcut,
-- host panels closeFront): the front panel closes, else what has the
-- keyboard hears Escape, else the focused window closes as before. Only
-- exclusive layers asked before, so with an on-demand panel or the editor
-- in front, Super+Q closed the app under it (1 Dec).
-- Shell-agnostic: any Tessera shell that answers tessera:dismiss.
function TESSERA_OVERLAY_HAS_KEYS()
    local ok, layers = pcall(hl.get_layers)
    if not ok or type(layers) ~= "table" then return false end
    for _, l in ipairs(layers) do
        -- (Hyprland's field is keyboard_interactivity: 0 none, 1 exclusive,
        -- 2 on demand. This read l.interactivity, always nil, so no overlay
        -- was ever found and Super+Q always closed the app under it)
        local k = l.keyboard_interactivity or l.interactivity
        if l.mapped and (k == 1 or k == 2) and type(l.namespace) == "string"
            and l.namespace:find("^tessera") then
            return true
        end
    end
    return false
end
-- Once per press: Hyprland 0.57 runs a Lua function bind again when the key
-- goes up if it dispatched a global shortcut (to say it was let go; a
-- function that dispatches none runs once). That second call came after the
-- panel had closed, so it found no overlay and closed the app under it
-- (1 Dec; a 400 ms guard, until a key held longer got past it, 24 Dec). So
-- the shortcut is sent from a timer, just after the bind: no second call.
local closeTimer = nil
function TESSERA_CLOSE()
    if TESSERA_OVERLAY_HAS_KEYS() then
        local function dismiss() hl.dispatch(hl.dsp.global("tessera:dismiss")) end
        local ok, t = pcall(hl.timer, dismiss, { timeout = 1, type = "oneshot" })
        if ok and t ~= nil then closeTimer = t else dismiss() end
    else
        hl.dispatch(hl.dsp.window.close())
    end
end

local function actionOf(a)
    if type(a) ~= "table" then return nil, "no action" end
    if a.dsp ~= nil and type(a.dsp) ~= "string" then return nil, "dsp is not text" end
    if a.exec ~= nil and type(a.exec) ~= "string" then return nil, "exec is not text" end
    if a.dsp and a.dsp:gsub("%s", "") == "hl.dsp.window.close()" then return TESSERA_CLOSE end
    if a.space then return space(a) end
    if a.shell then return shortcut(a.shell) end
    if a.exec then return hl.dsp.exec_cmd((a.exec:gsub("%$TESSERA_SHELL", shellDir))) end
    -- (each app in a scope of its own: assets/scripts/app-scope.sh)
    if a.app then return hl.dsp.exec_cmd("'" .. shellDir .. "/assets/scripts/app-scope.sh' --id " .. a.app .. " -- env TESSERA_USER_DIR='" .. userDir .. "' '" .. shellDir .. "/assets/scripts/open-app.sh' " .. a.app) end
    if a.zoom then return zoom(a.zoom) end
    if a.dsp then
        local f, err = load("return " .. a.dsp, "dispatcher", "t", { hl = hl })
        if not f then return nil, err end
        local ok, d = pcall(f)
        if not ok then return nil, d end
        return d
    end
    return nil, "unknown action"
end

-- Keys already taken: a second bind on the same keys is skipped (it happens
-- when MOD is ALT in the sandbox, or a custom shortcut reuses a default's keys)
local taken = {}
-- The binds Hyprland refused (a key name it doesn't know, a typo): written
-- for Settings, which says so on their rows (audit #904)
local failed = {}
local function bindOne(e, user)
    if type(e.keys) ~= "string" then
        log("skipped " .. tostring(e.id) .. ": keys is not text")
        return
    end
    local keys = e.real and e.keys or keysOf(e.keys)
    local modifierKey = MOD == "SUPER" and "Super_L" or "Alt_L"
    -- The modifier is not in the modifier mask yet on its own key-down.
    -- Requiring SUPER + Super_L therefore misses the press that arms the tap.
    if e.action and e.action.shell == "superTap" and keys:upper():gsub("%s", "") == (MOD .. "+" .. modifierKey):upper() then
        keys = modifierKey
    end
    -- (its parts in any order: SUPER+CTRL+S and CTRL+SUPER+S are one; audit #63)
    local parts = {}
    for p in keys:upper():gsub("%s", ""):gmatch("[^+]+") do parts[#parts + 1] = p end
    table.sort(parts)
    local norm = table.concat(parts, "+")
    if taken[norm] then
        log("skipped " .. tostring(e.id) .. ": " .. keys .. " is already " .. taken[norm])
        return
    end
    local action, err = actionOf(e.action)
    if not action then
        log("skipped " .. tostring(e.id) .. ": " .. tostring(err))
        return
    end
    local opts = {}
    for k, v in pairs(e.opts or {}) do opts[k] = v end
    -- (Alt is also the apps' own: they hear it go down as before)
    if mainKey.roles and keys == modifierKey then opts.non_consuming = true end
    opts.description = (e.group or (user and "Custom" or "Other")) .. ": " .. (e.label or e.id)
    local ok, berr = pcall(hl.bind, keys, action, opts)
    if ok then
        taken[norm] = tostring(e.id)
        -- Lua-backed global dispatchers do not get the legacy global
        -- dispatcher's automatic release event. Deliver it explicitly, even
        -- after the modifier itself has gone up. The shell's arm/cancel state
        -- still decides whether this was a lone tap or part of a chord.
        -- Only for a tap of the modifier on its own: on a chord (say
        -- Super+Space) a release bind on the last key would fire on every
        -- release of that key, whatever else was held.
        if e.action.shell == "superTap" and keys == modifierKey then
            local releaseKey = keys
            -- (standalone there is no release event to tell apart: the release has its own name)
            local released, releaseError = pcall(hl.bind, releaseKey, UI and shortcut("superTapRelease") or action, {
                -- (no description: it showed in the shortcuts list as
                -- "Release tap modifier", which isn't one of its own)
                release = true, ignore_mods = true, non_consuming = true,
            })
            if not released then log("couldn't bind tap release: " .. tostring(releaseError)) end
        end
        -- A shortcut that also acts when let go (Dictation: held down, it
        -- listens until then): a release bind on its last key, whatever mods
        -- are still down. It fires on every release of that key, so the
        -- shell ignores one it didn't see pressed. (No description: it isn't
        -- a shortcut of its own in the list.)
        if e.action.release then
            local last = keys:match("([^+%s]+)%s*$")
            local released, releaseError = pcall(hl.bind, last, shortcut(e.action.release), {
                release = true, ignore_mods = true, non_consuming = true
            })
            if not released then log("couldn't bind release of " .. tostring(e.id) .. ": " .. tostring(releaseError)) end
        end
        -- Other Super shortcuts cancel a pending tap (with Alt the main key,
        -- main-key.lua hears every key pressed with it).
        if not mainKey.watches and e.action.shell ~= "superTap" and norm:find("^" .. MOD .. "%+") then
            pcall(hl.bind, keys, shortcut("superTapCancel"), {})
        end
    else
        log("couldn't bind " .. tostring(e.id) .. " (" .. keys .. "): " .. tostring(berr))
        failed[#failed + 1] = tostring(e.id)
    end
end
-- (each entry on its own: a wrong-typed one in keybinds.json is logged and
-- skipped, never an error that stops the rest of the config)
local function bind(e, user)
    local ok, err = pcall(bindOne, e, user)
    if not ok then log("skipped " .. tostring(type(e) == "table" and e.id) .. ": " .. tostring(err)) end
end

local defaults = json.read(here .. "/keymap.json")
if not defaults then
    log("keymap.json is missing or broken; no default keybinds")
    defaults = {}
end
local user = json.read(userDir .. "/keybinds.json")
if type(user) ~= "table" then user = {} end
local changes = type(user.keybinds) == "table" and user.keybinds or {}
local shortcuts = type(user.shortcuts) == "table" and user.shortcuts or {}

-- Keys a default had before, read as "not changed": a saved entry that still
-- says them is the old default, not a choice of yours (dynamic spaces, 27 Nov:
-- "move the window there and follow" went from Super+Shift+N to
-- Super+Alt+Ctrl+N, and Super+Shift+N is now "new space at N"). The same
-- list is in host/system/src/input/keymap.rs (OLD_DEFAULTS).
local OLD_DEFAULTS = {}
for i = 1, 10 do
    OLD_DEFAULTS["ws-move-" .. i] = "$MOD + SHIFT + " .. (i == 10 and "0" or tostring(i))
end
local function sameKeys(a, b)
    local function norm(k)
        local parts = {}
        for p in k:upper():gsub("%s", ""):gmatch("[^+]+") do parts[#parts + 1] = p end
        table.sort(parts)
        return table.concat(parts, "+")
    end
    return type(a) == "string" and type(b) == "string" and norm(a) == norm(b)
end

-- Changed defaults first, then your own shortcuts, then the untouched
-- defaults: what you set wins a clash
local later = {}
for _, e in ipairs(defaults) do
    local c = changes[e.id]
    if type(c) ~= "table" then c = nil end
    if c and OLD_DEFAULTS[e.id] and sameKeys(c.keys, OLD_DEFAULTS[e.id]) then
        local copy = {}
        for k, v in pairs(c) do copy[k] = v end
        copy.keys = nil
        c = copy
    end
    if not (c and c.disabled) then
        if c and c.keys then
            e.keys = c.keys
            bind(e, false)
        else
            later[#later + 1] = e
        end
    end
end
for _, e in ipairs(shortcuts) do
    if type(e) == "table" and e.keys and not e.disabled then bind(e, true) end
end
-- (digits, punctuation and letters your layout hasn't got are bound by their
-- place on the keyboard, 24 Dec: keypos.lua; nil on a US keyboard)
local okPlaces, places = pcall(function() return loadfile(here .. "/keypos.lua")(here, cfg, userDir) end)
for _, e in ipairs(later) do
    if okPlaces and places then
        local ok, k = pcall(function() return places(keysOf(e.keys), taken) end)
        if ok and k then e.keys, e.real = k, true end
    end
    bind(e, false)
end

-- Which ones Hyprland refused, for Settings → Keyboard: {"failed": [ids]} in
-- $XDG_RUNTIME_DIR/tessera-keybinds-failed.json (TESSERA_RUNTIME_DIR: tests), written on every load (an
-- empty list once they bind again; host/system/src/input/keymap.rs failed_binds)
do
    local run = TESSERA_RUNTIME_DIR or os.getenv("XDG_RUNTIME_DIR")
    if run and run ~= "" then
        local quoted = {}
        for i, id in ipairs(failed) do quoted[i] = '"' .. id:gsub('[%c"\\]', "") .. '"' end
        local f = io.open(run .. "/tessera-keybinds-failed.json", "w")
        if f then
            f:write('{"failed": [' .. table.concat(quoted, ", ") .. ']}\n')
            f:close()
        end
    end
end

-- The left button going down and up, for the drop shelf (a shake or an
-- edge while dragging: services/Shelf.qml). Non-consuming: apps still get
-- every click. No description: they aren't shortcuts in the list.
pcall(hl.bind, "mouse:272", shortcut("pointerDown"), { non_consuming = true, ignore_mods = true })
pcall(hl.bind, "mouse:272", shortcut("pointerUp"), { release = true, non_consuming = true, ignore_mods = true })

-- Esc cancels dictation while it listens or writes (the island's "Esc to
-- cancel"; tessera-ui does nothing with it otherwise). Non-consuming: the
-- app under it gets Esc as always.
pcall(hl.bind, "Escape", shortcut("dictateEscape"), { non_consuming = true })

-- Moving or resizing a window with Super and the mouse isn't a tap either
pcall(hl.bind, MOD .. " + mouse:272", shortcut("superTapCancel"), { non_consuming = true })
pcall(hl.bind, MOD .. " + mouse:273", shortcut("superTapCancel"), { non_consuming = true })

-- The tour's live key caps (host/shell/src/tour.rs, 30 Nov): while a tour
-- step waits for its shortcut the shell sets TESSERA_TOUR_KEYS, and each
-- modifier going down or up is told to it (tourKeyDown-<role>,
-- tourKeyUp-<role>; "mod" for the one $MOD is), so the island lights the
-- caps as they're held. Non-consuming and only telling: the keys and every
-- shortcut work exactly as always, with the shell up or not, flag or not.
-- The shortcut itself isn't touched here: the shell's own handling of it
-- (shortcuts.rs) holds it a moment for the guide's pop, then does it.
do
    local roles = {
        Super_L = "super", Super_R = "super", Control_L = "ctrl", Control_R = "ctrl",
        Alt_L = "alt", Alt_R = "alt", Shift_L = "shift", Shift_R = "shift",
    }
    for key, role in pairs(roles) do
        local function tell(dir)
            return function()
                if not rawget(_G, "TESSERA_TOUR_KEYS") then return end
                if role == MOD:lower() then
                    hl.dispatch(hl.dsp.global("tessera:tourKey" .. dir .. "-mod"))
                end
                hl.dispatch(hl.dsp.global("tessera:tourKey" .. dir .. "-" .. role))
            end
        end
        pcall(hl.bind, key, tell("Down"), { non_consuming = true, ignore_mods = true })
        pcall(hl.bind, key, tell("Up"), { release = true, non_consuming = true, ignore_mods = true })
    end
end

-- Another main key than Super, and Alt and Super swapped (Settings →
-- Keyboard, 30 Dec): keyboard.mainKey (super | alt | caps) and
-- keyboard.swapAltSuper in config.json. keybinds.lua asks this file how to
-- bind; the login screen never reads it.
--   super  as always
--   alt    the shortcuts are on Alt, and those with Alt move to Super, so no
--          two clash. The few everyone knows stay on Alt (STAYS), and the
--          main-key ones on the same keys are on Super (Super+Tab)
--   caps   Caps Lock is another Super (xkb caps:super)
-- Swapped: the left Alt and Super keys (xkb altwin:swap_lalt_lwin; the right
-- Alt is AltGr on many layouts, and types letters there). The xkb options are
-- added to yours, and left out when one of yours moves the same keys.
--
-- A choice is tried before it's kept (host input/main_key.rs):
-- tessera-main-key-try.json in the runtime folder has it with the second it
-- ends. This file then has the config read again, so the keys come back even
-- with the shell gone. core/src/mainkey.rs has the same rules for the labels.
local here, userDir = ...
local json = dofile(here .. "/json.lua")

local ends -- ms until a choice being tried goes back
local function choice()
    local c = json.read(userDir .. "/config.json")
    local k = type(c) == "table" and type(c.keyboard) == "table" and c.keyboard or {}
    local run = TESSERA_RUNTIME_DIR or os.getenv("XDG_RUNTIME_DIR")
    if run and run ~= "" then
        local t = json.read(run .. "/tessera-main-key-try.json")
        local left = type(t) == "table" and type(t["until"]) == "number" and t["until"] - os.time() or 0
        -- (never longer than a try is: a clock set back can't keep it)
        if left > 0 and left <= 60 then
            ends = left * 1000 + 500
            return t.mainKey, t.swapAltSuper == true
        end
    end
    return k.mainKey, k.swapAltSuper == true
end
local ok, main, swap = pcall(choice)
if not ok then main, swap = "super", false end

local M = {}
-- (the sandbox has its own main key: another desktop has Super)
local fixed = rawget(_G, "TESSERA_MOD")
M.mod = fixed or (main == "alt" and "ALT" or "SUPER")
M.roles = not fixed and main == "alt"

-- With Alt the main key, what stays on Alt: switching and closing windows,
-- a terminal, power
local STAYS = { ["|TAB"] = true, ["SHIFT|TAB"] = true, ["|F4"] = true, ["CTRL|T"] = true, ["CTRL|DELETE"] = true, ["|ALT_L"] = true }

-- "$MOD + SHIFT + S" as Hyprland binds it
function M.real(keys)
    local mods, rest, tap = {}, {}, false
    for part in keys:gmatch("[^+]+") do
        local key = part:match("^%s*(.-)%s*$")
        local up = key:upper()
        if up == "$MOD" or up == "SUPER" or up == "MOD4" or up == "WIN" or up == "META" then mods.main = true
        elseif up == "ALT" or up == "MOD1" then mods.alt = true
        elseif up == "CTRL" or up == "CONTROL" then mods.ctrl = true
        elseif up == "SHIFT" then mods.shift = true
        elseif up == "$MODKEY" or up == "SUPER_L" then tap = true
        elseif key ~= "" then rest[#rest + 1] = key end
    end
    if tap then
        mods.main, mods.alt = false, true
        table.insert(rest, 1, "Alt_L")
    elseif mods.main ~= mods.alt then
        local held = {}
        if mods.ctrl then held[#held + 1] = "CTRL" end
        if mods.shift then held[#held + 1] = "SHIFT" end
        if not STAYS[table.concat(held, "+") .. "|" .. table.concat(rest, "+"):upper()] then
            mods.main, mods.alt = mods.alt, mods.main
        end
    end
    local out = {}
    for _, m in ipairs({ { "main", "SUPER" }, { "ctrl", "CTRL" }, { "alt", "ALT" }, { "shift", "SHIFT" } }) do
        if mods[m[1]] then out[#out + 1] = m[2] end
    end
    for _, k in ipairs(rest) do out[#out + 1] = k end
    return table.concat(out, " + ")
end

-- Yours, with Tessera's added; as they are when one of them moves the same keys
function M.options(yours, main_, swap_)
    local list, caps, alt = {}, false, false
    for part in (yours or ""):gmatch("[^,]+") do
        local o = part:match("^%s*(.-)%s*$")
        if o ~= "" and o ~= "[[EMPTY]]" then
            list[#list + 1] = o
            if o:find("caps") and not o:find("^shift:") then caps = true end
            if (o:find("^altwin:") and not o:find("^altwin:menu") and o ~= "altwin:prtsc_rwin") or (o:find("^ctrl:") and (o:find("alt") or o:find("win"))) then alt = true end
        end
    end
    if main_ == "caps" and not caps then list[#list + 1] = "caps:super" end
    if swap_ and not alt then list[#list + 1] = "altwin:swap_lalt_lwin" end
    return table.concat(list, ",")
end

-- After custom.lua (hyprland.lua's last line), so your options are known
local applied = false
function TESSERA_MAIN_KEY_APPLY()
    if applied then return end
    applied = true
    if main ~= "caps" and not swap then return end
    local yours = hl.get_config("input:kb_options")
    yours = type(yours) == "string" and yours or ""
    local want = M.options(yours, main, swap)
    if want ~= yours then hl.config({ input = { kb_options = want } }) end
end
-- (timers only once Hyprland is running, as in findpointer.lua: one made while
-- it first reads its config crashes 0.57, at every login. The second is for a
-- hyprland.lua of yours without the line that applies the options)
local late = main == "caps" or swap
local function start()
    if ends then TESSERA_MAIN_KEY_TIMER = hl.timer(function() hl.exec_cmd("hyprctl reload config-only") end, { timeout = ends, type = "oneshot" }) end
    if late then TESSERA_MAIN_KEY_LATE = hl.timer(function() pcall(TESSERA_MAIN_KEY_APPLY) end, { timeout = 50, type = "oneshot" }) end
end
if ends or late then
    local up, mon = pcall(hl.get_active_monitor)
    if up and mon then
        pcall(start)
    else
        pcall(function() hl.on("hyprland.start", start) end)
    end
end

-- Alt alone opens the Overview, Alt+F is the app's: Hyprland only tells the
-- shell of its own shortcuts, so any key pressed with it ends the tap here
if M.roles then
    local held = false
    -- (both Alts and the left Super: a swap may be yours, or left out)
    local alt = { [64] = true, [108] = true, [133] = true }
    M.watches = pcall(hl.on, "input.keyboard.key", function(code, _, state)
        if alt[code] then
            held = state == 1
        elseif held and state == 1 then
            held = false
            hl.dispatch(hl.dsp.global("tessera:superTapCancel"))
        end
    end)
end
return M

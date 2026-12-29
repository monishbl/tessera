-- The NVIDIA GPU draws the desktop when a monitor is plugged into it
-- (Settings → Displays → "Draw on the NVIDIA GPU", displays.discreteGpu;
-- off by default). GitHub #3: on a hybrid laptop with only an external
-- monitor, wired to the NVIDIA GPU, the built-in GPU drew every frame and
-- copied it across.
--
-- Decided at each login, never on a reload (Hyprland picks its GPUs once):
--   * only when NVIDIA's kernel mode setting is on, both GPUs' nodes are
--     there, and one of NVIDIA's outputs has a monitor connected; else the
--     built-in GPU draws, as without the setting (the laptop's own screen
--     works with nothing plugged in);
--   * AQ_DRM_DEVICES lists NVIDIA's card first, then the others (the
--     laptop's screen still works, through the other GPU). One you set
--     yourself (custom.lua, the environment) is never touched;
--   * a guard: "trying <Hyprland instance>" is written before (a reload in
--     the same instance leaves it be); the shell writes "ok <instance>" once it
--     started (launch-shell.sh). Still "trying" at the next login: that try
--     never reached the desktop, so this one doesn't try, says "failed", and
--     Settings says so (turning the setting on again clears it).
-- Anything missing or unreadable: nothing is done.
-- TESSERA_SYSFS / TESSERA_DEV / TESSERA_GPU_STATE move /sys, /dev and the
-- state file (tests).

local here = TESSERA_HYPR_DIR or (debug.getinfo(1, "S").source:match("^@(.*)/[^/]*$") or ".")
local sys = os.getenv("TESSERA_SYSFS") or "/sys"
local dev = os.getenv("TESSERA_DEV") or "/dev"
local userDir = TESSERA_USER_DIR or ((os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")) .. "/tessera")
local stateHome = os.getenv("XDG_STATE_HOME")
if stateHome == nil or stateHome == "" then stateHome = os.getenv("HOME") .. "/.local/state" end
local statePath = os.getenv("TESSERA_GPU_STATE") or (stateHome .. "/tessera/discrete-gpu")

local function read(path)
    local f = io.open(path, "r")
    if not f then return nil end
    local t = f:read("*a")
    f:close()
    return t and t:gsub("%s+$", "") or nil
end

-- Is NVIDIA's kernel mode setting on? Its drivers (535 to 590 at least) let only root
-- read the setting (nvidia-drm-linux.c: module_param_named(modeset, …, 0400)),
-- so this never came on for anyone with one (29 Dec). Then: NVIDIA's cards
-- have outputs in /sys only with mode setting on (nvidia-drm registers no
-- connectors without it)
local function modeset(cards)
    local f, _, code = io.open(sys .. "/module/nvidia_drm/parameters/modeset", "r")
    if f then
        local t = f:read("*a") or ""
        f:close()
        return t:match("^Y") ~= nil
    end
    if code ~= 13 then return false end -- (13: not allowed to read it; else no such driver)
    for _, c in ipairs(cards) do if c.vendor == "0x10de" and c.outputs then return true end end
    return false
end

local function write(text)
    os.execute("mkdir -p '" .. statePath:match("^(.*)/[^/]*$") .. "' 2>/dev/null")
    local f = io.open(statePath, "w")
    if f then f:write(text .. "\n"); f:close() end
end

-- What to do, from what's here (returns the AQ_DRM_DEVICES value, or nil and why)
function TESSERA_DISCRETE_GPU_PLAN(facts)
    if not facts.want then return nil, "off" end
    if facts.yours then return nil, "yours" end
    -- (decided in this same Hyprland already, "trying" or "ok": a config
    -- reload; the GPUs stay as they are)
    if facts.instance ~= "" and (facts.state == "trying " .. facts.instance or facts.state == "ok " .. facts.instance) then return nil, "reload" end
    if facts.state and facts.state:match("^trying") then return nil, "failed" end
    if facts.state == "failed" then return nil, "failed" end
    if not facts.modeset then return nil, "modeset" end
    local nvidia, others, gpus = {}, {}, 0
    for _, c in ipairs(facts.cards) do
        if c.node then
            if c.vendor == "0x10de" then nvidia[#nvidia + 1] = c else others[#others + 1] = c end
            if c.vendor and c.vendor ~= "0x10de" then gpus = gpus + 1 end -- (a USB display adapter, DisplayLink's, has no vendor)
        end
    end
    if #nvidia == 0 or gpus == 0 then return nil, "not hybrid" end
    local plugged = false
    for _, c in ipairs(nvidia) do if c.connected then plugged = true end end
    if not plugged then return nil, "no monitor on NVIDIA" end
    local list = {}
    for _, c in ipairs(nvidia) do list[#list + 1] = c.node end
    for _, c in ipairs(others) do list[#list + 1] = c.node end
    return table.concat(list, ":"), "nvidia"
end

local function facts()
    local f = { cards = {}, state = read(statePath), instance = os.getenv("HYPRLAND_INSTANCE_SIGNATURE") or "" }
    local json = dofile(here .. "/json.lua")
    local c = json.read(userDir .. "/config.json")
    f.want = type(c) == "table" and type(c.displays) == "table" and c.displays.discreteGpu == true
    local mine = os.getenv("AQ_DRM_DEVICES")
    f.yours = mine ~= nil and mine ~= ""
    local ok, p = pcall(io.popen, "ls -1 '" .. sys .. "/class/drm' 2>/dev/null")
    if not ok or not p then return f end
    local names = {}
    for name in p:lines() do names[#names + 1] = name end
    p:close()
    local byCard = {}
    for _, name in ipairs(names) do
        local n = name:match("^card(%d+)$")
        if n then
            local node = dev .. "/dri/card" .. n
            local h = io.open(node, "r")
            if h then h:close() end
            local card = { vendor = read(sys .. "/class/drm/" .. name .. "/device/vendor"), node = h and node or nil, connected = false }
            byCard[n] = card
            f.cards[#f.cards + 1] = card
        end
    end
    for _, name in ipairs(names) do
        local n = name:match("^card(%d+)%-")
        if n and byCard[n] then byCard[n].outputs = true end
        if n and byCard[n] and read(sys .. "/class/drm/" .. name .. "/status") == "connected" then
            byCard[n].connected = true
        end
    end
    f.modeset = modeset(f.cards)
    return f
end

local ok, f = pcall(facts)
if not ok or type(f) ~= "table" then return end
local devices, why = TESSERA_DISCRETE_GPU_PLAN(f)
if devices then
    write("trying " .. f.instance)
    hl.env("AQ_DRM_DEVICES", devices)
    -- (NVIDIA's own VA-API and GLX, as gpu.lua has them for an NVIDIA-only computer)
    hl.env("LIBVA_DRIVER_NAME", "nvidia")
    hl.env("__GLX_VENDOR_LIBRARY_NAME", "nvidia")
    hl.env("NVD_BACKEND", "direct")
elseif why == "failed" and f.state ~= "failed" then
    write("failed")
end

-- Liquid Glass: loads the tessera-glass plugin, if it's been built
-- (tools/build-plugin.sh), once Hyprland has started (loading while the config
-- is parsed is too early: there's no renderer yet). If it's missing or built
-- for another Hyprland version, nothing breaks: the shell uses Frosted glass.
--
-- A start that crashed with the plugin loaded (a Hyprland whose functions
-- changed under the plugin's hooks) must not be tried again, or the login
-- loops into the crash. So a mark is left before the load (audit #183):
--   trying <size of the .so> <boot> <Hyprland's pid> <tries>
-- and goes 30 s after a load that held, when Hyprland ends as it should (a
-- logout, a restart: below, and the plugin's own exit, which also runs when
-- Hyprland is ended by a signal), and with a rebuild (tools/build-plugin.sh,
-- the updater).
-- One still there at the next start (24 Dec: any was taken for a crash, so a
-- restart or a flat battery within 30 s of a login turned glass off for good):
--   * in the same boot: Hyprland went down without a word, so it crashed;
--   * from another boot: a crash if Hyprland left a crash report. If not, the
--     power went: tried once more, and the second time in a row it counts
--     (a crash that takes the whole computer with it leaves no report).
-- A crash is kept as "failed <size>": skipped until there's another build.
-- TESSERA_PROC / TESSERA_CRASH_REPORTS move /proc and Hyprland's reports (tests).
local data = (os.getenv("XDG_DATA_HOME") ~= nil and os.getenv("XDG_DATA_HOME") ~= "") and os.getenv("XDG_DATA_HOME") or (os.getenv("HOME") .. "/.local/share")
local cache = (os.getenv("XDG_CACHE_HOME") ~= nil and os.getenv("XDG_CACHE_HOME") ~= "") and os.getenv("XDG_CACHE_HOME") or ((os.getenv("HOME") or "") .. "/.cache")
local proc = os.getenv("TESSERA_PROC") or "/proc"
local reports = os.getenv("TESSERA_CRASH_REPORTS") or (cache .. "/hyprland")
local mark = data .. "/tessera/tessera-glass.loading"

local function line(path)
    local f = io.open(path, "r")
    if not f then return nil end
    local t = f:read("*l")
    f:close()
    return t
end
local function write(text)
    local f = io.open(mark, "w")
    if f then f:write(text .. "\n"); f:close() end
end

-- What to do about the mark (nil: none): "load" and which try it is, or
-- "failed". reported(pid): did that Hyprland leave a crash report?
function TESSERA_GLASS_PLAN(was, size, boot, reported)
    if not was then return "load", 1 end
    -- (only the size: a mark from before 24 Dec)
    if was == "failed " .. size or was == size then return "failed" end
    local s, b, pid, tries = was:match("^trying (%S+) (%S+) (%S+) (%d+)$")
    if s ~= size then return "load", 1 end
    if b == boot or reported(pid) or tonumber(tries) >= 2 then return "failed" end
    return "load", tonumber(tries) + 1
end

-- The first that's there: TESSERA_GLASS_PLUGIN (a path, or a list: the
-- repo's own build in the tty session), then the installed one.
local candidates = {}
if type(TESSERA_GLASS_PLUGIN) == "table" then
    for _, p in ipairs(TESSERA_GLASS_PLUGIN) do table.insert(candidates, p) end
elseif TESSERA_GLASS_PLUGIN then
    table.insert(candidates, TESSERA_GLASS_PLUGIN)
end
table.insert(candidates, data .. "/tessera/tessera-glass.so")

local config = (os.getenv("XDG_CONFIG_HOME") ~= nil and os.getenv("XDG_CONFIG_HOME") ~= "") and os.getenv("XDG_CONFIG_HOME") or ((os.getenv("HOME") or "") .. "/.config")
local refused = (os.getenv("TESSERA_ROOT") and os.getenv("TESSERA_ROOT") .. "/shell" or config .. "/quickshell/tessera") .. "/assets/scripts/glass-refused.sh"

local pid = (line(proc .. "/self/stat") or ""):match("^%d+") or "0"
-- (all of it at the start only: this file runs again on every config reload,
-- where nothing is loaded)
hl.on("hyprland.start", function()
    for _, plugin in ipairs(candidates) do
        local f = io.open(plugin, "r")
        if f then
            local size = string.format("%d", f:seek("end"))
            f:close()
            local boot = line(proc .. "/sys/kernel/random/boot_id") or "?"
            local todo, try = TESSERA_GLASS_PLAN(line(mark), size, boot, function(p)
                return line(reports .. "/hyprlandCrashReport" .. p .. ".txt") ~= nil
            end)
            if todo == "failed" then
                write("failed " .. size)
                -- (once something shows notifications: the shell isn't up yet)
                hl.exec_cmd("gdbus wait --session --timeout 60 org.freedesktop.Notifications; " ..
                    "notify-send -a Tessera -u critical 'The glass effect is off' " ..
                    "'Hyprland stopped the last time the glass plugin loaded, so it stays off: glass is Frosted. " ..
                    "Settings → Appearance rebuilds it for this Hyprland.'")
            else
                local trying = "trying " .. size .. " " .. boot .. " " .. pid .. " " .. try
                write(trying)
                -- (it goes only while this Hyprland still runs, and only if
                -- it's still this start's: after a crash this shell lives on)
                -- (refused: a library of Hyprland's was updated since it was
                -- built. glass-refused.sh builds it again, once per update)
                hl.exec_cmd("hyprctl plugin load '" .. plugin .. "' 2>&1 | grep -qi mismatch && bash '" .. refused .. "' & sleep 30; " ..
                    "kill -0 " .. pid .. " && grep -qxF '" .. trying .. "' '" .. mark .. "' && rm -f '" .. mark .. "'")
            end
            return
        end
    end
end)
-- Hyprland ends as it should: whatever happens next isn't the plugin's doing
hl.on("hyprland.shutdown", function()
    local was = line(mark)
    if was and was:match("^trying %S+ %S+ (%d+) ") == pid then os.remove(mark) end
end)

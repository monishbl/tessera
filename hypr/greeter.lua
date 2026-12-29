-- Tessera login screen: the compositor greetd runs for its "greeter" user
-- (installed to /usr/share/tessera by ./install.sh --greeter). It shows the
-- Tessera greeter and exits once you log in, so greetd can start your session.

hl.config({
    general = { gaps_in = 0, gaps_out = 0, border_size = 0 },
    decoration = {
        rounding = 0,
        blur = { enabled = true, size = 8, passes = 3, new_optimizations = true, xray = false, popups = false }
    },
    animations = { enabled = false }, -- the greeter animates itself
    misc = { disable_hyprland_logo = true, disable_splash_rendering = true, force_default_wallpaper = 0 },
    ecosystem = { no_update_news = true, no_donation_nag = true }
})

-- The system's keyboard layout, so a password is typed as it is in your
-- session (the root helper writes keyboard.lua from localectl's setting; none
-- means "us"), and the number pad on, as in the session
hl.config({ input = { numlock_by_default = true } })
pcall(dofile, "/usr/share/tessera/keyboard.lua")

-- (a projector or a display without a size came up twice as large, 1024x768 as
-- 512x384: a scale that leaves room for the password field)
pcall(dofile, "/usr/share/tessera/shell/assets/scripts/display-scale.lua")

hl.layer_rule({ match = { namespace = "tessera:.*" }, blur = true })
hl.layer_rule({ match = { namespace = "tessera:.*" }, ignore_alpha = 0.4 })
hl.layer_rule({ match = { namespace = "tessera:wallpaper" }, blur = false })

-- The login screen in its style (greeter-start.sh reads greeter.json; a copy
-- from before it had one starts the shell's greeter as it is)
hl.on("hyprland.start", function()
    hl.exec_cmd("sh -c 'S=/usr/share/tessera/shell/assets/scripts/greeter-start.sh; if [ -f \"$S\" ]; then bash \"$S\"; else TESSERA_GREETER_WALLPAPER=/usr/share/tessera/wallpaper.jpg qs -p /usr/share/tessera/shell/greeter.qml; fi; hyprctl dispatch \"hl.dsp.exit()\"'")
end)

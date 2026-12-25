-- Shell glass: liquid glass draws its own blurred backdrop; frosted glass shows
-- Hyprland's blur of the windows behind. Blur only where the glass is (alpha
-- above the soft shadows, which stay unblurred).
hl.layer_rule({ match = { namespace = "tessera:.*" }, no_anim = true }) -- the shell animates itself
hl.layer_rule({ match = { namespace = "tessera:.*" }, blur = true })
hl.layer_rule({ match = { namespace = "tessera:.*" }, ignore_alpha = 0.4 })
-- (The menu bar takes blur: the island's glass is drawn there.)
hl.layer_rule({ match = { namespace = "tessera:(wallpaper|background|corners|hotcorner|lockveil|dim|display-connect|fshud|circle|assistant)" }, blur = false }) -- (fading veils would blur, then snap sharp; a full-screen effect (Circle to Search, the assistant's edge light) would blur the screen behind it every frame)

-- Menus and dropdowns of XWayland apps (Electron ones like Webex, Slack…)
-- are windows of their own with no class or title. With focus following the
-- pointer, moving onto one took focus from its app, and the menu closed.
-- They never take focus (Hyprland's own recommended rule).
hl.window_rule({
    name = "tessera-xwayland-popups",
    match = { class = "^$", title = "^$", xwayland = true, float = true, fullscreen = false, pin = false },
    no_focus = true
})

-- Claude's Quick Entry (Ctrl+Alt+Space, or its tray icon): a mostly
-- transparent XWayland window that closes when it loses focus. Undecorated
-- and unblurred, so only its prompt bar shows; it keeps focus until you send
-- or press Esc (with focus following the pointer, moving off it closed it).
-- Claude's main window isn't floating, so it isn't matched.
hl.window_rule({
    name = "tessera-claude-quick-entry",
    match = { class = "^Claude$", title = "^Claude$", xwayland = true, float = true },
    stay_focused = true, no_blur = true, no_shadow = true, decorate = false, border_size = 0, rounding = 0,
    opacity = "1.0 override 1.0 override"
})

-- Settings window floats like an app window
hl.window_rule({ match = { title = "^Tessera Settings$" }, float = true })
hl.window_rule({ match = { title = "^Tessera Settings$" }, center = true })

-- Tessera's quick-look browser (tessera-web: links, Circle to Search's
-- "Search the web", Wi-Fi sign-in pages, Quick Look, account sign-in): a
-- floating window with no border, centred at about two thirds of the screen,
-- its corners the theme's window corners (look.lua's rounding). Its bar is
-- glass, so Hyprland's blur shows through it (with GTK 4.24 only where the
-- app asks for it, its bar's backdrop-filter: web/src/theme.rs); its pages are opaque, so the
-- window transparency setting never makes a page see-through. --from/--at
-- place it themselves (a rule of their own while it opens: web/src/place.rs).
hl.window_rule({
    name = "tessera-web",
    match = { class = "^tessera-web$" },
    float = true, center = true, border_size = 0,
    size = "(monitor_w*0.66) (monitor_h*0.7)",
    opacity = "1.0 override 1.0 override"
})

-- A kept tessera-web window (its pin, Ctrl+K) is an app's window, not a
-- quick look: it maps again under the class tessera-web-kept (web/src/main.rs,
-- set_kept), which the rule above (^tessera-web$) doesn't match, so it is
-- never floated, centred or sized by it; it tiles or floats like any app and
-- shows in Alt-Tab and the dock. Its pages stay opaque.
hl.window_rule({
    name = "tessera-web-kept",
    match = { class = "^tessera-web-kept$" },
    opacity = "1.0 override 1.0 override"
})

-- tessera-web --render (Search's live web results, desktop web clips) draws
-- pages out of sight in a window that is never shown, so it never maps one.
-- Should one ever be mapped, it goes straight to a hidden workspace: no
-- focus, no animation, no blur or shadow (and the shell's window lists
-- leave its class out: tessera_core::weblink::is_render_class). (pcall: a
-- Hyprland without one of these never loses the rules after it)
pcall(hl.window_rule, {
    name = "tessera-web-render",
    match = { class = "^tessera-web-render$" },
    workspace = "special:tessera-render silent", float = true,
    no_focus = true, no_initial_focus = true, no_anim = true, no_blur = true, no_shadow = true
})

-- File pickers and account dialogs float, centred, on top. Opened from a
-- floating window (Settings' "Choose…", Connect Google), a tiled one would
-- sit behind it, as floating windows stay above tiled ones. The portals'
-- own windows: their file chooser, and the screen-sharing and app pickers.
for _, m in ipairs({
    { class = "^(org\\.freedesktop\\.impl\\.portal\\.desktop\\.kde|xdg-desktop-portal-gtk|xdg-desktop-portal-gnome|hyprland-share-picker)$" },
    { class = "^(org\\.tessera\\.GoogleSignIn|org\\.gnome\\.OnlineAccounts|polkit-kde-authentication-agent-1|org\\.kde\\.polkit-kde-authentication-agent-1)$" },
    -- (Tessera's own file picker prefers zenity, then kdialog: pick-file.py)
    { class = "^([Zz]enity|org\\.gnome\\.Zenity|kdialog|org\\.kde\\.kdialog)$" },
}) do
    hl.window_rule({ match = m, float = true })
    hl.window_rule({ match = m, center = true })
end
hl.window_rule({
    match = { class = "^(org\\.freedesktop\\.impl\\.portal\\.desktop\\.kde|xdg-desktop-portal-gtk|xdg-desktop-portal-gnome)$" },
    size = "(monitor_w*0.6) (monitor_h*0.7)"
})
hl.window_rule({ match = { class = "^(org.pulseaudio.pavucontrol|nm-connection-editor|blueman-manager)$" }, float = true })

-- The title of a browser's picture-in-picture window, in the browser's own
-- language (24 Dec: only the English one was known, so elsewhere the video
-- opened as a tiled window). There's nothing else to know it by: its class is
-- the browser's. Chromium's words for each language, then Firefox's where
-- they differ; upper or lower case, and a space, hyphen or nothing between
-- the words, are all the same here.
local PIP_TITLES = {
    "picture in picture", "mode pip (picture in picture)", "pip 모드",
    "prent in prent", "በሥዕል ውስጥ ሥዕል", "نافذة ضمن النافذة", "картина в картината", "ছবির মধ্যে ছবি",
    "imatge sobre imatge", "obraz v obraze", "integreret billede", "bild im bild", "pantalla en pantalla",
    "imagen en imagen", "pilt pildis", "تصویردرتصویر", "kuva kuvassa", "ચિત્રમાં ચિત્ર", "תמונה בתוך תמונה",
    "पिक्चर में पिक्चर", "slika u slici", "kép a képben", "ピクチャー イン ピクチャー", "ಚಿತ್ರದಲ್ಲಿ ಚಿತ್ರ",
    "vaizdas vaizde", "attēls attēlā", "ചിത്രത്തിനുള്ളിലെ ചിത്രം", "चित्रात चित्र", "gambar dalam gambar",
    "bilde i bilde", "scherm in scherm", "obraz w obrazie", "ecrã no ecrã", "картинка в картинке",
    "slika v sliki", "слика у слици", "bild i bild", "picha ndani ya picha", "பிக்ச்சர் இன் பிக்ச்சர்",
    "చిత్రంలో చిత్రం", "การแสดงภาพซ้อนภาพ", "pencere içinde pencere", "картинка в картинці",
    "تصویر میں تصویر", "hình trong hình", "画中画", "子母畫面",
    "incrustation vidéo", "imagen superpuesta", "画面中画面",
}
local PIP
do
    local alt = {}
    for i, t in ipairs(PIP_TITLES) do
        -- (\u{a0}: a space that doesn't break, in the French, Czech and Polish)
        alt[i] = t:gsub("[()]", "\\%0"):gsub(" ", "[- \u{a0}]?")
    end
    PIP = "(?i)^(" .. table.concat(alt, "|") .. ")$"
end

-- Fully opaque whatever the window transparency setting (Settings →
-- Appearance): video, games and YouTube keep their colours exact
for _, m in ipairs({
    { class = "(?i)^(mpv|vlc|org\\.videolan\\.VLC|io\\.github\\.celluloid_player\\.Celluloid|smplayer|com\\.github\\.rafostar\\.Clapper|org\\.gnome\\.Totem|com\\.obsproject\\.Studio)$" },
    { class = "(?i)^(steam_app.*|gamescope|heroic|lutris|net\\.lutris\\.Lutris|com\\.heroicgameslauncher\\.hgl|.*\\.exe)$" },
    { title = "(?i).*YouTube.*" },
    { title = PIP },
}) do
    hl.window_rule({ match = m, opacity = "1.0 override 1.0 override" })
end

-- Picture in Picture (Firefox, Chromium): a small video in the bottom-right
-- corner, on every space, keeping its shape. (Move takes plain numbers here.)
hl.window_rule({
    match = { title = PIP },
    float = true, pin = true, keep_aspect_ratio = true,
    size = "480 270", move = "monitor_w-480-24 monitor_h-270-24"
})

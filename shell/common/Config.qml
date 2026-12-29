pragma Singleton
import QtQuick
import Quickshell
import Quickshell.Io

// User settings, persisted to $XDG_CONFIG_HOME/tessera/config.json. Edits to the
// file apply live; changes made from the UI are written back.
Singleton {
    id: root

    readonly property string dir: Paths.config
    property alias options: adapter
    property bool ready: false

    Process {
        running: true
        command: ["mkdir", "-p", root.dir]
    }

    Timer {
        id: writeTimer
        interval: 300 // after a slider stops moving, not on every step
        onTriggered: root.save()
    }

    // The adapter writes only the settings it declares, and the file holds
    // more (the Rust shell's own, per-display and per-app maps): the file as
    // it was is kept first, and what the adapter left out goes back in after
    // its write, under the shell's settings lock (settings_file.py keep /
    // fill: only keys missing are added, never a value changed). A save asked
    // for meanwhile runs after (compat, audit #667)
    readonly property string helper: Quickshell.shellDir + "/assets/scripts/settings_file.py"
    readonly property string kept: Paths.state + "/.config-kept.json"
    property bool saveAgain: false
    function save() {
        if (keepProc.running || fillProc.running) {
            root.saveAgain = true;
            return;
        }
        keepProc.running = true;
    }
    Process {
        id: keepProc
        command: ["python3", "-I", root.helper, "keep", file.path, root.kept]
        onExited: code => {
            file.writeAdapter();
            // (only with a copy of what was there: else as before, adapter alone)
            if (code === 0)
                fillProc.running = true;
            else if (root.saveAgain) {
                root.saveAgain = false;
                root.save();
            }
        }
    }
    Process {
        id: fillProc
        command: ["python3", "-I", root.helper, "fill", file.path, root.kept]
        onExited: {
            if (root.saveAgain) {
                root.saveAgain = false;
                root.save();
            }
        }
    }

    FileView {
        id: file
        path: root.dir + "/config.json"
        watchChanges: true
        // (the write is done when writeAdapter returns: fill runs after it)
        blockWrites: true
        onFileChanged: reload()
        onAdapterUpdated: writeTimer.restart()
        onLoaded: {
            // The display switch cue was on/off before it had styles. Empty
            // already reads as glow (SpaceSwitch, displays.qml), so only an
            // old "off" is written: a settings file the Rust shell made has
            // no switchCue, and writing it rewrote the whole file at the first
            // load of this fallback (compat, audit #668)
            if (adapter.workspaces.switchCue === "" && !adapter.workspaces.dimOthers)
                adapter.workspaces.switchCue = "off";
            // 30 Oct: the anime tab and the gaming overlays are off unless
            // you turn them on again (once, for settings saved before then)
            if (adapter.defaultsVersion < 1) {
                adapter.sidebar.booru = false;
                adapter.defaultsVersion = 1;
            }
            // 3 Nov: the welcome screen (modules/welcome) shows once, on a
            // new setup. Settings saved before it (no "welcome" in the file)
            // count as welcomed; a file written from the defaults, or by
            // install.sh, has `welcome.done: false`
            if (adapter.defaultsVersion < 2) {
                if (!text().includes('"welcome"'))
                    adapter.welcome.done = true;
                adapter.defaultsVersion = 2;
            }
            // 3 Nov: app icons start in each look's own style (each app's
            // own logo, Clear in Glass, Themed in Material) unless one was picked
            if (adapter.defaultsVersion < 3) {
                if (adapter.appearance.iconStyle === "default")
                    adapter.appearance.iconStyle = "look";
                // and the pointer is Bibata in both looks (the macOS one goes)
                if (adapter.appearance.cursor === "macos")
                    adapter.appearance.cursor = "bibata";
                adapter.defaultsVersion = 3;
            }
            // 4 Nov: Tessera's mark is the badge: the menu icon and the
            // screenshot editor saved under its old name (or the badge's own
            // choice, "circle") are Tessera's
            if ([OldNames.settingValue, "circle"].includes(adapter.appearance.menuIcon))
                adapter.appearance.menuIcon = "tessera";
            if (adapter.screenshot.editor === OldNames.settingValue)
                adapter.screenshot.editor = "tessera";
            root.ready = true;
        }
        onLoadFailed: error => {
            if (error === FileViewError.FileNotFound)
                writeAdapter();
            root.ready = true;
        }

        JsonAdapter {
            id: adapter

            property JsonObject google: JsonObject {
                property string taskListId: "" // "<account>|<list id>"; empty = keep new tasks local
                property string newEventCalendar: "" // "<account>|<calendar id>"; empty = this computer
                property list<string> hiddenCalendars: [] // "<account>|<calendar id>" not shown (Settings → Google)
            }
            // Earbuds nearby: Google Fast Pair (services/FastPair)
            property JsonObject fastPair: JsonObject {
                property bool enabled: true
                property string when: "always" // always | menu: only while Bluetooth's menu or page is open (Rust shell)
            }
            // An Android phone (services/Phone, Settings -> Phone)
            property JsonObject phone: JsonObject {
                property bool enabled: true // look for phones (adb)
                property bool dock: true // in the Dock while connected
                property bool screenOff: true // its screen stays off while it's shown here
                property string camera: "back" // as a webcam: back | front
                // Mira's phone Continuity (the Rust shell only: host-sharing's mira.rs,
                // surfaces/lock): the phone's notifications here; the lock screen
                // unlocked by the linked phone (off), only over a cable
                property bool mirrorNotifications: true
                property bool unlockWithPhone: false
                property bool unlockWiredOnly: true
            }
            // iCloud and Microsoft 365 (services/CloudAccounts)
            property JsonObject cloud: JsonObject {
                property list<string> hiddenCalendars: [] // "<account>|<calendar id>" not shown
            }

            // (written by the installer and the Rust shell's Software Update:
            // declared so the fallback keeps them; "" = not offered yet)
            property JsonObject features: JsonObject {
                property list<string> chosen: []
                property list<string> declined: []
                property string offer: "" // "pending" | "done"
            }

            property JsonObject appearance: JsonObject {
                property string mode: "dark" // dark | light | auto (light from sunrise to sunset)
                property string gaps: "compact" // round windows: none | compact (3 between, 4 at the edges) | comfortable (5, 10)
                property bool clock24: false // 24-hour time everywhere (TimeFormat)
                // (the Rust shell's: declared so the fallback keeps them)
                property string clockHours: "auto" // auto (the system's language) | 12 | 24
                property string weekStart: "auto" // auto (the system's language) | monday | sunday | saturday
                // The look: glass (this shell) | material (experimental: Material 3
                // Expressive, the material/ folder; switching restarts the shell,
                // assets/scripts/switch-look.sh)
                property string look: "glass"
                // Material's palette: from the wallpaper ("wallpaper", Material You)
                // or a #rrggbb seed, in a style: tonalSpot | vibrant | expressive |
                // neutral | content | fidelity | monochrome
                property string materialSeed: "wallpaper"
                property string materialStyle: "tonalSpot"
                // In the Material look: its own sound set, and the Bibata pointer
                property bool materialSounds: true
                property bool materialCursor: false // (the Rust shell's default: Bibata comes from appearance.cursor)
                property bool materialBlur: true // (before 3 Nov: the on/off blur; materialTransparency replaced it)
                // Material: how see-through panels, menus, tiles and tonal buttons
                // are, 0 (solid) .. 1, over the blurred desktop; text and accent
                // fills stay solid
                property real materialTransparency: 0
                property string accent: "blue" // see Theme.accents, or "wallpaper"
                // (frosted by default: light on the GPU; liquid, the full glass that
                // bends what's behind, needs the tessera-glass plugin, else it's frosted)
                property string glass: "frosted" // frosted | liquid | solid | custom
                property string menuIcon: "tessera" // leftmost menu: tessera (the badge) | distro | linux | command | terminal | cpu | atom | planet | rocket | star | lightning | flame | leaf | snowflake | moon | cat | ghost | alien (no company marks)
                property string iconTheme: "" // app icon theme; empty = automatic (KDE / GNOME setting, else Papirus, Breeze, Adwaita)
                property string keySymbols: "auto" // auto (follows menuIcon) | mac | windows | linux
                // Custom material (Settings → Appearance → Advanced), each 0..1
                property real glassLens: 1 // how much it bends what's behind
                property real glassFrost: 0.75 // how much it blurs
                property real glassSolid: 0 // how opaque it is
                property real glassTint: 0.75 // how much it darkens what's behind (milky in light mode)
                // Optics, on top of whichever material (Settings → Appearance → Glass → Advanced)
                property real glassIor: 1.5 // index of refraction, 1 (no bending) .. 2; glass is about 1.5
                property real glassRefraction: 1 // how far in from the edge the bending reaches (0.4 .. 2)
                property real glassDispersion: 0.35 // colour fringes at the rim (0 none .. 1)
                property real glassWindowFrost: 0.75 // extra frost where glass covers a window (0 off .. 1), drawn by the plugin
                property real glassBlur: 6 // frost: how much the glass blurs what's behind, px (4 .. 12); the plugin blurs, then bends
                property string glassDepth: "auto" // thin | depth | auto (thick lens on small controls)
                property bool wallpaperTint: true
                property bool screenCorners: true
                property string decorations: "none" // none | controls | titlebars
                property string windowTabs: "hyprland" // tab bar of grouped windows: hyprland (restyled) | finder (drawn by Tessera)
                property string iconStyle: "look" // look (each look's own: Clear with Glass, Themed with Material) | default | dark | clear | tinted | themed (Material: in Material You colours) | auto (dark in dark mode)
                property string iconShape: "squircle" // squircle (every icon on the same tile) | original
                property real iconContrast: 0.6 // clear and tinted icons: how far the logo stands apart from its tile (0 .. 1)
                property string iconTile: "auto" // tile behind transparent logos: auto (from the logo) | neutral | accent
                property int screenCornerRadius: 12
                property int windowRadius: 20 // app window corners (continuous curve)
                property string cursor: "bibata" // pointer: bibata (both looks) | macos (from before, while installed)
                property int cursorSize: 24 // the pointer's size (24 .. 96); hypr/tessera/cursor.lua reads it at login
                property string windowOpacity: "subtle" // app windows see-through: off | subtle | more | custom (fullscreen, video and games stay opaque)
                property real windowOpacityActive: 0.97 // custom: the focused window
                property real windowOpacityInactive: 0.93 // custom: the other windows
                property string motion: "subtle" // subtle (macOS) | snappy (quick springs that settle at once, little pull) | expressive (iOS 26: more pull and bounce)
                property bool reduceMotion: false // fades instead of travel (display connect effect and window moves, Today screen)
                // Accessibility (like macOS): solid surfaces instead of glass;
                // stronger text, separators and outlines
                property bool reduceTransparency: false
                property bool increaseContrast: false // the old switch: on counts as "higher" (see contrast)
                property string contrast: "standard" // text contrast: standard | higher | maximum
                // Match apps: GTK, Qt, terminal and browser colours follow the
                // accent or the wallpaper (needs matugen): off | accent | wallpaper
                property string appTheme: "off"
                property list<string> appThemeTargets: ["gtk", "qt", "terminals", "browsers"]
            }

            property JsonObject lock: JsonObject {
                property string layout: "ios" // ios (clock, widgets, notifications, Now Playing) | macos (clock; avatar and field)
                property list<string> widgets: ["battery", "weather", "event", "todos"] // Widgets layout: which small widgets, in order (Rust shell)
                property string material: "system" // cards and field: glass | frost | solid | system (follows Appearance)
                property string text: "auto" // light | dark | auto (from the wallpaper)
                property bool previews: false // notification text on the lock screen (else app names only)
                property bool fingerprint: true // a finger unlocks it too, once one is added (Fingerprint)
                property bool face: true // your face unlocks it too, once one is added (Face: Howdy, IR camera)
                property int faceCount: 0 // faces added from Settings (Howdy's own list is root's)
                property string faceDevice: "" // the camera Settings set Howdy up with (its config is root's too)
                property string faceKind: "ir" // that camera's kind: ir | rgb (a regular camera: the Rust lock asks for a blink too; this one doesn't use it)
                property string faceCamera: "" // the camera picked in Settings when there are both kinds ("" = infrared first)
                property bool faceAdmin: false // also approve administrator prompts with your face (regular camera: opt-in)
                property bool standby: true // StandBy: charging and idle shows a full-screen clock
                property bool standbyShift: true // StandBy moves a little every minute and rests dark for a minute every 15 (burn-in)
                property list<string> standbyScreens: [] // screens that show StandBy (others go dark); empty = every screen
                property bool standbyWakeOnMouse: true // moving the mouse leaves StandBy (keys always do)
                property bool standbySameClock: true // every screen shows the clock in the same place
                property string unlockTransition: "zoom" // lock → desktop: zoom (iOS parallax) | fade | none
                property string lockTransition: "zoom" // the lock screen's entrance: zoom (settles into place) | fade | none
                property string standbyTransition: "morph" // lock → StandBy: morph (the clock moves and thins) | fade | none
                property real standbyClockOpacity: 0.7 // StandBy clock brightness (0.2 .. 1)
                property string standbyClockWeight: "thin" // thin | regular | bold
                // The Material look's lock clock (Android 17's clock styles):
                // dynamic (the hours tall, the minutes smaller beside them,
                // AM/PM under the minutes) | stacked | wide | overlap | analog | weather
                property string clockFace: "dynamic"
                // large | small (the top corner); it doesn't move by itself
                // ("dynamic" before 3 Nov counts as large)
                property string clockSize: "large"
                // Notifications and Now Playing: shelf (the apps' icons and
                // the newest card under the clock, the player over the account
                // pill) | column (beside the clock, like a tablet) | icons
                // (only the apps' icons)
                property string notifications: "shelf"
                property int clockWeight: 640 // Google Sans Flex wght, 100 .. 1000
                property int clockWidth: 112 // wdth, 25 .. 151
                property bool clockRound: true // rounded digits (else sharp)
                // The Tessera login screen (greetd, ./install.sh --greeter): look
                // (Glass or Material, the look you last used) | text (ly's) |
                // plain (black, your picture and the field)
                property string loginStyle: "look"
                // A short intro as the desktop first appears after logging in
                // (LoginIntro; never on a shell reload, never with Reduce motion)
                property bool loginIntro: false
            }

            property JsonObject notificationCenter: JsonObject {
                // The panel behind notifications and widgets; without it (the
                // default) each is its own glass card, like Control Center's chips
                property bool background: false
            }

            // (Rust shell) Banners, beyond Focus (core notify/manners.rs; 24 Dec)
            property JsonObject notifications: JsonObject {
                property int bannerSeconds: 5 // 0 = until dismissed
                property list<string> off: [] // apps turned off: their names and desktop entries
                property list<string> quietWhile: [] // sharing | mirroring | recording | game | fullscreen: no banners then
                property list<string> quietOffered: [] // those a banner has asked about already (once each)
                property bool hideShared: true // only the app's name while the whole screen is shared or mirrored
            }

            // (Rust shell) Clipboard history (host-desktop screen/clipboard.rs)
            property JsonObject clipboard: JsonObject {
                property int keepHours: 0 // what was copied longer ago than this leaves the history (pinned items stay); 0 = kept
            }

            // (Rust shell) Notification digest: quiet messages and mail summed up
            // by AI in the island and Notification Center (host-desktop today/digest.rs)
            property JsonObject digest: JsonObject {
                property bool enabled: true
                property string schedule: "every" // off (Summarise only) | every | times | both
                property real everyHours: 2 // every N hours while minUnread or more are unread
                property int minUnread: 4
                property list<string> times: [] // "HH:MM" when it sums up by itself
                property list<string> apps: [] // apps included besides messaging and mail apps (lower case)
                property list<string> excluded: [] // messaging and mail apps taken out (lower case)
                property bool dontAsk: false // send to a cloud model without asking each time
                property string localModel: "" // the Ollama model; "" = ai.localModel, else the first it has
            }

            property JsonObject sharing: JsonObject {
                // Nearby devices can send you files (LocalSend), like AirDrop:
                // off | 10min (everyone, for 10 minutes) | everyone
                property string receiving: "off"
                property string name: "" // how you appear to others; empty = "<user>'s computer"
                // Android Quick Share (QuickShare.qml): visible to phones nearby,
                // off | 10min | everyone, as on Android; files go to quickShareFolder
                property string quickShare: "off"
                property string quickShareFolder: "" // empty = ~/Downloads (the Rust shell: ~/Downloads/Quick Share)
                // A photo from a phone opens by itself in (the Rust shell only):
                // none | editor | quicklook | livetext
                property string quickSharePhotos: "none"
                // With no shared network, this computer's Wi-Fi pauses for a fast
                // link (a hotspot of its own, or the phone's group); off: Bluetooth
                property bool quickShareHotspot: true
            }

            // Settings -> Sound
            property JsonObject audio: JsonObject {
                property bool airplay: false // AirPlay speakers as outputs (services/AirPlay)
            }
            property JsonObject sounds: JsonObject {
                property bool enabled: true
                property bool startup: true // when you log in (not on shell reloads)
                property bool screenshot: true
                property bool trash: true // emptying the Trash
                property bool charging: true // plugging in the charger
                property bool displays: true // connecting or removing a display
                property bool lock: true // locking and unlocking
                property bool notifications: true // banners (not in a Focus mode, not low urgency, not when the app asks for silence)
                property bool battery: true // low battery (20%, 10%, 5%)
                property bool volumeKeys: true // the volume keys
                property bool usb: true // USB devices plugged in or removed
                property bool received: true // files arriving over LocalSend
                property bool recording: true // screen recording starts and stops
                property bool today: true // the morning screen (Today) opens
                property bool error: true // a wrong password
                property string startupFile: "" // your own sound per event; empty = Tessera's
                property string chargingFile: ""
                property string displaysFile: ""
                property string pack: "marimba" // style of Tessera's sounds: marimba | soft | keys | taps | minimal | glass (assets/sounds/<pack>)
                property real volume: 0.7
                // The log-in sound's own volume: it plays at this even with sound
                // effects off (only `startup` stops it)
                property real startupVolume: 0.7
                property string startupSound: "" // one of StartupSounds.js; "" = Tessera's own chime
            }

            // Screen recording (services/Recorder.qml): gpu-screen-recorder,
            // or wf-recorder when it isn't installed. The toolbar remembers
            // the last choices here.
            property JsonObject recorder: JsonObject {
                property string area: "screen" // screen | window | region
                property string mic: "" // "" off | default | a source's name
                property bool systemAudio: true
                property bool cursor: true
                property int countdown: 0 // seconds: 0 | 3 | 5
                property int fps: 60 // 30 | 60
                property string codec: "h264" // h264 | hevc | av1
                property string quality: "high" // medium | high | very_high | ultra
                property string folder: "" // "" = ~/Videos/Screen Recordings
            }
            property JsonObject screenshot: JsonObject {
                property string editor: "tessera" // tessera (floating thumbnail, click to mark up) | swappy
                property bool thumbnail: true // Tessera editor: floating thumbnail after a screenshot; off = a notification with Edit
                property bool markup: false // Swappy only: area screenshots open in Swappy to crop, draw and annotate
                property bool textSearch: true // Search finds screenshots by their words (read and kept on this computer; off deletes the index)
            }

            property JsonObject wallpaper: JsonObject {
                property string path: "" // empty = bundled tahoe-dusk
                // Dynamic: off | time (cycles through a folder over the day) | appearance (light and dark pictures)
                property string dynamic: "off"
                property string dynamicFolder: "" // empty = bundled Tahoe dawn, day, dusk, night
                property string lightPath: "" // empty = bundled tahoe-day
                property string darkPath: "" // empty = bundled tahoe-dusk
                // Live wallpaper: a video file, muted and looping; pauses when windows cover the desktop
                property string live: ""
                property bool livePauseOnBattery: false
                property bool livePauseOnSaver: true // battery saver pauses it too (Rust shell)
                property int liveMaxFps: 30 // 15 | 30 | 60: the most frames a second it plays (Rust shell)
                property string directory: "" // empty = ~/Pictures/Wallpapers
                property list<string> displays: [] // (Rust shell) displays with a picture of their own: "desc:<monitor>" or the connector, a tab, the picture's path; the rest show the one above
            }

            property JsonObject menubar: JsonObject {
                property bool background: false
                property bool showSeconds: false
                property bool showDate: true
                property bool autoHide: false
                property string workspaces: "icons" // off | dots | icons
                property string spacesShown: "open" // the spaces on the bar, in Overview and All Windows: open (only those there are) | fixed (always workspaceCount)
                property int workspaceCount: 5 // always shown (fixed); more appear when used
                property string workspaceOverflow: "arrows" // more spaces than shown: arrows | dynamic (shrinking, fading dots at the ends)
                property bool otherSpaces: true // also list the spaces living on other displays (marked)
                property bool windowTitle: false
                property bool resources: false
                property bool weather: true
                property bool search: true // Spotlight button (Super+Space works anyway)
                property bool ai: true // sidebar button (Super+A)
                property bool controlCenter: true // Control Center button (Super+C)
                property bool clock: true // clock / Notification Center (Super+N)
                property bool appMenu: true // the active app's name and menu, left
                property bool windowMenu: true // the Window menu, left
                property bool battery: true
                property string batteryPercent: "off" // off | inside (cut into the battery) | outside (beside it); "true"/"false" from before mean outside/off
                property bool wifi: true
                property bool bluetooth: false
                property bool sound: false // volume lives in Control Center
                property bool keyboardLayout: true // shown only with 2+ layouts
                property bool collapseTray: true // apps' icons hidden behind an arrow until clicked
                property string notificationIndicator: "bellDot" // bellDot | dot | count | bellCount | off
                property bool scrollGestures: true // left half: brightness, right half: volume
                // Extra buttons: screenshot | colorPicker | mic | keyboard | darkMode | powerProfile | record
                property list<string> utilButtons: ["screenshot"]
                property list<string> screens: [] // empty = every screen
            }

            property JsonObject controlCenter: JsonObject {
                // Module layout, "id:WxH" in order (see ModuleDefs); empty = the Tahoe default
                property list<string> layout: []
                // A glass panel behind the controls; off = each control is its own glass chip (Tahoe)
                property bool background: false
                // The Sound menu (Control Center and the menu bar) also shows the
                // microphone, its level and the inputs, under the outputs
                property bool micInSound: true
                // Extra toggles row; ones whose tools aren't installed are hidden
                property list<string> toggles: ["mic", "lowPower", "stageManager", "screenshot", "colorPicker", "gameMode", "antiFlashbang", "keyboard", "musicRecognition", "record", "easyEffects", "warp"]
            }

            property JsonObject ai: JsonObject {
                property string model: "" // key of the selected user-defined model
                property list<string> models: [] // JSON model records; credentials stay in AiKeys
                property bool modelsMigrated: false
                property string effort: "medium" // low | medium | high | xhigh | max (Claude)
                property bool showThinking: true
                property string ollamaUrl: "http://localhost:11434"
                // How the assistant answers (Tessera's own prompt is fixed:
                // services/AiPrompt.js): a style and the person's short note
                property string style: "balanced" // balanced | concise | friendly | professional | playful
                property string customInstructions: ""
                property string systemPrompt: "" // (legacy: a whole prompt; moved into customInstructions once)
                // Chat history (the sidebar's past chats): kept unless switched
                // off; older ones deleted after this many days (0: never; pinned kept)
                property bool keepHistory: true
                property int historyDays: 0
                // (Rust shell) apps whose text never goes to a cloud model or the web (window classes, any case; text actions, Live Translate, the digest, the assistant); password managers always count
                property list<string> privateApps: []
                // (Rust shell) the default model on this computer (Ollama) for every AI feature without its own; "" picks what suits each (Settings → AI & Sidebar → Models)
                property string localModel: ""
                // (Rust shell) the Ollama model the assistant looks at the screen with ("What's on my screen?"); "" = the chat model if it can see, else gemma4:e4b-it-qat, else any vision model pulled
                property string visionModel: ""
                // (Rust shell, 28 Nov: one model system) `model` above may also be
                // "local:<Ollama name>" (a model on this computer; "" automatic, local
                // first); the cloud model chosen last, the one asked about when
                // nothing runs here; and an optional order of model keys for the lists
                property string cloudModel: ""
                property list<string> modelOrder: []
                // Legacy user models, imported once into models above.
                property list<var> extraModels: []
            }

            property int defaultsVersion: 0 // one-time changes to saved settings (onLoaded)
            // Overlay (Super+G): the floating image, crosshair and FPS limit
            // widgets are only offered when this is on
            property JsonObject overlays: JsonObject {
                property bool gaming: false
            }
            property JsonObject sidebar: JsonObject {
                property bool booru: false
                property string booruProvider: "yandere" // yandere | konachan | danbooru
                property bool booruNsfw: false
                property string translateTarget: "en"
            }

            property JsonObject desktop: JsonObject {
                property bool clock: true
                property bool weather: true
                // Plain ints: Quickshell 0.2's JsonAdapter can crash on var properties
                property int clockX: 48
                property int clockY: 64
                property int weatherX: 48
                property int weatherY: 260
                // Widgets on the desktop grid: "kind:size:col:row", size s | m | l
                property list<string> widgets: ["clock:m:0:0", "weather:m:0:1", "calendar:s:0:2", "batteries:s:1:2"]
                property string photosFolder: "" // empty = ~/Pictures
                property string fileManager: "" // opens folders and the Trash: nautilus | dolphin | thunar | ...; empty = automatic
                property list<string> worldClocks: ["Cupertino|America/Los_Angeles", "London|Europe/London", "Tokyo|Asia/Tokyo", "Sydney|Australia/Sydney"]
                property bool icons: true // files and folders in ~/Desktop on the desktop
                property bool useStacks: false // grouped by kind into stacks
                property string screen: "primary" // the display with the widgets and files (Rust shell): primary (the one at the layout's 0,0) | a connector name, e.g. DP-1 (unplugged: primary)
                property list<string> iconPositions: [] // "path\tcol\trow" in icon spots (half a widget cell)
                property bool smartRotate: true // Smart Stacks bring forward what matters now
                property list<string> stocks: ["AAPL", "MSFT", "^GSPC", "BTC-USD", "NVDA", "GOOGL"] // Yahoo Finance symbols for the Stocks widget
                property list<string> webClips: [] // (Rust shell) Web clip widgets: one JSON object a clip, {id, url, region, crop, selector, every}
            }

            // The welcome screen (modules/welcome: the look, light or dark, a
            // wallpaper): shown until it's finished or put off; Settings →
            // About shows it again
            property JsonObject welcome: JsonObject {
                property bool done: false
                property int step: -1 // (Rust shell) the card's step to come back at after a look switch picked in it (-1 none)
                property string intro: "" // (Rust shell) the welcome's intro, J or K, picked once at random and kept ("" not yet)
                property string seenRelease: "" // (Rust shell) the release whose welcome was seen ("2026.12"): an older one shows What's new once at the next login
                property int releaseTries: 0 // (Rust shell) times What's new opened without finishing (at 2 it's marked seen)
            }
            // (Rust shell) The first-time tour (host/shell/src/tour.rs): the
            // island guides it on the real desktop. state: off | running |
            // paused (offered again at the next login, at `step`)
            property JsonObject tour: JsonObject {
                property string state: "off"
                property int step: 1 // the task it's on: 1 an app from Search, 2 windows and spaces, 3 control center and notifications, 4 circle to search, 5 the sidebar (0, the look, is the card's)
                property bool done: false // finished once: never offered again (Settings → About can start it)
            }
            // Today (services/Today.qml): the morning screen on the first
            // unlock of the day (after 4 AM), and its desktop widget
            property JsonObject today: JsonObject {
                property string mode: "ask" // ask (every morning; Pin for today keeps it as a widget) | widget (the widget only, every day) | both | off
                property string entrance: "bloom" // bloom | shrink | drop
                property string name: "" // what the greeting calls you (Settings → About); empty = your account's name
            }
            // (Rust shell) Settings → Screen time: a private record of your own app use,
            // kept only on this computer (~/.local/share/tessera/screentime)
            property JsonObject screentime: JsonObject {
                property bool enabled: false // off: nothing is recorded
                property bool introSeen: false // what it keeps was explained (the first time it's turned on)
                property int keepDays: 30 // 7 | 30 | 90
                property list<string> limits: [] // daily limits, "appId=minutes"
                property bool bedtime: false // a gentle reminder in the island once a night
                property string bedtimeFrom: "22:30"
                property string bedtimeTo: "07:00"
                property bool bedtimeFocus: false // as bedtime starts, turn on the Sleep focus mode until it ends
                property bool bedtimeNightLight: false // as bedtime starts, turn on Night Light
            }
            // (Rust shell) Night Light's schedule (Settings → Displays); whether
            // it's on right now is the shell's (Control Center), kept within a boot
            property JsonObject nightLight: JsonObject {
                property string schedule: "off" // off | sunset (sunset to sunrise, the weather's times) | custom (from/to)
                property string from: "21:00"
                property string to: "07:00"
                property int temp: 4500 // K, 2500-6000
            }
            property JsonObject weather: JsonObject {
                property bool enabled: true // (Rust shell) off: wttr.in is never asked and no weather shows
                property string location: "" // empty = detect from IP
                property string units: "metric" // metric | imperial
            }

            property JsonObject island: JsonObject {
                property bool enabled: true // workspace dots become a dynamic island
                property bool hud: true // volume and brightness show in the island instead of a separate HUD
                // Events that pop it open: music | charging | battery | timers | recording | focus | bluetooth
                // | resources | usb | displays | audio | notifications (cards instead of banners)
                property list<string> events: ["music", "charging", "battery", "timers", "recording", "focus", "bluetooth", "resources", "usb", "displays", "audio"]
                property list<string> known: [] // kinds the user has switched in Settings (newer kinds default to on)
                // Live activities when collapsed: replace (the spaces) | split (around them) | beside (after them)
                property string activityLayout: "replace"
                // Several live at once, open island: one (focused, scroll to switch) | all (stacked)
                property string activityMode: "one"
                // What apps, builds and commands say is going on (tessera-ui ipc call activity, tessera-run; Rust shell only)
                property bool activities: true
                property bool pinned: false // stays open even with nothing happening
                property int hotTemp: 90 // °C: at or above this (twice in a row) the temperature alert fires and the island turns red
                property bool hotThrottle: true // while hot, use the Low Power profile (the previous one comes back after)
                // What a collapsed live activity shows, "kind.piece" (Settings → Menu bar)
                property list<string> livePieces: ["music.art", "music.title", "music.scroll", "music.bars", "music.prev", "music.play", "music.next", "timer.icon", "timer.label", "timer.time", "timer.play", "timer.skip", "stopwatch.icon", "stopwatch.time", "stopwatch.play", "stopwatch.reset", "recording.icon", "recording.time", "recording.stop"]
                // Open island music player: overlay (controls over the album art) | side (art beside the controls)
                property string playerLayout: "overlay"
                property string playerArt: "island" // controls over the art: island (the art is the island, fading like its black) | faded (fades out at its edges)
                // Over a fullscreen app (a video, a game): show (alerts drawn over it, then gone) | important (only calls,
                // low battery, running hot, timers and alarms; the rest goes quietly to Notification Center) | compact (a small pill; click for the alert)
                property string fullscreen: "show"
            }

            property JsonObject windowRules: JsonObject {
                // Per-app window rules (Settings → Window Rules), one JSON string per app:
                // {"class","name","float","workspace" (0 = any),"opaque","start" ("" | "maximize" | "fullscreen"),"pin","width","height" (0 = none)}
                // Written to window-rules.lua for Hyprland. Plain strings: JsonAdapter 0.2 is unreliable with var.
                property list<string> rules: []
                property string defaultLayout: "tiled" // new windows open: tiled | floating (a rule can make an app the opposite; dialogs always float)
            }

            property JsonObject defaultApps: JsonObject {
                // A command per role for keybinds and the shell (Settings → Desktop); empty = automatic
                // (the first installed: kitty, Nautilus, your system browser, VS Code…; see open-app.sh)
                property string terminal: ""
                property string browser: ""
                property string code: ""
                property string text: ""
                property string office: ""
                property string mixer: ""
                property string tasks: ""
            }
            property JsonObject search: JsonObject {
                property string engine: "google" // (Rust shell) where every web search of Tessera's goes: google | duckduckgo | bing | brave | startpage
                property bool webResults: true // (Rust shell) Search shows the engine's results page under yours, a moment after you stop typing
                property bool pins: true // (Rust shell) your pinned apps and saved spaces in Search before you type, and in the Overview
                property var pinned: null // (Rust shell) the apps pinned there (desktop ids); null: the Dock's
                property bool extensions: true // (Rust shell) Search runs your programs in ~/.config/tessera/spotlight.d (docs/search-extensions.md); none there: nothing runs
                property bool index: true // (Rust shell) Search finds words inside your files and screenshots, from an index kept on this computer alone; off deletes it
                property list<string> indexFolders: ["xdg:documents", "xdg:downloads", "xdg:desktop", "xdg:screenshots"] // the folders it looks in: these names (right in every language) or whole paths
            }
            // (Rust shell) Text actions on a selection (Super+Alt+G)
            property JsonObject textActions: JsonObject {
                property string translateTo: "" // a language code ("de"); empty = the system's language
                property bool dontAskCloud: false // send to a cloud model without asking each time
                property string localModel: "" // the Ollama model text actions use; "" = ai.localModel
            }
            property JsonObject apps: JsonObject {
                property string webLinks: "tessera" // (Rust shell) links from Tessera open in: tessera (its quick-look browser, tessera-web; your browser when it isn't installed) | browser
            }
            property JsonObject notes: JsonObject {
                property string folder: "" // Markdown notes (Spotlight "note …", quick note); empty = ~/Documents/Notes
            }
            property JsonObject emoji: JsonObject {
                property string style: "android" // emoji drawn by the shell: android (Noto) | apple | windows (Fluent)
                property string klipyKey: "" // your KLIPY app key for the picker's GIF tab (partner.klipy.com/api-keys); KLIPY_API_KEY in the environment wins. The Rust shell moves it into the keyring
                property int klipyKeySaved: 0 // (Rust shell) counts up each time a KLIPY key is saved in the keyring; never the key
                property string gifFilter: "medium" // GIF safety filter: off | low | medium | high
            }
            property JsonObject resources: JsonObject {
                property string graphStyle: "area" // CPU, memory, network… graphs: area (a line with a soft fill) | bars | line
            }
            property JsonObject network: JsonObject {
                property string speedTest: "cloudflare" // speed test server: cloudflare (speed.cloudflare.com, needs only curl) | ookla (speedtest.net; needs speedtest or speedtest-cli)
                property bool ooklaAccepted: false // (Rust shell) you accepted Ookla's licence and privacy notice in Settings → Network
                property bool portalAuto: true // (Rust shell) Wi-Fi sign-in pages (captive portals) open by themselves in Tessera's quick-look browser
            }
            property JsonObject power: JsonObject {
                // Battery & Power (Settings; services/Power.qml)
                property string mode: "balanced" // your energy mode: power-saver | balanced | performance
                property bool batterySaver: true // at batterySaverLevel on battery, once per discharge: offer Low Power in the island
                property bool batterySaverAuto: false // turn it on straight away instead (the island offers Undo)
                property int batterySaverLevel: 20
                property bool gamePerformance: true // Game Mode asks for Performance
                property bool critical: true // warn at 10% and 5%, sleep at 3% (battery-guard, even if the shell isn't running)
                // Idle, in seconds (0 = never), on the charger and on battery. Like a Mac:
                // dim, then the screen goes off and locks, then sleep (never on the charger)
                property int idleDimAc: 300
                property int idleLockAc: 600
                property int idleOffAc: 600
                property int idleSleepAc: 0
                property int idleDimBattery: 120
                property int idleLockBattery: 300
                property int idleOffBattery: 300
                property int idleSleepBattery: 900
                // Closing the lid: sleep | lock | nothing
                property string lidAc: "sleep"
                property string lidBattery: "sleep"
                property string lidExternal: "nothing" // on the charger with another display connected
                property string lidCaffeine: "lock" // with Caffeine on, instead of sleeping: lock | nothing | sleep
                property int passwordAfterSleep: 0 // seconds asleep before the password is needed again: 0 | 60 | 300
                property bool appEnergy: true // keep an hour of which apps used the CPU (a look every 5 min)
                // (the Rust shell's only, kept here so this fallback writing the
                // file doesn't drop them: Battery saver, tessera-ui power.rs;
                // audit #61)
                property string saver: "auto" // off | auto (at saverLevel) | battery (always on battery)
                property int saverLevel: 20
                property bool saverProfile: false // battery saver asks for Low Power too
            }
            property JsonObject cooling: JsonObject {
                // Cool-down (Settings → Appearance): less work while hot, on battery or switched on
                property bool whenHot: true // when the CPU is hot (Menu Bar → island → temperature threshold)
                property bool onBattery: false // also on battery (off: the cheaper look only when it's needed)
                property string glass: "frosted" // glass during cool-down: keep | frosted | solid
                property bool lightBlur: true // fewer, smaller Hyprland blur passes
                property bool shortAnimations: true
                property bool pauseLiveWallpaper: true
                property bool refreshDrop: false // also drop the laptop panel to its lowest refresh rate (48 Hz on most); the switch blanks the screen for a moment
                property string hotAction: "auto" // when the CPU gets hot: auto (cool down by itself) | ask (an island alert asks first)
            }
            property JsonObject performance: JsonObject {
                // Spotlight, Control Center and Notification Center stay loaded
                // after their first open: they open faster and take less CPU,
                // for some memory (common/PanelLoader.qml)
                property bool keepPanelsLoaded: false
                // (the Rust shell's only, kept here so this fallback writing the
                // file doesn't drop it: Graphics processor, low | auto | a GPU
                // family; tessera-ui core/src/gpu.rs, "low" when unset)
                property string gpu: "low"
            }
            // (the Rust shell's only, kept for the same reason: Circle to
            // Search's edge light, tessera-ui edgefx.rs; audit #61)
            property JsonObject circle: JsonObject {
                property string glow: "" // "": dots (the default), siri, gemini, ripple…
                property bool webSearch: true // the "Search the web" chip (sends the circled picture to Google Lens)
                property bool lensAccepted: false // you said yes, once, to the circled picture going to Google
            }
            // (the Rust shell's only, kept for the same reason: the assistant
            // in the island, tessera-ui host/desktop assistant/)
            property JsonObject assistant: JsonObject {
                property string model: "" // an Ollama model ("": the small default once downloaded, else any)
                property int maxSteps: 5 // tool calls one request may make, 1 to 10
                property bool useTools: true // (Rust shell) off: it only chats (no tools, no fast path: not even "open …")
                property string light: "full" // its light while it listens and thinks: full (round the screen) | island
                property string show: "" // (retired 28 Nov: the assistant always opens in the centre; kept so an old config reads)
                property bool cloudNoAsk: false // no local model: send to the AI sidebar's model without asking each time
            }
            // (the Rust shell's only, kept for the same reason: Read aloud,
            // speech on this computer, tessera-ui host/desktop tts.rs)
            property JsonObject tts: JsonObject {
                property string engine: "kokoro" // kokoro (the most natural) | piper (the fastest) | kitten (small)
                property string voice: "af_heart" // the engine's voice (tessera-ui core services/tts.rs); another engine's: its first
                property real speed: 1.0 // 0.7 to 1.5
                property bool speakAnswers: true // the assistant's answer to a question asked by voice is read aloud (typed: never)
                property bool conversation: false // after a spoken answer, voice commands listen a moment for a follow-up
                property bool thinkingTone: true // a quiet tone loops while a voice question's answer is worked out (no spoken filler)
            }
            property JsonObject keyboard: JsonObject {
                property string superTap: "overview" // tapping Super alone: overview | spotlight | none
                // the main key and Alt and Super swapped (Rust shell and
                // hypr/tessera/main-key.lua): super | alt | caps
                property string mainKey: "super"
                property bool swapAltSuper: false
                // the on-screen keyboard's button beside password fields (lock,
                // login, the admin password dialog; Rust shell): always | touch | off
                property string oskButton: "touch"
            }
            // Dictation (services/Dictation): speech to text with whisper.cpp, on
            // this computer. Super+H: tap to start and stop, or hold while speaking
            // The drop shelf (services/Shelf): what opens it besides its
            // shortcut (Super+Alt+D)
            property JsonObject shelf: JsonObject {
                property bool shake: true // shaking the pointer while dragging
                property bool edge: true // holding a drag at a screen's left or right edge
                property bool menubar: true // an icon in the menu bar while it holds something
            }
            property JsonObject dictation: JsonObject {
                property string model: "tinyasr" // tinyasr | tiny | base | small | medium | large-v3-turbo (assets/scripts/dictate.py)
                property string language: "" // a code ("en"), "auto", or "" for the system's language
                property bool sounds: true // a tick as it starts and stops listening
            }
            property JsonObject voice: JsonObject {
                // Voice commands (the Rust shell only: host/desktop voice.rs; Super+J)
                property string talkMode: "tap" // tap (Super+J or the mic: it stops when you do; held: push-to-talk) | hold (only while held) | wake ("Hey Tessera", on this computer)
                property bool chimes: true // a soft chime as the mic goes live and as it stops (not with sounds off or a Focus on)
                property string recognizer: "parakeet" // the speech recognizer (stt.py): parakeet | moonshine; none downloaded: Dictation's whisper.cpp
                property bool ai: true // what the built-in commands don't know goes to the assistant (local first)
                property string model: "" // the Ollama model voice requests use; "" = the assistant's
                property bool cloudNoAsk: false // no local model: send a voice request to the AI sidebar's model without asking each time
            }
            property JsonObject captions: JsonObject {
                // Live captions (Settings → Accessibility, services/Captions):
                // subtitles for the sound this computer plays
                property bool enabled: false
                property string placement: "bar" // bar (floating, movable) | video (over the playing window) | island | strip (across the bottom)
                property string language: "auto" // "auto", or a code ("en")
                property real barX: -1 // the floating bar's place on its display (-1: centred above the Dock)
                property real barY: -1
                property bool translate: false // (Rust shell) translate each line into translate.target as it comes (Live Translate)
            }
            property JsonObject translate: JsonObject {
                // (Rust shell) Live Translate: Circle to Search's Translate and
                // Translate captions. A model on this computer first (Ollama),
                // else the AI model or translate-shell after asking
                property string target: "" // a language code ("fr"), or "" for the system's language
                property bool noAskCircle: false // Circle to Search sends to a cloud model without asking
                property bool noAskCaptions: false // Live captions send to a cloud model without asking
                property string localModel: "" // the Ollama model Live Translate uses; "" = ai.localModel
            }
            property JsonObject findPointer: JsonObject {
                // Shake the mouse: the pointer grows for a moment, with a ring
                // around it (hypr/tessera/findpointer.lua, services/FindPointer)
                property bool enabled: true
                property string style: "ring" // ring (around it) | grow (a bigger pointer) | both (from before) | off
            }
            property JsonObject workspaces: JsonObject {
                // Moving to another display (keyboard or pointer)
                // How the display you moved to shows it: glow (a soft accent glow at its edges) | dim (it dims briefly) | off.
                // Empty until set: then it comes from dimOthers, the older on/off setting (true: glow, false: off)
                property string switchCue: ""
                property bool dimOthers: true // (older setting, read once to set switchCue)
                property bool warpPointer: true // move the pointer to that display
                // How spaces are numbered (tessera-ui, with menubar.spacesShown open):
                // perDisplay (each display its own 1..n) | sequential (1..n across all displays, left to right)
                property string numbering: "perDisplay"
                // Learned setups (tessera-ui, on this computer only: state folder learned-setups.json): an app
                // opens on the space and in the place you usually keep it, and the setups you use often are
                // offered in the Overview and Search. Off: nothing is learned, placed or offered
                property bool learnSetups: true
                // Apps never placed (desktop entry ids)
                property list<string> neverPlace: []
                property bool layoutSuggestions: true // (older setting, the island's suggestions; read once to set learnSetups)
                // Docking or undocking restores the layouts saved with exactly those displays
                // connected (tessera-ui; open windows only, no app is started)
                property bool autoRestoreLayouts: false
                // A display plugged back in gets back the spaces that joined another display's
                // list while it was away (tessera-ui); off: they stay there
                property bool spacesReturn: true
            }
            property JsonObject mouse: JsonObject {
                // Mice (Settings → Mouse); trackpads keep their own settings
                property string accelProfile: "adaptive" // adaptive (speeds up with faster moves) | flat (same distance at any speed)
                property real speed: 0 // -1 .. 1
                property bool naturalScroll: false
                property real scrollSpeed: 1 // 0.2 .. 3
                property bool leftHanded: false
                property bool middleEmulation: false // left + right together = middle click
                property bool middlePaste: false // middle click (a three-finger click) pastes the selected text, as on Linux; off as on macOS
                property string boundaryMode: "corners" // off | corners | resistance | capture
                property int cornerSize: 24 // logical pixels at each end of a monitor edge
                property string focus: "hover" // window focus: hover (follows the pointer; Hyprland's default) | click
            }
            property JsonObject tablet: JsonObject {
                // (Rust shell) drawing tablets without a screen, by name:
                // { display: all | focused | a display's description, area: 20 .. 100,
                //   keepProportions, leftHanded, relative }
                property var devices: null
            }
            property JsonObject trackpad: JsonObject {
                // Trackpads (Settings → Trackpad); gestures live in keybinds.json
                property real speed: 0 // -1 .. 1
                property bool tapToClick: true
                property bool tapAndDrag: true // tap, then drag with the finger still down
                property bool dragLock: false // a tap-drag keeps holding after you lift, until the next tap
                property bool naturalScroll: true
                property real scrollSpeed: 0.7 // 0.2 .. 3
                property bool disableWhileTyping: false
                property string rightClick: "twoFingers" // twoFingers (click with two fingers) | corner (click the bottom-right corner)
                property bool middleClick: false // three-finger click / both bottom corners = middle click
            }
            property JsonObject displays: JsonObject {
                // Settings → Displays: "name\tmode\tx\ty\tscale\ttransform\tenabled\tmirror" per display, written to hypr/tessera monitors
                property list<string> monitors: []
                // When a display connects or leaves (services/DisplayFx.qml):
                // off | extend | liquid | warp, and the sound panned toward it
                property string connectAnimation: "extend"
                property bool directionalSound: true
                // (Rust Settings → Displays → Graphics; kept here so the fallback keeps it)
                property bool discreteGpu: false
                // The built-in screen turns with the computer (Rust only, 30 Dec;
                // with an accelerometer and iio-sensor-proxy): on, staying as it is
                // now, and turning on a 2-in-1 that isn't folded too
                property bool autoRotate: false
                property bool rotationLock: false
                property bool rotateUnfolded: false
            }
            property JsonObject switcher: JsonObject {
                property bool enabled: true // Alt+Tab window switcher with previews
            }
            property JsonObject privacy: JsonObject {
                // Where a screen share shows (Settings → Menu Bar): island (a live activity; no dot meanwhile) | dot (the purple privacy dot) | both. With the island off, the dot.
                property string screenShareIndicator: "island"
            }
            property JsonObject hotCorners: JsonObject {
                // none | overview | missionControl | desktop | notificationCenter | launchpad | lock | standby | quickNote
                property string topLeft: "overview"
                property string topRight: "none"
                property string bottomLeft: "none"
                property string bottomRight: "none"
                property int delay: 200 // ms the pointer rests in the corner before the action runs
            }

            property JsonObject overview: JsonObject {
                // Window previews (Overview, Mission Control, Stage Manager strip): snapshot (captured once each time it opens) | live (keep updating while open, up to 30 fps) | hybrid (live for the current space, snapshots for the rest)
                property string previews: "snapshot"
                // Mission Control: every space's windows, by app (else the current space's only; Rust shell)
                property bool allSpaces: true
                // grid (the spaces as large previews, search on top) | macos (a strip of spaces on top, only a search in the middle)
                property string style: "grid"
                property bool wallpapers: false // space thumbnails (Overview, Mission Control) show the wallpaper behind their windows
                // With several displays: rows (the screen it opens on shows every display's spaces, a row each) | each (it opens on every screen, each with its own spaces)
                property string displays: "rows"
            }

            // Settings → Login Items (assets/scripts/xdg-autostart.py reads it at login)
            property JsonObject loginItems: JsonObject {
                property bool startAtLogin: true // off: no XDG autostart app starts with the session
            }

            // Settings → Automations (the Rust shell's only; the rules are
            // automations.json beside this file: tessera_core::automations)
            property JsonObject automations: JsonObject {
                property bool enabled: true // the rules run when their triggers happen
                property bool allowCommands: false // advanced: a rule may run a shell command (each one allowed once)
            }

            property JsonObject stageManager: JsonObject {
                property bool enabled: false
                property bool strip: true // show waiting stages on the left
            }

            property JsonObject dock: JsonObject {
                property bool enabled: true // off: no dock (App Library stays on its shortcut)
                property list<string> pinned: ["org.kde.dolphin", "thunar", "firefox", "code", "foot", "org.gnome.Calculator", "org.xfce.mousepad"]
                property int iconSize: 48
                property real gap: 0.18 // space between icons, as a fraction of the icon size (0.05 .. 0.4)
                property bool appsButton: true // App Library button at the start
                property bool appNames: true // Material: names under the app drawer's icons (Android 17's option)
                property bool magnification: false
                property string autoHide: "off" // off | always | windows (hide when a window overlaps it)
                property bool recentApps: true // up to 3 recent apps after a divider
                property bool downloads: true
                property bool trash: true
                property real magnifiedScale: 1.45
            }

            // Settings → Software Update (tools/tessera-update.py, docs/releases.md)
            property JsonObject update: JsonObject {
                // stable (the branch main: changes when a version is promoted) | beta (the
                // branch beta: every change). Empty until chosen: the branch this copy
                // follows (main: Stable). Both ask before installing anything
                property string channel: ""
                property bool autoCheck: true // look for a new Tessera every few hours and say so (a notice with Update / Later); nothing installs on its own
                // (the Rust shell's only, kept here so this fallback doesn't drop them: Software Update → Options)
                property bool includeAur: false
                property bool removeDropped: true
            }

            // Tessera's interface in Rust (native/tessera-ui, docs/rust-ui-plan.md):
            // the surfaces it draws in place of this shell's, as they move over
            // (services/RustUi.qml). Empty: this shell draws everything
            property JsonObject rust: JsonObject {
                property list<string> surfaces: [] // previews: menubar (its status items open this shell's menus), dock (no Downloads stack or badges yet), emoji, clipboard, osd (no DDC monitors yet), background (the wallpaper; a live one shows its poster under the QML's video), wallpaper (the picker), today, desktop (the gallery and Widget Options stay QML; no large calendar or LockFx zoom yet), notifications (the server, banners and Notification Center; no calendar editor yet), spotlight (search; Material icons in the font's default fill), controlcenter (its state still from this shell: RustBridge.qml), sidebar, screentools (the region selector, toolbar, countdown, translation card, screenshot thumbnail and editor), quicklook (video and audio through ffmpeg/ffplay), lock (the session lock, Bedside Mode, the login intro; Glass cards are blurred wallpaper, not liquid glass), session (the power menu and About), polkit (the authentication agent), overlay, welcome, resources (the hover popover), cheatsheet, osk, hotcorners, tiling (the snap preview), decorations (window controls), share (the share sheet and the incoming and QR cards; the transfers stay this shell's), appstore, shelf (the card and the drop zone; the edge probes stay QML), network (the Wi-Fi menu and its speed test), captions, notes (the quick note), settings (a regular window; RustBridge.qml feeds it), overview, missioncontrol, switcher, stagemanager, launchpad, tabs (window pictures from Hyprland's toplevel export); build it with tools/build-native.sh --ui
                // How tessera-ui and tessera-events are installed (tools/native-install.py,
                // docs/releases.md): "auto" the signed ready-made build for this version
                // (built here when there's none), "build" built here, "buildTuned" built
                // here for this processor only
                property string uiSource: "auto"
                // Without this shell (Quickshell): tessera-ui is the whole shell and does what
                // the QML services did (native/tessera-ui/host). launch-shell.sh, keep-shell.sh
                // and shell-ipc.sh read it (on unless false: the default since 7 Nov 2026);
                // off, the QML shell. Takes effect at the next start
                property bool standalone: true
            }
        }
    }
}

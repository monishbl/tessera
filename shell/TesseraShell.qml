// The Tessera shell: everything a session runs. Both looks' roots start it
// (shell/shell.qml, Glass; material/shell.qml, Material), with the look's
// own files in place where it has them.
import QtQuick
import Quickshell
import Quickshell.Hyprland
import Quickshell.Io
import qs.common
import qs.modules.cheatsheet
import qs.modules.clipboard
import qs.modules.appstore
import qs.services
import qs.dev
import qs.modules.background
import qs.modules.controlcenter
import qs.modules.decorations
import qs.modules.desktop
import qs.modules.dock
import qs.modules.launchpad
import qs.modules.lock
import qs.modules.menubar
import qs.modules.missioncontrol
import qs.modules.notifications
import qs.modules.osd
import qs.modules.osk
import qs.modules.overview
import qs.modules.quicklook
import qs.modules.overlay
import qs.modules.polkit
import qs.modules.screentools
import qs.modules.screentools.editor
import qs.modules.session
import qs.modules.settings
import qs.modules.share
import qs.modules.captions
import qs.modules.shelf
import qs.modules.sidebar
import qs.modules.spotlight
import qs.modules.stagemanager
import qs.modules.tabs
import qs.modules.tiling
import qs.modules.today
import qs.modules.wallpaper
import qs.modules.switcher
import qs.modules.emoji
import qs.modules.notes
import qs.modules.hotcorners
import qs.modules.welcome
import qs.modules.fallback

ShellRoot {
    id: root
    // (keeps the view of Hyprland live: recovers from a dropped event socket)
    readonly property bool hyprlandLinked: HyprlandLink.linked

    // Don't restart the whole shell whenever a file in its folder changes
    // (a session running straight from the repo would reload on every edit);
    // reload by hand instead (tessera repair). TESSERA_LIVE_RELOAD=1 turns it on.
    settings.watchFiles: Quickshell.env("TESSERA_LIVE_RELOAD") === "1"

    // Escape hatch (Super+Escape): close every panel, overlay and selection,
    // in case something is stuck holding the keyboard or pointer
    function panicReset() {
        Panels.close();
        Panels.settingsOpen = false;
        ScreenTools.cancelSelect();
        ScreenTools.translation = null;
    }
    // Services that must run without a UI referencing them
    readonly property var services: [Events, Power, Weather, Decorations, KeyboardLayout, Tools, Tiling, StageManager, Focus, Calendar, Devices, Privacy, NetworkAlerts, Sounds, Transfers, Calls, Badges, ScreenTime, Todos, AppTheme, LocalSend, QuickShare, WindowRules, TesseraUpdate, Displays, Mouse, Spaces, Backends, Conflicts, AirPlay, Cast, CloudAccounts, CloudDrives, Phone, FastPair, Shelf, Dictation, Fingerprint, Face, Needs, BootSnapshots, FindPointer, Captions, LoginScreen, SharingPorts, LiveText]
    FontLoader { source: Qt.resolvedUrl("assets/fonts/Phosphor.ttf") }
    FontLoader { source: Qt.resolvedUrl("assets/fonts/Phosphor-Fill.ttf") }
    FontLoader { source: Qt.resolvedUrl("assets/fonts/Phosphor-Bold.ttf") }
    // The Material look's type and icons (its root has them)
    FontLoader { source: Theme.material ? Qt.resolvedUrl("assets/fonts/GoogleSansFlex.ttf") : "" }
    FontLoader { source: Theme.material ? Qt.resolvedUrl("assets/fonts/MaterialSymbolsRounded.ttf") : "" }

    // A surface's QML twin, made only while tessera-ui isn't to draw it
    // (RustUi.away): while it is, the twin's files aren't even compiled and
    // the services only it used never start; if tessera-ui ends or gives the
    // surface up, the twin loads again (the shell's own fallback)
    component Twin: LazyLoader {
        required property string surface
        required property string file
        active: !RustUi.away(surface)
        source: Qt.resolvedUrl(file)
    }

    Background {}
    FallbackNotice {} // (the Rust shell crashed: this is the fallback, and says so)
    ScreenCorners {}
    Twin { surface: "menubar"; file: "modules/menubar/MenuBar.qml" }
    RustBridge {} // (the menu bar drawn in Rust: what it shows from here)
    Twin { surface: "dock"; file: "modules/dock/Dock.qml" }
    StageStrip {}
    AppLibrary {}
    ControlCenter {}
    Twin { surface: "notifications"; file: "modules/notifications/NotificationCenter.qml" }
    NotificationPopups {}
    Twin { surface: "spotlight"; file: "modules/spotlight/Spotlight.qml" }
    Menus {}
    NowPlaying {}
    CaptionsWindow {}
    StatusMenus {}
    WindowControls {}
    SessionDialog {}
    AboutDialog {}
    Lock {}
    LoginIntro {}
    Osd {}
    DisplayOverlay {}
    DisplayConnect {}
    SpaceSwitch {}
    MissionControl {}
    Overview {}
    Switcher {}
    EmojiPicker {}
    QuickNote {}
    WidgetOptions {}
    HotCorners {}
    SnapPreview {}
    TabStrip {}
    RustWindows {} // (the window-management surfaces drawn in Rust: what they show from here)
    QuickLook {}
    ShareSheet {}
    IncomingCard {}
    LinkShareCard {}
    WidgetGallery {}
    Twin { surface: "sidebar"; file: "modules/sidebar/Sidebar.qml" }
    Polkit {}
    Twin { surface: "wallpaper"; file: "modules/wallpaper/WallpaperPicker.qml" }
    Settings {}
    AppStoreWindow {}
    Cheatsheet {}
    Twin { surface: "clipboard"; file: "modules/clipboard/ClipboardPanel.qml" }
    Overlay {}
    Keyboard {}
    RegionSelector {}
    ScreenToolbar {}
    RecordCountdown {}
    TodayScreen {}
    TranslationCard {}
    ShelfWindow {}
    ShelfProbes {}
    ShelfDropZone {}
    ScreenshotEditor {}
    Welcome {}

    // Compositor keybinds: bind = hl.dsp.global("tessera:<name>")
    component Shortcut: GlobalShortcut {
        required property string panel
        appid: "tessera"
        name: panel
        onPressed: Panels.toggle(panel, Quickshell.screens.find(s => s.name === Hyprland.focusedMonitor?.name))
    }
    Shortcut { panel: "spotlight"; description: "Open Search" }
    Shortcut { panel: "controlCenter"; description: "Open Quick Settings" }
    Shortcut { panel: "notificationCenter"; description: "Open Notification Center" }
    Shortcut { panel: "missionControl"; description: "Open All Windows" }
    Shortcut { panel: "sidebar"; description: "Open the AI / tools sidebar" }
    Shortcut { panel: "wallpaper"; description: "Choose a wallpaper" }
    Shortcut { panel: "session"; description: "Power options" }
    Shortcut { panel: "cheatsheet"; description: "Keyboard shortcuts" }
    Shortcut { panel: "overlay"; description: "Overlay widgets" }
    Shortcut { panel: "keyboard"; description: "On-screen keyboard" }
    Shortcut { panel: "clipboard"; description: "Clipboard history" }
    Shortcut { panel: "launchpad"; description: "App Drawer" }
    Shortcut { panel: "quickNote"; description: "Quick note" }
    GlobalShortcut {
        appid: "tessera"
        name: "appExpose"
        description: "App Windows: the focused app's windows"
        onPressed: {
            const t = Hyprland.activeToplevel;
            const cls = t?.lastIpcObject?.class ?? t?.wayland?.appId ?? "";
            Panels.appExpose(Apps.entryFor(cls)?.id ?? cls, Quickshell.screens.find(s => s.name === Hyprland.focusedMonitor?.name));
        }
    }
    GlobalShortcut { appid: "tessera"; name: "showDesktop"; description: "Show Desktop (again to bring the windows back)"; onPressed: Desktop.showDesktop() }
    GlobalShortcut { appid: "tessera"; name: "settings"; description: "Open Settings"; onPressed: Panels.settingsOpen ? Panels.settingsOpen = false : Panels.openSettings() }
    Shortcut { panel: "screenTools"; description: "Screenshot and recording tools" }
    GlobalShortcut { appid: "tessera"; name: "screenshotScreen"; description: "Screenshot of the screen"; onPressed: ScreenTools.screenshotScreen() }
    GlobalShortcut { appid: "tessera"; name: "screenshotRegion"; description: "Screenshot of an area"; onPressed: ScreenTools.select("screenshot") }
    GlobalShortcut { appid: "tessera"; name: "ocr"; description: "Copy text from the screen"; onPressed: ScreenTools.select("ocr") }
    GlobalShortcut { appid: "tessera"; name: "screenTranslate"; description: "Translate text on the screen"; onPressed: ScreenTools.select("translate") }
    GlobalShortcut { appid: "tessera"; name: "record"; description: "Start or stop recording"; onPressed: ScreenTools.recording ? ScreenTools.stopRecording() : ScreenTools.select("record") }
    GlobalShortcut { appid: "tessera"; name: "lens"; description: "Search an area with Google Lens"; onPressed: Launch.run([decodeURIComponent(Qt.resolvedUrl("assets/scripts/lens-search.sh").toString().replace("file://", ""))]) }
    GlobalShortcut { appid: "tessera"; name: "pickColor"; description: "Pick a colour"; onPressed: Launch.run(["hyprpicker", "-a", "-r"]) }
    GlobalShortcut { appid: "tessera"; name: "darkMode"; description: "Light or dark appearance"; onPressed: System.toggleDarkMode() }
    GlobalShortcut { appid: "tessera"; name: "caffeine"; description: "Caffeine on or off"; onPressed: System.setKeepAwake(!System.keepAwake, 0) }
    GlobalShortcut {
        appid: "tessera"
        name: "replyLatest"
        description: "Reply to the newest message"
        onPressed: if (!Notifications.replyLatest()) Island.post({ kind: "custom", icon: "chat-circle", title: "Nothing to reply to", subtitle: "Messages you can answer from here show a Reply button", color: Theme.color.secondary }, 3000)
    }
    GlobalShortcut { appid: "tessera"; name: "shareSelection"; description: "Share the selected text with a nearby device"; onPressed: Sharing.shareSelection() }
    // The drop shelf: its shortcut, and the left button going down and up
    // (keybinds.lua; Shelf follows a held drag for a shake or an edge)
    GlobalShortcut { appid: "tessera"; name: "shelf"; description: "Drop shelf"; onPressed: Shelf.toggle(Quickshell.screens.find(s => s.name === Hyprland.focusedMonitor?.name)) }
    GlobalShortcut { appid: "tessera"; name: "pointerDown"; description: "Left button down (drop shelf)"; onPressed: Shelf.pointerDown() }
    GlobalShortcut { appid: "tessera"; name: "pointerUp"; description: "Left button up (drop shelf)"; onPressed: Shelf.pointerUp() }
    // Dictation: the key going down, and coming back up (keymap.json's
    // release bind)
    GlobalShortcut { appid: "tessera"; name: "dictate"; description: "Dictation"; onPressed: Dictation.pressed() }
    GlobalShortcut { appid: "tessera"; name: "dictateRelease"; description: "Dictation (key let go)"; onPressed: Dictation.released() }
    GlobalShortcut { appid: "tessera"; name: "askScreen"; description: "Ask AI about part of the screen"; onPressed: ScreenTools.select("ask") }
    GlobalShortcut { appid: "tessera"; name: "circleSearch"; description: "Circle to search"; onPressed: ScreenTools.select("circle") }
    // (the Rust shell's name for the trackpad long press: gestures.lua uses it
    // whenever tessera-ui is installed, also while this fallback runs)
    GlobalShortcut { appid: "tessera"; name: "circleSearchPointer"; description: "Circle to search (long press)"; onPressed: ScreenTools.select("circle") }
    component Snap: GlobalShortcut {
        required property string layout
        appid: "tessera"
        name: "snap-" + layout
        description: "Move window: " + Tiling.names[layout]
        onPressed: Tiling.snap(layout)
    }
    Snap { layout: "left" }
    Snap { layout: "right" }
    Snap { layout: "top" }
    Snap { layout: "bottom" }
    Snap { layout: "fill" }
    Snap { layout: "center" }
    Snap { layout: "topLeft" }
    Snap { layout: "topRight" }
    Snap { layout: "bottomLeft" }
    Snap { layout: "bottomRight" }
    Snap { layout: "leftThird" }
    Snap { layout: "centerThird" }
    Snap { layout: "rightThird" }
    Snap { layout: "leftTwoThirds" }
    Snap { layout: "rightTwoThirds" }
    // (keymap.json's names for the Rust shell, so the keys work in this one too: compat, 24 Dec)
    GlobalShortcut { appid: "tessera"; name: "minimize"; description: "Minimise window"; onPressed: if (Hyprland.activeToplevel) Apps.minimize(Hyprland.activeToplevel) }
    GlobalShortcut { appid: "tessera"; name: "keyboardLayoutNext"; description: "Next keyboard layout"; onPressed: KeyboardLayout.next() }
    GlobalShortcut { appid: "tessera"; name: "mediaPlay"; description: "Play or pause"; onPressed: Quickshell.execDetached(["playerctl", "play-pause"]) }
    GlobalShortcut { appid: "tessera"; name: "mediaNext"; description: "Next track"; onPressed: Quickshell.execDetached(["playerctl", "next"]) }
    GlobalShortcut { appid: "tessera"; name: "mediaPrev"; description: "Previous track"; onPressed: Quickshell.execDetached(["playerctl", "previous"]) }
    GlobalShortcut {
        appid: "tessera"
        name: "tabs"
        description: "Merge windows into tabs, or move a tab out"
        onPressed: (Hyprland.activeToplevel?.lastIpcObject?.grouped?.length ?? 0) > 1 ? Hyprland.dispatch("hl.dsp.window.move({ out_of_group = true })") : Apps.mergeIntoTabs()
    }
    GlobalShortcut { appid: "tessera"; name: "pip"; description: "Picture in Picture"; onPressed: Tiling.pip() }
    GlobalShortcut { appid: "tessera"; name: "snap-restore"; description: "Return window to previous size"; onPressed: Tiling.restore() }
    GlobalShortcut {
        appid: "tessera"
        name: "overview"
        description: "Overview"
        onPressed: Panels.toggle("overview", Quickshell.screens.find(s => s.name === Hyprland.focusedMonitor?.name))
    }
    // Tap Super alone: Overview (or Spotlight, Settings → Keyboard
    // Shortcuts). Pressing Super arms it, letting go within a moment acts,
    // unless Super went into a shortcut (superTapCancel, from every other
    // Super bind and Super + mouse) or a window or space changed meanwhile.
    property real superDown: 0
    GlobalShortcut {
        appid: "tessera"
        name: "superTap"
        description: "Tap Super (Overview, or as set)"
        onPressed: root.superDown = Date.now()
        onReleased: root.superTapReleased()
    }
    function superTapReleased() {
        const armed = root.superDown > 0 && Date.now() - root.superDown < 700;
        root.superDown = 0;
        if (!armed)
            return;
        const screen = Quickshell.screens.find(s => s.name === Hyprland.focusedMonitor?.name);
        const what = Config.options.keyboard.superTap;
        if (what === "overview")
            Panels.toggle("overview", screen);
        else if (what === "spotlight")
            Panels.toggle("spotlight", screen);
    }
    // (keybinds.lua binds the release of Super to this name whenever
    // tessera-ui is installed, so also while this fallback runs)
    GlobalShortcut {
        appid: "tessera"
        name: "superTapRelease"
        description: "(Super released)"
        onPressed: root.superTapReleased()
    }
    GlobalShortcut {
        appid: "tessera"
        name: "superTapCancel"
        description: "(Super used in a shortcut: not a tap)"
        onPressed: root.superDown = 0
    }
    Connections {
        target: Hyprland
        function onRawEvent(event) {
            if (root.superDown > 0 && ["workspacev2", "openwindow", "movewindowv2", "changefloatingmode", "fullscreen", "closewindow", "focusedmonv2"].includes(event.name))
                root.superDown = 0;
        }
    }
    // The close shortcuts while a shell overlay holds the keyboard
    // (keybinds.lua, TESSERA_CLOSE): Quick Look first (it sits over the
    // rest), else whatever panel or tool is open
    GlobalShortcut {
        appid: "tessera"
        name: "dismiss"
        description: "Close the open overlay"
        onPressed: {
            if (Panels.quickLookPath !== "")
                Panels.quickLookPath = "";
            else
                root.panicReset();
        }
    }
    GlobalShortcut { appid: "tessera"; name: "reset"; description: "Close everything (if something is stuck)"; onPressed: root.panicReset() }
    GlobalShortcut { appid: "tessera"; name: "lock"; description: "Lock the screen"; onPressed: System.power("lock") }
    // (screenshot first, then the report page: Settings → Report a Bug)
    GlobalShortcut { appid: "tessera"; name: "reportBug"; description: "Report a bug"; onPressed: BugReport.start() }

    // qs ipc call panels toggle controlCenter [screenName]
    // The desktop has drawn (the wallpaper is up, the bar and dock follow):
    // the update screen waits for this before it fades out over it
    IpcHandler {
        target: "shell"
        function ready(): string {
            return Wallpaper.started && Config.ready ? "yes" : "no";
        }
    }
    IpcHandler {
        target: "panels"
        function toggle(name: string, screen: string): void {
            Panels.toggle(name, Quickshell.screens.find(s => s.name === screen));
        }
        function open(name: string, screen: string): void {
            Panels.show(name, Quickshell.screens.find(s => s.name === screen));
        }
        function close(): void {
            Panels.close();
        }
        // qs ipc call panels quickLook /path (Quick Look on a file; again: closes it)
        function quickLook(path: string): void {
            Panels.quickLook(path);
        }
        function reset(): void {
            root.panicReset();
        }
        function page(name: string): void {
            Panels.ccPage = name;
        }
        function settings(page: string): void {
            Panels.openSettings(page);
        }
        // qs ipc call panels appStore
        function appStore(): void {
            Panels.openAppStore();
        }
        // qs ipc call panels widgets true|false  (Edit Widgets on the first screen)
        function widgets(on: bool): void {
            Panels.close();
            Panels.screen = Quickshell.screens[0];
            Panels.widgetEditing = on;
        }
        function tab(index: int): void {
            Panels.sidebarTab = index;
        }
        function nctab(index: int): void {
            Panels.ncTab = index;
        }
        // qs ipc call panels shareFiles "$(printf '%s\n' /path/a /path/b)"
        // (one path per line; file managers' Share… entries use this, through
        // assets/scripts/share-files.sh)
        function shareFiles(paths: string): void {
            // (a file:// URI is decoded; a plain path is taken as is: "100%.png")
            const list = paths.split("\n").filter(p => p !== "").map(p => p.startsWith("file://") ? decodeURIComponent(p.slice(7)) : p);
            if (list.length > 0)
                Panels.share(list);
        }
        // qs ipc call panels shareSelection  (the selected text, else what's copied)
        function shareSelection(): void {
            Sharing.shareSelection();
        }
        // qs ipc call panels quicklook /path/to/file  ("" closes it)
        function quicklook(path: string): void {
            Panels.quickLookPath = path;
        }
    }

    LazyLoader {
        active: Quickshell.env("TESSERA_LAB") === "1"
        component: GlassLab {}
    }
}

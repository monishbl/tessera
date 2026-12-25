// Search hears the first letters (25 Dec).
//
// From the moment its shortcut runs until its window has the keyboard, a few
// frames, what's typed still went to the app under it. Those keys wait here
// and go to Search once it has the keyboard; if it doesn't come (400 ms), to
// whatever has it, so none is lost. Shortcuts, modifiers
// and keys that write nothing pass as always.
// (Hyprland 0.57 on: before, as it was.)
//
// And a window's name on Hyprland's own tabs: they draw its title, so while
// they're drawn a named window's title is its name (tags.cpp has the names).
#include <hyprland/src/plugins/PluginAPI.hpp>
#include "compat.hpp"
#if TG_057
#include <hyprland/src/desktop/view/LayerSurface.hpp>
#include <hyprland/src/desktop/view/window/Window.hpp>
#include <hyprland/src/desktop/view/window/WindowMetadata.hpp>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/managers/SeatManager.hpp>
#include <hyprland/src/managers/eventLoop/EventLoopManager.hpp>
#include <hyprland/src/managers/eventLoop/EventLoopTimer.hpp>
#include <hyprland/src/managers/input/InputManager.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <hyprland/src/protocols/InputMethodV2.hpp>
#include <hyprland/src/render/Renderer.hpp>
#include <hyprland/src/state/MonitorState.hpp>
#include <algorithm>
#include <chrono>
#include <string>
#include <utility>
#include <vector>

std::vector<std::pair<PHLWINDOW, std::string>> namedWindows(); // tags.cpp

static constexpr int         kWaitMs = 400;
static constexpr uint32_t    kShortcutMods = (1 << 2) | (1 << 3) | (1 << 6); // (Ctrl, Alt, Super: xkb's usual bits)
static constexpr const char* kSearch = "tessera:spotlight";

struct SEarly {
    IKeyboard::SKeyEvent e;
    uint32_t             depressed, latched, locked, group;
};
static HANDLE              g_earlyHandle = nullptr;
static CFunctionHook *     g_shortcutHook = nullptr, *g_tabsHook = nullptr;
static CHyprSignalListener g_earlyKey, g_earlyFocus;
static SP<CEventLoopTimer> g_earlyTimer;
static std::vector<SEarly> g_early;
static bool                g_waiting = false;
static std::chrono::steady_clock::time_point g_since; // (when it began: never longer than kWaitMs, whatever the timer does)

static PHLLS searchLayer(const SP<CWLSurfaceResource>& surf = nullptr) {
    for (auto& m : State::monitorState()->monitors())
        for (auto& level : m->m_layerSurfaceLayers)
            for (auto& ref : level)
                if (const auto ls = ref.lock(); ls && ls->mapped() && ls->m_namespace == kSearch && (!surf || (ls->wlSurface() && ls->wlSurface()->resource() == surf)))
                    return ls;
    return nullptr;
}

static void giveKeys() {
    g_waiting = false;
    g_earlyTimer->updateTimeout(std::nullopt);
    const auto keys = std::exchange(g_early, {});
    if (keys.empty())
        return;
    for (const auto& k : keys) {
        g_pSeatManager->sendKeyboardMods(k.depressed, k.latched, k.locked, k.group);
        g_pSeatManager->sendKeyboardKey(k.e.timeMs, k.e.keycode, WL_KEYBOARD_KEY_STATE_PRESSED);
        g_pSeatManager->sendKeyboardKey(k.e.timeMs, k.e.keycode, WL_KEYBOARD_KEY_STATE_RELEASED);
    }
    if (const auto kb = g_pSeatManager->m_keyboard.lock()) {
        const auto& m = kb->m_modifiersState;
        g_pSeatManager->sendKeyboardMods(m.depressed, m.latched, m.locked, m.group);
    }
}

typedef void (*origShortcut)(void*, std::string, std::string, bool);
static void hkShortcut(void* self, std::string appid, std::string trigger, bool pressed) {
    const auto ime = g_pInputManager->m_relay.m_inputMethod.lock();
    // (an input method takes the keys itself: not held back from it)
    if (pressed && trigger == "spotlight" && !g_waiting && !(ime && ime->hasGrab()) && !searchLayer()) {
        g_waiting = true;
        g_since   = std::chrono::steady_clock::now();
        g_earlyTimer->updateTimeout(std::chrono::milliseconds(kWaitMs));
    }
    ((origShortcut)g_shortcutHook->m_original)(self, std::move(appid), std::move(trigger), pressed);
}

// The keys that write (evdev's numbers: the letters' rows with Backspace, Tab,
// Return and Space, and the keypad); volume, brightness, Print, the function
// keys, Escape and the modifiers do what they always do
static bool writes(uint32_t code) {
    if (code == 29 || code == 42 || code == 54 || code == 56) // (Ctrl, Shift, Shift, Alt)
        return false;
    return (code >= 2 && code <= 57) || (code >= 71 && code <= 83) || code == 86;
}

static void onEarlyKey(IKeyboard::SKeyEvent e, Event::SCallbackInfo& info) {
    if (!g_waiting || info.cancelled || !writes(e.keycode))
        return;
    if (std::chrono::steady_clock::now() - g_since > std::chrono::milliseconds(2 * kWaitMs)) {
        giveKeys();
        return;
    }
    const auto held = std::ranges::any_of(g_early, [&](const SEarly& k) { return k.e.keycode == e.keycode; });
    if (e.state != WL_KEYBOARD_KEY_STATE_PRESSED) {
        // (one that went down here goes up here; the shortcut's own passes)
        info.cancelled = held;
        return;
    }
    const auto kb = g_pSeatManager->m_keyboard.lock();
    if (!kb || (kb->m_modifiersState.depressed & kShortcutMods))
        return;
    const auto& m = kb->m_modifiersState;
    g_early.push_back({e, m.depressed, m.latched, m.locked, m.group});
    info.cancelled = true;
}

typedef void (*origTabs)(void*, Render::CRenderContext&, PHLMONITOR, float const&, const Render::SWindowRenderPresentation&);
static void hkTabs(void* self, Render::CRenderContext& ctx, PHLMONITOR mon, float const& a, const Render::SWindowRenderPresentation& p) {
    std::vector<std::pair<PHLWINDOW, std::string>> named = namedWindows();
    for (auto& [w, name] : named)
        std::swap(const_cast<std::string&>(w->metadata().title()), name);
    ((origTabs)g_tabsHook->m_original)(self, ctx, mon, a, p);
    for (auto& [w, name] : named)
        std::swap(const_cast<std::string&>(w->metadata().title()), name);
}

static CFunctionHook* hookOn(const char* name, const char* full, void* to) {
    for (auto& f : HyprlandAPI::findFunctionsByName(g_earlyHandle, name)) {
        if (f.demangled.find(full) == std::string::npos)
            continue;
        auto* h = HyprlandAPI::createFunctionHook(g_earlyHandle, f.address, to);
        if (h && h->hook())
            return h;
        if (h)
            HyprlandAPI::removeFunctionHook(g_earlyHandle, h);
        return nullptr;
    }
    return nullptr;
}

void earlyInit(HANDLE handle) {
    g_earlyHandle = handle;
    g_earlyTimer  = makeShared<CEventLoopTimer>(std::nullopt, [](SP<CEventLoopTimer>, void*) { giveKeys(); }, nullptr);
    g_pEventLoopManager->addTimer(g_earlyTimer);
    g_tabsHook     = hookOn("draw", "CHyprGroupBarDecoration::draw(", (void*)&hkTabs);
    g_shortcutHook = hookOn("sendGlobalShortcutEvent", "CGlobalShortcutsProtocol::sendGlobalShortcutEvent(", (void*)&hkShortcut);
    if (!g_shortcutHook)
        return;
    g_earlyKey   = Event::bus()->m_events.input.keyboard.key.listen([](IKeyboard::SKeyEvent e, Event::SCallbackInfo& info) { onEarlyKey(e, info); });
    g_earlyFocus = Event::bus()->m_events.input.keyboard.focus.listen([](SP<CWLSurfaceResource> s) {
        // (just after: it's told it has the keyboard first)
        if (g_waiting && s && searchLayer(s))
            g_earlyTimer->updateTimeout(std::chrono::milliseconds(1));
    });
}

std::string earlyStats() {
    return std::string("search keys ") + (g_shortcutHook ? "yes" : "no") + ", tab names " + (g_tabsHook ? "yes" : "no");
}

void earlyExit() {
    g_earlyKey.reset();
    g_earlyFocus.reset();
    if (g_earlyTimer) {
        if (g_waiting)
            giveKeys();
        g_pEventLoopManager->removeTimer(g_earlyTimer);
        g_earlyTimer.reset();
    }
    g_waiting = false;
    for (auto** h : {&g_shortcutHook, &g_tabsHook})
        if (*h) {
            HyprlandAPI::removeFunctionHook(g_earlyHandle, *h);
            *h = nullptr;
        }
}
#else
void        earlyInit(HANDLE) {}
void        earlyExit() {}
std::string earlyStats() { return "search keys no, tab names no"; }
#endif

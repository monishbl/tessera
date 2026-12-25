// SPDX-License-Identifier: GPL-3.0-or-later
// An app that asks to be minimized: its own button, or its window closed
// (Webex minimizes itself then, and stays running). Hyprland hears it and
// does nothing, so the window just stayed (25 Dec). Here it goes where the
// dock's minimize puts it, and comes back the same ways, or when the app asks
// (its tray icon, started again): to the space you're on, where Hyprland alone
// opened the hidden space over it. Not a full-screen window: many games ask
// for it each time they lose the keyboard.
//
// And a window that opened at a fixed size (a splash or sign-in, which float)
// and then became the app's real one, which can be sized: Hyprland left it
// floating (Webex, 25 Dec). It's tiled then, as new windows are, unless a
// rule floats it (the floating setting is one).
// (0.57 on: before, a window's requests aren't said to a plugin)
#include <hyprland/src/plugins/PluginAPI.hpp>
#include "compat.hpp"
#if TG_057
#include <hyprland/src/desktop/state/FocusState.hpp>
#include <hyprland/src/desktop/state/WindowState.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/managers/eventLoop/EventLoopManager.hpp>
#include <hyprland/src/managers/eventLoop/EventLoopTimer.hpp>
#include <hyprland/src/managers/fullscreen/FullscreenController.hpp>
#include <hyprland/src/desktop/view/window/Window.hpp>
#include <hyprland/src/desktop/view/window/WindowBackend.hpp>
#include <algorithm>
#include <chrono>
#include <utility>
#include <vector>

struct SAsks {
    PHLWINDOWREF        window;
    CHyprSignalListener state, activation, traits;
    bool                fixed = false; // floats for its fixed size alone
};
static std::vector<SAsks>        g_asks;
static std::vector<std::pair<PHLWINDOWREF, bool>> g_asked; // (true: minimized)
static std::vector<PHLWINDOWREF> g_toTile;
static CHyprSignalListener       g_minOpen;
static SP<CEventLoopTimer>       g_minTimer;
static constexpr const char*     kMinimized = "special:minimized";

static bool isAway(const PHLWINDOW& w) { return w->m_workspace && w->m_workspace->displayName() == kMinimized; }

// (from a timer: not while the window is still telling everyone)
static void minimizeNow() {
    for (const auto& ref : std::exchange(g_toTile, {})) {
        auto w = ref.lock();
        if (w && w->mapped() && w->isFloating() && !w->backend().traits().suggestsFloat && !w->m_ruleApplicator->static_.floating.value_or(false) &&
            !Fullscreen::controller()->isFullscreen(w))
            (void)Config::Actions::floatWindow(Config::Actions::TOGGLE_ACTION_DISABLE, w);
    }
    for (const auto& [ref, away] : std::exchange(g_asked, {})) {
        auto w = ref.lock();
        if (!w || !w->mapped() || !w->m_workspace || isAway(w) == away)
            continue;
        if (away) {
            if (Fullscreen::controller()->isFullscreen(w, Fullscreen::FSMODE_FULLSCREEN))
                continue;
            // (told so, and told again when it's focused: an app that still
            // thinks it's minimized wouldn't ask the next time)
            w->backend().setMinimized(true);
            (void)Config::Actions::moveToWorkspace(kMinimized, true, w);
        } else if (auto mon = Desktop::focusState()->monitor(); mon && mon->m_activeWorkspace) {
            (void)Config::Actions::moveToWorkspace(mon->m_activeWorkspace, true, w);
            Desktop::focusState()->fullWindowFocus(w, Desktop::FOCUS_REASON_CLICK);
        }
    }
}

static void asked(const PHLWINDOWREF& w, bool away) {
    if (!g_minTimer)
        return;
    g_asked.emplace_back(w, away);
    g_minTimer->updateTimeout(std::chrono::milliseconds(1));
}

// Fixed in size, and nothing else that floats a window (a dialog, a menu)
static bool onlyFixed(const PHLWINDOW& w) {
    const auto t = w->backend().traits();
    return w->isFloating() && t.suggestsFloat && !t.overrideRedirect && !t.modal && !t.transient && !w->backend().parent() && !w->m_ruleApplicator->static_.floating.value_or(false);
}

static void minimizeWatch(const PHLWINDOW& w, bool opened) {
    if (!w)
        return;
    std::erase_if(g_asks, [&](const SAsks& a) { return a.window.expired() || a.window.lock() == w; });
    const PHLWINDOWREF ref = w;
    auto&              e   = w->backend().m_events;
    g_asks.push_back({ref,
                      e.stateRequest.listen([ref](const Desktop::View::SBackendStateRequest& r) {
                          if (r.minimized)
                              asked(ref, *r.minimized);
                      }),
                      e.activationRequest.listen([ref] {
                          if (auto w = ref.lock(); w && isAway(w))
                              asked(ref, false);
                      }),
                      e.traitsChanged.listen([ref](const Desktop::View::SBackendTraits& t) {
                          auto it = std::ranges::find_if(g_asks, [&](const SAsks& a) { return a.window == ref; });
                          if (it == g_asks.end() || !it->fixed || t.suggestsFloat || !g_minTimer)
                              return;
                          it->fixed = false;
                          g_toTile.push_back(ref);
                          g_minTimer->updateTimeout(std::chrono::milliseconds(1));
                      }),
                      opened && onlyFixed(w)});
}

void minimizeInit() {
    g_minTimer = makeShared<CEventLoopTimer>(std::nullopt, [](SP<CEventLoopTimer>, void*) { minimizeNow(); }, nullptr);
    g_pEventLoopManager->addTimer(g_minTimer);
    for (const auto& w : Desktop::windowState()->windows())
        minimizeWatch(w, false);
    g_minOpen = Event::bus()->m_events.window.open.listen([](PHLWINDOW w) { minimizeWatch(w, true); });
}

void minimizeExit() {
    g_minOpen.reset();
    g_asks.clear();
    g_asked.clear();
    g_toTile.clear();
    if (g_minTimer) {
        g_pEventLoopManager->removeTimer(g_minTimer);
        g_minTimer.reset();
    }
}
#else
void minimizeInit() {}
void minimizeExit() {}
#endif

// SPDX-License-Identifier: GPL-3.0-or-later
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/pointer/PointerManager.hpp>
#include <hyprland/src/managers/input/InputManager.hpp>
#include <hyprland/src/state/MonitorState.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <chrono>
#include <sstream>
#include <string>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/desktop/state/FocusState.hpp>
#include <hyprland/src/desktop/state/WindowState.hpp>
#include "compat.hpp"
#include <hyprland/src/managers/eventLoop/EventLoopManager.hpp>
#include <hyprland/src/managers/eventLoop/EventLoopTimer.hpp>
#include "pointer-policy.hpp"
#include "focus-policy.hpp"

static CFunctionHook* hook = nullptr;
// Why the pointer hook isn't in place ("" when it is): "notfound" (no
// CPointerManager::move in this Hyprland), "failed" (found, but Hyprland's
// hook system couldn't patch it)
static std::string hookProblem = "notfound";
static int mode = 0;
static double corner = 24;
static std::string confinement;
static double confineUntil = 0;
static double milliseconds() { return std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now().time_since_epoch()).count(); }
static std::string previousMonitor;
static PointerPolicy::Resistance resistance;
using Move = void (*)(void*, const Vector2D&);

static void movePointer(void* self, const Vector2D& delta) {
    if (!confinement.empty() && milliseconds() > confineUntil) confinement.clear();
    const auto original = reinterpret_cast<Move>(hook->m_original);
    if ((!mode && confinement.empty()) || g_pInputManager->isConstrained()) {
        original(self, delta);
        return;
    }
    const auto old = g_pInputManager->getMouseCoordsInternal();
    PointerPolicy::Point from{old.x, old.y}, to{old.x + delta.x, old.y + delta.y};
    for (const auto& monitor : State::monitorState()->monitors()) {
        const auto box = monitor->logicalBox();
        const PointerPolicy::Box bounds{box.x, box.y, box.w, box.h};
        if (!confinement.empty() && monitor->m_name == confinement) {
            // Only confine a pointer already on the selection's screen. Never
            // teleport a pointer from another screen due to a stale overlay.
            if (PointerPolicy::contains(bounds, from)) {
                to = PointerPolicy::clamp(bounds, to);
                original(self, Vector2D{to.x - old.x, to.y - old.y});
                return;
            }
        }
    }
    for (const auto& monitor : State::monitorState()->monitors()) {
        const auto box = monitor->logicalBox();
        const PointerPolicy::Box bounds{box.x, box.y, box.w, box.h};
        if (!PointerPolicy::contains(bounds, from)) continue;
        if (previousMonitor != monitor->m_name) { resistance.reset(); previousMonitor = monitor->m_name; }
        const auto now = milliseconds();
        to = PointerPolicy::limit(bounds, from, to, mode, corner, now, resistance);
        break;
    }
    original(self, Vector2D{to.x - old.x, to.y - old.y});
}

// ── Focus that follows the pointer, and windows brought forward ──────────
// (focus-policy.hpp says when; the shell turns it on for hover focus with
// `pointer-follow 1`.) Also when the user last clicked or typed, so the shell
// can tell a window asking for attention right after a click on a link (bring
// it forward) from one pinging on its own (just show it wants attention).
static bool               followFocus = false;
static double             lastInput   = -1e12;
static CHyprSignalListener focusListener, keyListener, buttonListener;

static bool inBox(const CBox& b, const Vector2D& p) {
    return p.x >= b.x && p.y >= b.y && p.x < b.x + b.w && p.y < b.y + b.h;
}
static bool shows(const PHLWINDOW& w) {
#if TG_057
    return w && w->mapped() && !w->isHidden() && w->m_workspace && w->m_workspace->visible();
#else
    return w && w->m_isMapped && !w->isHidden() && w->m_workspace && w->m_workspace->isVisible();
#endif
}
// Hyprland's reason as the policy's own (focus-policy.hpp): by name, so it
// holds whatever values a Hyprland gives them (0.57 made them bit flags and
// added CLICK_DOWN and CLICK_UP; read by number they meant other reasons)
static FocusPolicy::Reason ourReason(Desktop::eFocusReason r) {
    using namespace Desktop;
    switch (r) {
    case FOCUS_REASON_UNKNOWN: return FocusPolicy::UNKNOWN;
    case FOCUS_REASON_FFM: return FocusPolicy::FFM;
    case FOCUS_REASON_KEYBIND: return FocusPolicy::KEYBIND;
    case FOCUS_REASON_DISPATCH_FOCUSWINDOW: return FocusPolicy::DISPATCH_FOCUSWINDOW;
    case FOCUS_REASON_DISPATCH_MOVEWINDOWINTOGROUP: return FocusPolicy::DISPATCH_MOVEWINDOWINTOGROUP;
    case FOCUS_REASON_CLICK: return FocusPolicy::CLICK;
#if TG_057
    case FOCUS_REASON_CLICK_DOWN:
    case FOCUS_REASON_CLICK_UP: return FocusPolicy::CLICK;
#endif
    case FOCUS_REASON_OTHER: return FocusPolicy::OTHER;
    case FOCUS_REASON_DESKTOP_STATE_CHANGE: return FocusPolicy::DESKTOP_STATE_CHANGE;
    case FOCUS_REASON_SWITCH_TO_WINDOW_SOFT: return FocusPolicy::SWITCH_TO_WINDOW_SOFT;
    case FOCUS_REASON_SWITCH_TO_WINDOW_HARD: return FocusPolicy::SWITCH_TO_WINDOW_HARD;
    case FOCUS_REASON_GROUP_CURRENT_WINDOW_CHANGE: return FocusPolicy::GROUP_CURRENT_WINDOW_CHANGE;
    case FOCUS_REASON_WORKSPACE_CHANGE: return FocusPolicy::WORKSPACE_CHANGE;
    case FOCUS_REASON_TOGGLE_SPECIAL_WORKSPACE: return FocusPolicy::TOGGLE_SPECIAL_WORKSPACE;
    case FOCUS_REASON_UNMAP_WINDOW_TILING: return FocusPolicy::UNMAP_WINDOW_TILING;
    case FOCUS_REASON_UNMAP_WINDOW_FLOATING: return FocusPolicy::UNMAP_WINDOW_FLOATING;
    case FOCUS_REASON_UNMAP_GROUPED_WINDOW: return FocusPolicy::UNMAP_GROUPED_WINDOW;
    case FOCUS_REASON_NEW_WINDOW: return FocusPolicy::NEW_WINDOW;
    case FOCUS_REASON_GHOSTS: return FocusPolicy::GHOSTS;
    default: return FocusPolicy::CLICK; // (a reason newer than this list: never a warp)
    }
}

// The window brought forward last, and the timer that looks at it once the
// focus change has settled (not from inside it). A timer of ours, not
// Hyprland's doLater: one still queued when the plugin was unloaded ran code
// that was gone (24 Dec)
static PHLWINDOWREF           settling;
static Desktop::eFocusReason  settlingReason = Desktop::FOCUS_REASON_UNKNOWN;
static SP<CEventLoopTimer>    settleTimer;

static void focusSettled() {
    const auto win = settling.lock();
    settling.reset();
    if (!followFocus || !shows(win) || g_pInputManager->isConstrained())
        return;
    const auto pos   = Pointer::mgr()->position();
    const auto box   = win->getWindowMainSurfaceBox();
    bool       other = false;
    for (auto& o : Desktop::windowState()->windows())
        if (o != win && shows(o) && inBox(o->getWindowMainSurfaceBox(), pos)) {
            other = true;
            break;
        }
    if (FocusPolicy::shouldWarp(ourReason(settlingReason), inBox(box, pos), other))
        Pointer::mgr()->warpTo(box.middle());
}

static void onFocus(PHLWINDOW w, Desktop::eFocusReason reason) {
    if (!followFocus || !shows(w) || !FocusPolicy::broughtForward(ourReason(reason)))
        return;
    settling       = w;
    settlingReason = reason;
    if (!settleTimer) {
        settleTimer = makeShared<CEventLoopTimer>(std::nullopt, [](SP<CEventLoopTimer>, void*) { focusSettled(); }, nullptr);
        g_pEventLoopManager->addTimer(settleTimer);
    }
    settleTimer->updateTimeout(std::chrono::milliseconds(1));
}
static void focusInit() {
    focusListener  = Event::bus()->m_events.window.active.listen([](PHLWINDOW w, Desktop::eFocusReason r) { onFocus(w, r); });
    keyListener    = Event::bus()->m_events.input.keyboard.key.listen([](IKeyboard::SKeyEvent e, Event::SCallbackInfo&) {
        if (e.state == WL_KEYBOARD_KEY_STATE_PRESSED)
            lastInput = milliseconds();
    });
    buttonListener = Event::bus()->m_events.input.mouse.button.listen([](IPointer::SButtonEvent e, Event::SCallbackInfo&) {
        if (e.state == WL_POINTER_BUTTON_STATE_PRESSED)
            lastInput = milliseconds();
    });
}

void pointerInit(HANDLE handle) {
    focusInit();
    hookProblem = "notfound";
    for (const auto& fn : HyprlandAPI::findFunctionsByName(handle, "move")) {
        if (fn.demangled.find("CPointerManager::move(") == std::string::npos) continue;
        hook = HyprlandAPI::createFunctionHook(handle, fn.address, reinterpret_cast<void*>(&movePointer));
        // A hook that couldn't be put in place is handed back, not kept
        if (hook && !hook->hook()) {
            HyprlandAPI::removeFunctionHook(handle, hook);
            hook = nullptr;
        }
        hookProblem = hook ? "" : "failed";
        break;
    }
}
bool pointerReady() { return hook != nullptr; }
const std::string& pointerProblem() { return hookProblem; }
void pointerExit() {
    // The hook itself is removed by Hyprland when the plugin unloads (as in
    // main.cpp's exit); only our state is reset here
    hook = nullptr; mode = 0; confinement.clear(); resistance.reset(); previousMonitor.clear();
    focusListener.reset();
    keyListener.reset();
    buttonListener.reset();
    if (settleTimer) {
        settleTimer->cancel();
        g_pEventLoopManager->removeTimer(settleTimer);
        settleTimer.reset();
    }
    settling.reset();
    followFocus = false;
}
std::string pointerCommand(const std::string& verb, std::istringstream& in) {
    if (verb == "pointer-follow") { // 1: focus follows the pointer (hover), 0: click
        int on;
        if (!(in >> on) || (on != 0 && on != 1))
            return "error: pointer-follow expects 0 or 1";
        followFocus = on == 1;
        return "ok";
    }
    if (verb == "input-age") // ms since the last key or button press
        return std::to_string((long long)(milliseconds() - lastInput));
    if (verb == "pointer-refocus") {
        // simulateMouseMovement alone is insufficient after 500ms of idle:
        // Hyprland resets accumulated motion to zero, failing its > threshold
        // check. Reset only that movement timer, then use normal hit-testing so
        // exclusive layers, pointer grabs and no-follow rules remain respected.
        g_pInputManager->m_lastCursorMovement.reset();
        g_pInputManager->simulateMouseMovement();
        return "ok";
    }
    // Boundaries and confinement work through the move hook
    if (!hook) return "error: pointer boundary hook unavailable; rebuild for this Hyprland version";
    if (verb == "pointer-policy") {
        int requested; double pixels;
        if (!(in >> requested >> pixels) || requested < 0 || requested > 2 || !std::isfinite(pixels) || pixels < 4 || pixels > 100)
            return "error: pointer-policy expects mode 0..2 and corner size 4..100";
        mode = requested; corner = pixels; resistance.reset();
    } else if (verb == "pointer-confine") {
        std::string monitor;
        if (!(in >> monitor)) return "error: pointer-confine expects monitor or -";
        confinement = monitor == "-" ? "" : monitor;
        confineUntil = milliseconds() + 1500;
        resistance.reset();
    }
    return "ok";
}

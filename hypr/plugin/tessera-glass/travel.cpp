// The bar and the Dock go with their space (25 Dec).
//
// Hyprland keeps Top layers where they are while spaces slide under them, and
// hides them over a full-screen app with a fade of its own. Between a normal
// space and a full-screen one that read as a glitch: the bar was gone at once
// from the space sliding out, or there at once over the full-screen app still
// on its way out. While both kinds are on a screen, the bar and the Dock are
// moved with the normal one (its slide, a swipe's drag, its fade), so they
// belong to it; at rest they're where Hyprland puts them, shown or hidden as
// it would have them. Between two normal spaces they stay put, as before.
// (0.57 on: before, layers and spaces are kept differently: as it was.)
#include <hyprland/src/plugins/PluginAPI.hpp>
#include "compat.hpp"
#if TG_057
#include <hyprland/src/desktop/view/LayerSurface.hpp>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/managers/fullscreen/FullscreenController.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <hyprland/src/state/MonitorState.hpp>
#include <hyprland/src/state/workspace/State.hpp>
#include <algorithm>
#include <cmath>
#include <vector>

static CHyprSignalListener   g_travelFrame;
static std::vector<PHLLSREF> g_travelling;
static constexpr int         kTop = 2; // (zwlr_layer_shell_v1: background, bottom, top, overlay)

static bool goesAlong(const PHLLS& ls) {
    return ls && ls->mapped() && !(ls->m_flags & Desktop::View::LAYER_FLAG_ABOVE_FULLSCREEN) && (ls->m_namespace == "tessera:bar" || ls->m_namespace == "tessera:dock");
}

static bool covered(const PHLWORKSPACE& ws) {
    const auto w = Fullscreen::controller()->getFullscreenWindow(ws, true);
    return w && Fullscreen::controller()->getFullscreenModes(w).internal != Fullscreen::FSMODE_MAXIMIZED;
}

static bool onTheMove(const PHLWORKSPACE& ws) {
    return ws->m_renderOffset->isBeingAnimated() || ws->m_alpha->isBeingAnimated() || ws->m_forceRendering;
}

static void put(const PHLLS& ls, const Vector2D& offset, float alpha) {
    // (only when it changes: each damages the layer)
    const auto pos = ls->m_geometry.pos() + offset;
    if (ls->positionAnimation()->value() != pos || ls->positionAnimation()->goal() != pos)
        ls->positionAnimation()->setValueAndWarp(pos);
    auto& a = ls->alpha()[Desktop::View::LS_ALPHA_FADE];
    if (a->value() != alpha || a->goal() != alpha)
        a->setValueAndWarp(alpha);
}

static void travel(const PHLMONITOR& m) {
    PHLWORKSPACE normal;
    bool         full = false, moving = false;
    for (const auto& ref : State::Workspace::state()->workspaces()) {
        const auto ws = ref.lock();
        if (!ws || ws->m_monitor != m || ws->type() == Workspace::eWorkspaceType::SPECIAL)
            continue;
        const bool active = ws == m->m_activeWorkspace, moves = onTheMove(ws);
        if (!active && !moves)
            continue;
        moving |= moves;
        if (covered(ws))
            full = true;
        // (several, switching fast: the one nearest its place)
        else if (!normal || ws->m_renderOffset->value().size() < normal->m_renderOffset->value().size())
            normal = ws;
    }
    if (normal && full && moving) {
        for (auto& ref : m->m_layerSurfaceLayers[kTop]) {
            const auto ls = ref.lock();
            if (!goesAlong(ls))
                continue;
            if (std::ranges::find(g_travelling, ref) == g_travelling.end())
                g_travelling.push_back(ref);
            put(ls, normal->m_renderOffset->value(), std::clamp(normal->m_alpha->value(), 0.f, 1.f));
        }
        return;
    }
    // (made over a full-screen app, the shell started again under one: Hyprland
    // let it stay above every one after, too. Only that one.)
    if (!full)
        for (auto& ref : m->m_layerSurfaceLayers[kTop])
            if (const auto ls = ref.lock(); ls && (ls->m_namespace == "tessera:bar" || ls->m_namespace == "tessera:dock"))
                ls->m_flags &= ~Desktop::View::LAYER_FLAG_ABOVE_FULLSCREEN;
    if (g_travelling.empty())
        return;
    // arrived: back in place, hidden if a full-screen app is what's here now
    std::erase_if(g_travelling, [&](const PHLLSREF& ref) {
        const auto ls = ref.lock();
        if (!ls)
            return true;
        if (ls->m_monitor != m)
            return false;
        put(ls, {}, ls->isHiddenByFullscreen(m) ? 0.f : 1.f);
        return true;
    });
}

void travelInit() {
    g_travelFrame = Event::bus()->m_events.render.pre.listen([](PHLMONITOR m) {
        if (m && m->m_activeWorkspace)
            travel(m);
    });
}

void travelExit() {
    g_travelFrame.reset();
    for (const auto& ref : g_travelling)
        if (const auto ls = ref.lock())
            if (const auto m = ls->m_monitor.lock())
                put(ls, {}, ls->isHiddenByFullscreen(m) ? 0.f : 1.f);
    g_travelling.clear();
}
#else
void travelInit() {}
void travelExit() {}
#endif

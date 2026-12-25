// SPDX-License-Identifier: GPL-3.0-or-later
// A window's name, given by the person for as long as the window is open: a
// small tag on its top border, past the top left corner, the border through
// its middle. Drawn as part of the window, so it moves with it on the same
// frame and lies under the windows above it. A click goes through to the
// window, as if it weren't there; a second one right after it, and a right
// click, are the tag's. A window with no name shows an empty one while the
// pointer rests anywhere on its top border: a click on it or on that border
// (dragged, it still sizes the window), or a right click there, names the
// window. The shell is told where:
//   tessera-tag>>edit|menu,0xADDR,x,y,w,h,px,py   its box and the pointer, global logical
//
// hyprctl tessera-glass tags dark|light|material [<font family>]   the look; the tags not said again right after go
// hyprctl tessera-glass tag <0xaddress> [<name>]                    (no name: taken away)
// hyprctl tessera-glass tag-size <0xaddress> small|medium|large     said before its `tag`
//
// The names are the shell's (host wm/names.rs): it sends them all again when
// the plugin loads or the look changes. A window without one costs nothing.

#define WLR_USE_UNSTABLE
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/render/decorations/IHyprWindowDecoration.hpp>
#include <hyprland/src/render/pass/PassElement.hpp>
#include <hyprland/src/render/OpenGL.hpp>
#include <hyprland/src/render/Renderer.hpp>
#include "compat.hpp"
#include <hyprland/src/desktop/state/FocusState.hpp>
#include <hyprland/src/desktop/state/WindowState.hpp>
#include <hyprland/src/desktop/state/ViewHitTester.hpp>
#include <hyprland/src/desktop/state/ViewState.hpp>
#include <hyprland/src/protocols/LayerShell.hpp>
#include <hyprland/src/devices/IPointer.hpp>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/managers/SeatManager.hpp>
#include <hyprland/src/managers/SessionLockManager.hpp>
#include <hyprland/src/managers/eventLoop/EventLoopManager.hpp>
#include <hyprland/src/managers/eventLoop/EventLoopTimer.hpp>
#include <hyprland/src/managers/fullscreen/FullscreenController.hpp>
#include <hyprland/src/managers/input/InputManager.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <algorithm>
#include <chrono>
#include <cmath>
#include <format>
#include <map>
#include <vector>

using namespace Render;
using namespace Render::GL;

#if TG_057
#define TG_CTX CRenderContext& ctx
#define TG_CTX_ CRenderContext &ctx,
#define TG_C ctx
#define TG_C_ ctx,
static bool tgMapped(const PHLWINDOW& w) { return w->mapped(); }
static bool tgShown(const PHLWORKSPACE& ws) { return ws->visible(); }
static bool tgNoBorders(const PHLWINDOW& w) { return w->backend().traits().suggestsNoBorder; }
static float tgRounding(const PHLWINDOW& w) { return w->presentation().rounding(); }
static bool tgCutCorner(const PHLWINDOW& w, const Vector2D& p) { return w->presentation().isInCurvedCorner(p.x, p.y); }
static bool tgSuper() { return (bool)(g_pInputManager->getModsFromAllKBs() & Input::HL_MODIFIER_META); }
#else
#define TG_CTX
#define TG_CTX_
#define TG_C
#define TG_C_
static bool tgMapped(const PHLWINDOW& w) { return w->m_isMapped; }
static bool tgPinned(const PHLWINDOW& w) { return w->m_pinned; }
static bool tgShown(const PHLWORKSPACE& ws) { return ws->isVisible(); }
static bool tgNoBorders(const PHLWINDOW& w) { return w->m_X11DoesntWantBorders; }
static float tgRounding(const PHLWINDOW& w) { return w->rounding(); }
static bool tgCutCorner(const PHLWINDOW& w, const Vector2D& p) { return w->isInCurvedCorner(p.x, p.y); }
static bool tgSuper() { return g_pInputManager->getModsFromAllKBs() & HL_MODIFIER_META; }
#endif

// (controls.cpp: Material's container and ink, sent with its look)
void controlsColors(CHyprColor& bg, CHyprColor& ink);

// Logical px, by size (small, medium, large): height, its words' room each
// side, the widest its words get, their size in points. (No higher: half of it
// is over the border, and under a menu bar right above it reached its words)
struct STagSize {
    float h, pad, maxText, pt;
};
constexpr STagSize kSizes[] = {{22, 11, 200, 9}, {25, 13, 260, 11}, {28, 16, 340, 14}};
// (from the window's left edge: past its round corner, at least this)
constexpr float    kLeft    = 12;
// The border's part that names its window: this far out from the edge, this
// far along the top and down the side from the corner
constexpr float    kEdge = 8, kEdgeY = 48;
// (resting there: a little inside too; this long until the empty tag shows,
// and until it goes once left)
constexpr float    kEdgeIn = 3;
constexpr int      kShowMs = 120, kHideMs = 200;
constexpr const char* kEmpty = "Name this window";
// (a second click this soon, this near, makes a double click)
constexpr int   kDoubleMs = 400;
constexpr float kDoublePx = 6;

static HANDLE      g_tagHandle = nullptr;
static std::string g_look = "dark", g_font;
class CTesseraTag;
static std::vector<CTesseraTag*> g_tags;
static std::map<std::string, int> g_sizes; // by window; `tags` empties it
static CHyprSignalListener        g_tagButton;
static bool                       g_names = false; // a shell that gives names is there (it said `tags`)
static SP<CEventLoopTimer>        g_sweep;         // after `tags`: those it didn't say again go

class CTagPass : public IPassElement {
  public:
    // (its box and blur are settled here: Hyprland stops, and the session with
    // it, at an element that blurs and has no box, as a tag whose window
    // closed meanwhile would)
    CTagPass(CTesseraTag* d, float a, const CBox& box, bool blur) : m_deco(d), m_a(a), m_box(box), m_blur(blur) {}
    std::vector<UP<IPassElement>> draw(TG_CTX) override;
    bool                          needsLiveBlur(TG_CTX) override { return m_blur; }
    bool                          needsPrecomputeBlur(TG_CTX) override { return false; }
    std::optional<CBox>           boundingBox(TG_CTX) override { return m_box; }
    const char*                   passName() override { return "CTesseraTagPass"; }
    ePassElementType              type() override { return EK_CUSTOM; }

  private:
    CTesseraTag* m_deco;
    float        m_a;
    CBox         m_box; // on its display, logical
    bool         m_blur;
};

class CTesseraTag : public IHyprWindowDecoration {
  public:
    CTesseraTag(PHLWINDOW w, const std::string& name, int size, bool empty = false) : IHyprWindowDecoration(w), m_size(size), m_empty(empty), m_window(w), m_name(name), m_s(kSizes[size]) { g_tags.push_back(this); }
    ~CTesseraTag() override { std::erase(g_tags, this); }

    // (half of it is over the window's top edge: said, so that part is
    // redrawn as the window moves; no room is kept for it)
    SDecorationPositioningInfo getPositioningInfo() override {
        SDecorationPositioningInfo info;
        info.policy         = DECORATION_POSITION_ABSOLUTE;
        info.edges          = DECORATION_EDGE_TOP;
        info.desiredExtents = {Vector2D(0.0, m_s.h / 2.0 + 2), Vector2D(0.0, 0.0)};
        info.reserved       = false;
        return info;
    }
    void             onPositioningReply(const SDecorationPositioningReply&) override {}
    eDecorationType  getDecorationType() override { return DECORATION_CUSTOM; }
    // (not OVERLAY: Hyprland 0.57 leaves that layer out for a tiled window that
    // isn't in front)
    eDecorationLayer getDecorationLayer() override { return DECORATION_LAYER_OVER; }
    uint64_t         getDecorationFlags() override { return 0; }
    std::string      getDisplayName() override { return "TesseraTag"; }
    void             updateWindow(PHLWINDOW) override { damageEntire(); }
    void             damageEntire() override {
        if (auto b = box(); b.w > 0)
            g_pHyprRenderer->damageBox(b.expand(3));
    }

#if TG_057
    void draw(CRenderContext& ctx, PHLMONITOR mon, float const& a, const SWindowRenderPresentation&) override {
        if (!ready(mon) || box().w <= 0)
            return;
        g_pHyprRenderer->addPassElement(ctx, makeUnique<CTagPass>(this, a, passBox(mon), g_look != "material" && !ctx.m_currentPass && !ctx.m_renderingSnapshot));
    }
#else
    void draw(PHLMONITOR mon, float const& a) override {
        if (!ready(mon) || box().w <= 0)
            return;
        g_pHyprRenderer->m_renderPass.add(makeUnique<CTagPass>(this, a, passBox(mon), g_look != "material"));
    }
#endif

    void rename(const std::string& name) {
        damageEntire();
        m_name = name;
        m_text.clear();
        damageEntire();
    }
    void restyle() {
        m_text.clear();
        damageEntire();
    }
    void resize(int size) {
        if (size == m_size)
            return;
        damageEntire();
        m_size = size;
        m_s    = kSizes[size];
        m_text.clear();
        g_pDecorationPositioner->repositionDeco(this);
        damageEntire();
    }
    PHLWINDOW window() { return m_window.lock(); }
    const std::string& name() const { return m_name; }
    int        m_size;
    const bool m_empty; // no name: only while the pointer is by it
    bool       m_stale = false;

    // Global logical box, following the window as drawn
    CBox box() {
        auto w = m_window.lock();
        if (!w || !tgMapped(w))
            return {};
        CBox b = w->getWindowMainSurfaceBox();
#if TG_057
        const auto pres = w->presentation().renderPresentation();
        b.translate(pres.floatingOffset + pres.workspaceOffset);
#else
        b.translate(w->m_floatingOffset);
        if (w->m_workspace && !tgPinned(w))
            b.translate(w->m_workspace->m_renderOffset->value());
#endif
        const double left = leftOf(w);
        const double wide = std::min<double>(m_textW + 2 * m_s.pad, std::max(0.0, b.w - 2 * left));
        return {b.x + left, b.y - m_s.h / 2, wide, m_s.h};
    }

    void renderPass(TG_CTX_ float a, bool blur) {
#if TG_057
        auto mon = ctx.m_data.pMonitor.lock();
#else
        auto mon = g_pHyprRenderer->m_renderData.pMonitor.lock();
#endif
        if (!mon)
            return;
        const auto it = m_text.find(key(mon));
        if (it == m_text.end() || !it->second)
            return;
        const float s = mon->m_scale;
        CBox        b = box();
        if (b.w < 2 * m_s.pad)
            return;
        b.translate(-mon->m_position).scale(s).round();
        const bool material = g_look == "material", dark = g_look == "dark";
        CHyprColor bg{0.13, 0.13, 0.15, 0.62}, ink;
        if (material)
            controlsColors(bg, ink);
        else if (!dark)
            bg = CHyprColor{0.97, 0.97, 0.98, 0.7};
        if (m_empty) {
            const float t = std::chrono::duration<float, std::milli>(std::chrono::steady_clock::now() - m_born).count() / 140.f;
            if (t < 1)
                damageEntire(); // (coming in)
            a *= std::clamp(t, 0.f, 1.f);
        }
        bg.a *= a;
        const int round = (int)(b.h / 2);
        // (the rim: a hair larger, under it)
        if (!material) {
            CBox rim = b.copy().expand(std::max(1.f, std::round(s * 0.5f)));
            g_pHyprOpenGL->renderRect(TG_C_ rim, dark ? CHyprColor{1, 1, 1, 0.16f * a} : CHyprColor{0, 0, 0, 0.1f * a}, {.round = (int)(rim.h / 2), .roundingPower = 2.f});
        }
        g_pHyprOpenGL->renderRect(TG_C_ b, bg, {.round = round, .roundingPower = 2.f, .blur = blur, .blurA = a});
        const auto& t = it->second;
        CBox        at{b.x + (b.w - t->m_size.x) / 2, b.y + (b.h - t->m_size.y) / 2, t->m_size.x, t->m_size.y};
        g_pHyprOpenGL->renderTexture(TG_C_ t, at.round(), {.a = m_empty ? a * 0.75f : a});
    }

    // Is the tag what's under the pointer?
    bool under(const Vector2D& p) {
        auto w = m_window.lock();
        if (!w || !here(w))
            return false;
        const CBox b = box();
        return b.w >= 2 * m_s.pad && b.containsPoint(p) && clear(w, p);
    }
    static double leftOf(const PHLWINDOW& w) { return std::max(kLeft, tgRounding(w)); }

    // On screen, and not the whole of it
    static bool here(const PHLWINDOW& w) {
        return tgMapped(w) && !w->isHidden() && w->m_workspace && tgShown(w->m_workspace) && !Fullscreen::controller()->isFullscreen(w, Fullscreen::FSMODE_FULLSCREEN);
    }

    // Is a point just outside a window its own? Over a gap, or a window it
    // lies on, but not one that lies on it, nor a neighbour's inside
    static bool clear(const PHLWINDOW& w, const Vector2D& p) {
        Desktop::CViewHitTester hit{*Desktop::viewState()};
        auto                    at = hit.windowAt(p, Desktop::View::RESERVED_EXTENTS | Desktop::View::INPUT_EXTENTS | Desktop::View::ALLOW_FLOATING);
        if (at == w)
            return true;
        // (over it, inside its own edges: that window is on top)
        if (at && w->getWindowMainSurfaceBox().containsPoint(p))
            return false;
        if (!at)
            return true;
        if (at->m_workspace != w->m_workspace || Fullscreen::controller()->isFullscreen(at))
            return false;
        if (!TG_FLOATING(w))
            return !TG_FLOATING(at) && !at->getWindowMainSurfaceBox().containsPoint(p);
        if (!TG_FLOATING(at))
            return true;
        // (two floating windows: the later one is drawn over the other)
        for (auto& c : Desktop::windowState()->windows()) {
            if (c == at)
                return true;
            if (c == w)
                return false;
        }
        return false;
    }

  private:
    PHLWINDOWREF                 m_window;
    std::string                  m_name;
    STagSize                     m_s;
    std::chrono::steady_clock::time_point m_born = std::chrono::steady_clock::now();
    std::map<int, SP<ITexture>>  m_text; // by the display's scale
    float                        m_textW = 0;

    CBox passBox(PHLMONITOR mon) { return box().translate(-mon->m_position).expand(3); }

    static int key(PHLMONITOR mon) { return (int)std::round(mon->m_scale * 100); }

    // Shown here, its words drawn at this display's scale (once each)
    bool ready(PHLMONITOR mon) {
        auto w = m_window.lock();
        if (!mon || m_name.empty() || !w || !tgMapped(w) || Fullscreen::controller()->isFullscreen(w, Fullscreen::FSMODE_FULLSCREEN))
            return false;
        auto& t = m_text[key(mon)];
        if (!t) {
            CHyprColor bg, ink = g_look == "light" ? CHyprColor{0.1, 0.1, 0.11, 1} : CHyprColor{1, 1, 1, 1};
            if (g_look == "material")
                controlsColors(bg, ink);
            const float s = mon->m_scale;
            t             = g_pHyprRenderer->renderText(m_name, ink, std::max(6, (int)std::round(m_s.pt * s)), false, g_font, (int)(m_s.maxText * s), 600);
            if (!t)
                return false;
            m_textW = t->m_size.x / s;
        }
        return true;
    }
};

std::vector<UP<IPassElement>> CTagPass::draw(TG_CTX) {
    // (closed between being queued and drawn)
    if (std::ranges::find(g_tags, m_deco) != g_tags.end())
        m_deco->renderPass(TG_C_ m_a, m_blur);
    return {};
}
static CTesseraTag* tagOf(const PHLWINDOW& w) {
    for (auto* t : g_tags)
        if (t->window() == w)
            return t;
    return nullptr;
}

// May a click there be a tag's or a border's: not on the lock, not with a menu
// of an app's open (the click closes it), not under the bar or a panel
static bool clickable(const Vector2D& p) {
    if (g_pSessionLockManager->isSessionLocked() || g_pSeatManager->m_seatGrab)
        return false;
    auto mon = Desktop::focusState()->monitor();
    if (!mon)
        return false;
    Desktop::CViewHitTester hit{*Desktop::viewState()};
    PHLLS                   ls;
    Vector2D                local;
    for (auto layer : {ZWLR_LAYER_SHELL_V1_LAYER_TOP, ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY}) {
        hit.layerSurfaceAt(p, &mon->m_layerSurfaceLayers[layer], &local, &ls);
        if (ls)
            return false;
    }
    return true;
}

static CTesseraTag* tagAt(const Vector2D& p) {
    CTesseraTag* found = nullptr;
    for (auto* t : g_tags)
        if (t->under(p))
            found = t;
    return found && clickable(p) ? found : nullptr;
}

// The window whose top border (and down its left side a little, by the
// corner) is under the pointer:
// outside the app always, or where its corner is cut round
// (`in`: or this far inside it)
static bool hasTabs(const PHLWINDOW& w) { return g_pDecorationPositioner->getWindowDecorationReserved(w).topLeft.y > 6; }
static PHLWINDOW edgeAt(const Vector2D& p, float in = 0) {
    PHLWINDOW found;
    for (auto& w : Desktop::windowState()->windows()) {
        if (!tgMapped(w))
            continue;
        const CBox b = w->getWindowMainSurfaceBox();
        if (p.x < b.x - kEdge || p.x >= b.x + b.w || p.y >= b.y + std::min<double>(kEdgeY, b.h))
            continue;
        if (p.y < b.y - kEdge || (p.x >= b.x + in && p.y >= b.y + in && !tgCutCorner(w, p)) || !CTesseraTag::here(w) || tgNoBorders(w))
            continue;
        // (a group's tabs aren't the border)
        if (p.y < b.y - 2 && hasTabs(w))
            continue;
        if (CTesseraTag::clear(w, p))
            found = w;
    }
    return found && clickable(p) ? found : nullptr;
}

static void dropTag(CTesseraTag* t) {
    t->damageEntire();
    HyprlandAPI::removeWindowDecoration(g_tagHandle, t);
}
static void addTag(const PHLWINDOW& w, const std::string& name, int size, bool empty = false) {
#if TG_057
    HyprlandAPI::addWindowDecoration(g_tagHandle, w, makeShared<CTesseraTag>(w, name, size, empty));
#else
    HyprlandAPI::addWindowDecoration(g_tagHandle, w, makeUnique<CTesseraTag>(w, name, size, empty));
#endif
}

// The empty tag, by the pointer: which window's it's to be (none: gone), a
// moment from now, so crossing a border shows none
static SP<CEventLoopTimer> g_hoverTimer;
static PHLWINDOWREF        g_hoverFor;
static int                 g_held = 0; // buttons down: a drag shows none
static CHyprSignalListener g_tagMove;

static CTesseraTag* emptyTag() {
    for (auto* t : g_tags)
        if (t->m_empty)
            return t;
    return nullptr;
}
static void hoverTo(const PHLWINDOW& w) {
    if (!g_hoverTimer || g_hoverFor.lock() == w)
        return;
    g_hoverFor = w;
    g_hoverTimer->updateTimeout(std::chrono::milliseconds(w ? kShowMs : kHideMs));
}
static void hoverNow() {
    auto  w = g_hoverFor.lock();
    auto* t = emptyTag();
    if (t && t->window() == w)
        return;
    if (t)
        dropTag(t);
    if (w && CTesseraTag::here(w) && !tagOf(w) && g_held == 0)
        addTag(w, kEmpty, 0, true);
}
static void onTagMove() {
    if (!g_names || g_held > 0)
        return;
    const auto p = g_pInputManager->getMouseCoordsInternal();
    if (auto* t = emptyTag(); t && t->under(p) && clickable(p)) {
        hoverTo(t->window());
        return;
    }
    auto w = edgeAt(p, kEdgeIn);
    if (w) {
        auto* t = tagOf(w);
        if (t && !t->m_empty)
            w = nullptr; // (it has one)
    }
    hoverTo(w);
}

// The shell is told: typed (`edit`), or its menu
static void tellClick(const PHLWINDOW& w, bool left, const Vector2D& p) {
    auto* t = tagOf(w);
    CBox b = t ? t->box() : CBox{};
    if (b.w <= 0) {
        // (no tag, or none drawn: where one would be)
        const CBox  at = w->getWindowMainSurfaceBox();
        const auto& s  = kSizes[t ? t->m_size : 0];
        b              = {at.x + CTesseraTag::leftOf(w), at.y - s.h / 2, 0, s.h};
    }
    // (no name yet: it's typed at once)
    tgPostEvent("tessera-tag", std::format("{},0x{:x},{:.1f},{:.1f},{:.1f},{:.1f},{:.1f},{:.1f}", left || !t || t->m_empty ? "edit" : "menu", (uintptr_t)w.get(), b.x, b.y, b.w, b.h, p.x, p.y));
}

// One listener for all the tags; it's let go before this code is (tagsExit)
static void onTagButton(IPointer::SButtonEvent e, Event::SCallbackInfo& info) {
    using clock = std::chrono::steady_clock;
    static uint32_t          swallowed = 0; // the button whose release is ours too
    static PHLWINDOWREF      last;
    static clock::time_point lastAt;
    static Vector2D          lastPos;
    // (pressed on the border, or the empty tag over it: dragged, it sizes the window
    // as the border does; let go where it was, it names it)
    static PHLWINDOWREF      pressed;
    g_held = std::max(0, g_held + (e.state == WL_POINTER_BUTTON_STATE_PRESSED ? 1 : -1));
    if (e.state != WL_POINTER_BUTTON_STATE_PRESSED) {
        if (swallowed && e.button == swallowed) {
            swallowed      = 0;
            info.cancelled = true;
        }
        auto w = pressed.lock();
        pressed.reset();
        const auto p = g_pInputManager->getMouseCoordsInternal();
        if (w && e.button == 272 && p.distance(lastPos) < 4 && clock::now() - lastAt < std::chrono::milliseconds(500) && tgMapped(w))
            tellClick(w, true, p);
        return;
    }
    pressed.reset();
    const bool left = e.button == 272, right = e.button == 273;
    // (Super and a drag moves or sizes the window)
    if ((g_tags.empty() && !(g_names && right)) || (!left && !right) || tgSuper()) {
        last.reset();
        return;
    }
    const auto p = g_pInputManager->getMouseCoordsInternal();
    auto*      t = tagAt(p);
    auto       w = t ? t->window() : right && g_names ? edgeAt(p) : nullptr;
    hoverTo(nullptr);
    if (!w) {
        last.reset();
        // (its border, anywhere along it, while its empty tag shows)
        if (auto* shown = left ? emptyTag() : nullptr; shown && shown->window() && edgeAt(p) == shown->window()) {
            pressed = shown->window();
            lastAt  = clock::now();
            lastPos = p;
        }
        return;
    }
    if (left && !t->m_empty) {
        const auto now    = clock::now();
        const bool second = last.lock() == w && now - lastAt < std::chrono::milliseconds(kDoubleMs) && p.distance(lastPos) < kDoublePx;
        if (!second) {
            last    = w;
            lastAt  = now;
            lastPos = p;
            return; // the window's
        }
    }
    last.reset();
    if (left && t->m_empty && p.y < w->getWindowMainSurfaceBox().y && !hasTabs(w)) {
        pressed = w;
        lastAt  = clock::now();
        lastPos = p;
        return; // the border's
    }
    swallowed      = e.button;
    info.cancelled = true;
    tellClick(w, left, p);
}

void tagsInit(HANDLE handle) {
    g_tagHandle = handle;
    g_sweep     = makeShared<CEventLoopTimer>(std::nullopt, [](SP<CEventLoopTimer>, void*) {
        for (auto* t : std::vector<CTesseraTag*>(g_tags))
            if (t->m_stale)
                dropTag(t);
    }, nullptr);
    g_pEventLoopManager->addTimer(g_sweep);
    g_hoverTimer = makeShared<CEventLoopTimer>(std::nullopt, [](SP<CEventLoopTimer>, void*) { hoverNow(); }, nullptr);
    g_pEventLoopManager->addTimer(g_hoverTimer);
    g_tagMove = Event::bus()->m_events.input.mouse.move.listen([](Vector2D, Event::SCallbackInfo&) { onTagMove(); });
    g_tagButton = Event::bus()->m_events.input.mouse.button.listen([](IPointer::SButtonEvent e, Event::SCallbackInfo& info) { onTagButton(e, info); });
}

// On unload: ours go now, while this code is still loaded (as controlsExit)
void tagsExit() {
    g_tagButton.reset();
    g_tagMove.reset();
    for (auto* t : {&g_sweep, &g_hoverTimer})
        if (*t) {
            g_pEventLoopManager->removeTimer(*t);
            t->reset();
        }
#if TG_057
    g_pHyprRenderer->context().m_pass.removeAllOfType("CTesseraTagPass");
#else
    g_pHyprRenderer->m_renderPass.removeAllOfType("CTesseraTagPass");
#endif
    for (auto& w : Desktop::windowState()->windows()) {
#if TG_057
        std::vector<IHyprWindowDecoration*> ours;
        for (auto& d : w->presentation().decorations())
            if (d && d->getDisplayName() == "TesseraTag")
                ours.push_back(d.get());
        for (auto* d : ours)
            w->presentation().removeDecoration(d);
#else
        auto& decos = w->m_windowDecorations;
        for (auto& d : decos)
            if (d && d->getDisplayName() == "TesseraTag")
                g_pDecorationPositioner->uncacheDecoration(d.get());
        std::erase_if(decos, [](const auto& d) { return d && d->getDisplayName() == "TesseraTag"; });
#endif
    }
    g_tags.clear();
    g_sizes.clear();
}

// The windows with a name you gave them, for their tabs (early.cpp)
std::vector<std::pair<PHLWINDOW, std::string>> namedWindows() {
    std::vector<std::pair<PHLWINDOW, std::string>> out;
    for (auto* t : g_tags)
        if (auto w = t->window(); w && !t->m_empty)
            out.emplace_back(w, t->name());
    return out;
}

std::string tagsCommand(const std::string& look, const std::string& font) {
    if (look != "dark" && look != "light" && look != "material")
        return "error: tags dark|light|material [<font>]";
    const bool other = g_look != look || g_font != font || look == "material"; // (Material's colours follow the wallpaper)
    g_look           = look;
    g_font           = font;
    g_names          = true;
    g_sizes.clear();
    // (kept meanwhile: they'd blink)
    for (auto* t : g_tags) {
        t->m_stale = !t->m_empty;
        if (other)
            t->restyle();
    }
    if (g_sweep && !g_tags.empty())
        g_sweep->updateTimeout(std::chrono::milliseconds(600));
    return "ok";
}

std::string tagCommand(const std::string& address, const std::string& name) {
    PHLWINDOW w;
    for (auto& c : Desktop::windowState()->windows())
        if (tgMapped(c) && std::format("0x{:x}", (uintptr_t)c.get()) == address)
            w = c;
    if (!w)
        return "error: no such window";
    auto*      t    = tagOf(w);
    const auto it   = g_sizes.find(address);
    const int  size = it == g_sizes.end() ? 0 : it->second;
    if (t && (name.empty() || t->m_empty)) {
        dropTag(t);
        t = nullptr;
    }
    if (name.empty())
        return "ok";
    if (t) {
        t->m_stale = false;
        t->resize(size);
        t->rename(name);
    } else
        addTag(w, name, size);
    g_pHyprRenderer->damageWindow(w);
    return "ok";
}

std::string tagSizeCommand(const std::string& address, const std::string& size) {
    const int i = size == "small" ? 0 : size == "medium" ? 1 : size == "large" ? 2 : -1;
    if (i < 0 || !address.starts_with("0x"))
        return "error: tag-size <0xaddress> small|medium|large";
    g_sizes[address] = i;
    return "ok";
}

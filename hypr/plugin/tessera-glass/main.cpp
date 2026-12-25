// SPDX-License-Identifier: GPL-3.0-or-later
// tessera-glass: Tessera's glass, drawn by Hyprland itself.
//
// The shell tells the plugin where its glass shapes are (per monitor and
// layer namespace) with `hyprctl tessera-glass ...`. When Hyprland draws one of
// those layers with blur, this plugin first paints the glass: it copies what's
// already on screen behind the shape and runs a refraction shader over it
// (lensing rim, optional thick "depth" lens, frost: its own blur of that copy,
// dispersion, tint, specular rim), then lets Hyprland draw the layer's own
// content on top. Nothing is drawn unless Hyprland redraws that area, so
// static glass costs nothing and glass over video updates live.
//
// hyprctl tessera-glass set <monitor> <namespace> <n> [<16 floats per shape>...]
// hyprctl tessera-glass clear [<monitor> <namespace>]
// hyprctl tessera-glass ping            -> "tessera-glass 6 shadow blur turned [nohook:<why>]" (2: gloss; 3: pointer boundaries;
//                                       4: pointer-follow, input-age; 5: glass fades
//                                       with its layer; 6: its own blur; "shadow": a shape
//                                       may carry a drop shadow, two more numbers; "blur":
//                                       frost is a blur in px, not a 0..1 crossfade;
//                                       "turned": draws on rotated/flipped outputs too)
// hyprctl tessera-glass pointer-follow <0|1> (hover focus: windows brought forward take the pointer)
// hyprctl tessera-glass input-age       -> ms since the last key or button press
// hyprctl tessera-glass pointer-policy <0..2> <corner px>
// hyprctl tessera-glass pointer-confine <monitor|-> (1.5-second lease)
// hyprctl tessera-glass controls on|off [dark|light]   (see controls.cpp)
// hyprctl tessera-glass tags <look> [<font>], tag <0xaddress> [<name>]   (see tags.cpp)
// hyprctl tessera-glass window-frost <0..1>  (accepted, unused: frost is one blur everywhere)
// (and, on its own, trackpad long presses: hold.cpp)
//
// Shape floats (layer-local logical px): x y w h radius mode refraction depth
// bevel frost(blur px) chroma rim tintR tintG tintB tintA saturation opacity
// [gloss] (mode 0 liquid, 1 frosted, 2 solid; tint straight alpha; gloss 0..1
// scales the 3D lighting: 1 glass, ~0 frost (an even thin border), optional
// so shells that send 18 numbers still work) [shadow margin] (optional, both
// or neither: the soft drop shadow Glass.qml draws round plugin glass, outside
// the shape only; its strength 0..1 and how far it reaches in px, 0: none;
// the QML shell draws its own and never sends them). See kFloats.

#define WLR_USE_UNSTABLE
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/render/OpenGL.hpp>
#include <hyprland/src/render/Renderer.hpp>
#include <hyprland/src/render/gl/GLFramebuffer.hpp>
#include <hyprland/src/desktop/view/LayerSurface.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <hyprland/src/state/MonitorState.hpp>
#include <hyprland/src/desktop/state/WindowState.hpp>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/layout/LayoutManager.hpp>
#include <hyprland/src/desktop/view/Group.hpp>
#include "compat.hpp"
#include <hyprland/src/managers/input/InputManager.hpp>
#include <hyprland/src/devices/IPointer.hpp>
#include <format>
#include <GLES3/gl32.h>
#include <map>
#include <chrono>
#include <fstream>
#include <mutex>
#include <sstream>
#include <string>
#include <vector>
#include <unistd.h>

using namespace Render;
using namespace Render::GL;

void        pointerInit(HANDLE);
void        pointerExit();
bool        pointerReady();
const std::string& pointerProblem();
std::string pointerCommand(const std::string&, std::istringstream&);
void        controlsInit(HANDLE);
void        controlsExit();
void        tagsInit(HANDLE);
void        tagsExit();
std::string tagsCommand(const std::string& look, const std::string& font);
std::string tagCommand(const std::string& address, const std::string& name);
std::string tagSizeCommand(const std::string& address, const std::string& size);
void        holdInit();
void        holdExit();
void        minimizeInit();
void        minimizeExit();
void        travelInit(); // (the bar goes with its space: travel.cpp)
void        travelExit();
void        earlyInit(HANDLE); // (Search's first letters, names on tabs: early.cpp)
void        earlyExit();
std::string earlyStats();
std::string controlsCommand(const std::string& state, const std::string& theme);
std::string controlsStyleCommand(const std::string& style, const std::string& bg, const std::string& ink);

static HANDLE        g_handle = nullptr;
static CFunctionHook* g_hook  = nullptr;
#if TG_057
using SCtlCommand = IPC::Socket1::SCommand;
#else
using SCtlCommand = SHyprCtlCommand;
#endif
static SP<SCtlCommand> g_cmd;

constexpr int kFloats = 21; // the 19th (gloss) is optional, and the last two (shadow, margin)
constexpr int kBase   = 19; // (a shape without a shadow)
struct SShape {
    float         v[kFloats];
};

// `window-frost` (older shells send it): accepted, no longer used; frost is
// one blur everywhere
static float g_windowFrost = 0.f;

// key: monitor + "\n" + namespace
static std::map<std::string, std::vector<SShape>> g_shapes;

// ── GL resources ────────────────────────────────────────────────────────────
static GLuint g_prog = 0, g_vao = 0, g_copyFB = 0, g_copyTex = 0;
static GLuint g_blurFB[2] = {0, 0}, g_blurTex[2] = {0, 0};
// One copy target per framebuffer size, so monitors of different resolution
// don't reallocate it every frame (at most a few kept)
struct SCopyTarget {
    GLuint fb = 0, tex = 0;
    // the frost's two half-size passes
    GLuint blurFB[2] = {0, 0}, blurTex[2] = {0, 0};
    unsigned long used = 0; // (g_copyUses when last needed)
};
static std::map<std::pair<int, int>, SCopyTarget> g_copyTargets;
static unsigned long g_copyUses = 0;
static GLuint g_shadowProg = 0;
static GLint  us_rect, us_radius, us_margin, us_strength, us_view;
static GLint  u_sharp, u_blurred, u_fbSize, u_rect, u_copyRect, u_radius, u_mode, u_refraction, u_depth, u_bevel, u_frost, u_chroma, u_rim, u_tint, u_saturation,
    u_opacity, u_solid, u_hasBlur, u_gloss, u_view;

static const char* kVert = R"(#version 300 es
precision highp float;
const vec2 pos[3] = vec2[3](vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
void main() { gl_Position = vec4(pos[gl_VertexID], 0.0, 1.0); }
)";

// Coordinates are framebuffer pixels (gl_FragCoord), so both the copy of the
// screen and Hyprland's blurred background line up without a projection.
static const char* kFrag = R"(#version 300 es
precision highp float;
uniform sampler2D sharp;     // copy of the screen behind (full FB size)
uniform sampler2D blurred;   // the plugin's blur of `sharp` (half size, same frame)
uniform vec2  fbSize;
uniform vec4  rect;          // glass rect: x, y, w, h (FB pixels, top-down rows)
uniform vec4  copyRect;      // area of `sharp` that holds valid pixels
uniform float radius, mode, refraction, depth, bevel, frost, chroma, rim, saturation, opacity, hasBlur, gloss;
uniform vec4  tint, solidColor;
uniform mat2  view;          // FB offsets to the screen as seen (a rotated or flipped output)
out vec4 fragColor;

float sdRoundBox(vec2 p, vec2 b, float r) {
    // Continuous (squircle) corners, like iOS and macOS: the corner is a
    // superellipse (n = 4) reaching a little further along the sides than a
    // circular arc of the same radius, so the curve eases in instead of
    // starting abruptly. Near-pills blend back to circular ends (n -> 2), so
    // capsules and circles stay round. Same function in shell/glass/glass.frag
    // and the tessera-glass plugin, so both draw the same shape.
    float hm = min(b.x, b.y);
    float k = smoothstep(0.65, 1.0, clamp(r / max(hm, 1e-3), 0.0, 1.0));
    float n = mix(4.0, 2.0, k);
    float re = min(r * mix(1.28, 1.0, k), hm);
    vec2 q = abs(p) - b + re;
    vec2 m = max(q, 0.0);
    float l = pow(pow(m.x, n) + pow(m.y, n), 1.0 / n);
    return l + min(max(q.x, q.y), 0.0) - re;
}

vec3 sampleSharp(vec2 px) {
    px = clamp(px, copyRect.xy + 0.5, copyRect.xy + copyRect.zw - 0.5);
    return texture(sharp, px / fbSize).rgb;
}
// the picture behind: blurred (a half-size texture over the same frame) when
// the glass frosts, else sharp
vec3 samplePic(vec2 px) {
    if (hasBlur < 0.5)
        return sampleSharp(px);
    px = clamp(px, copyRect.xy + 1.0, copyRect.xy + copyRect.zw - 1.0);
    return texture(blurred, px / fbSize).rgb;
}

void main() {
    vec2 px = gl_FragCoord.xy;
    vec2 c = rect.xy + rect.zw * 0.5;
    // the shape and its light as seen on the screen: on a rotated output the
    // FB is turned under it (`view` is the identity on a normal one)
    vec2 hb = abs(view * (rect.zw * 0.5));
    float r = min(radius, min(hb.x, hb.y));
    vec2 p = view * (px - c);
    float d = sdRoundBox(p, hb, r);
    float cov = clamp(0.5 - d, 0.0, 1.0); // antialiased edge
    if (cov <= 0.0)
        discard;

    // Outward normal from the distance field
    vec2 e = vec2(0.75, 0.0);
    vec2 n = vec2(sdRoundBox(p + e.xy, hb, r) - sdRoundBox(p - e.xy, hb, r), sdRoundBox(p + e.yx, hb, r) - sdRoundBox(p - e.yx, hb, r));
    n = length(n) > 1e-4 ? normalize(n) : vec2(0.0);
    vec2 nf = transpose(view) * n; // the normal in FB pixels, for sampling
    float inside = -d;

    vec3 col;
    float t = clamp(inside / max(bevel, 1.0), 0.0, 1.0);
    float rimBend = (1.0 - t) * (1.0 - t); // strongest right at the edge

    if (mode < 1.5) {
        // Lens: the rim samples from just outside the shape (light folds in);
        // depth adds a thick-lens magnification towards the centre
        vec2 sp = px + nf * refraction * rimBend;
        sp += (c - px) * depth * 0.14 * (1.0 - rimBend * 0.6);
        // One picture: what's behind, blurred `frost` px (the plugin's own
        // blur of its copy), bent by the lens; no blurred and sharp copies
        // crossfaded (that showed text behind as a ghost, and the band a
        // squeezed sharp copy of what lies just outside)
        if (chroma > 0.0) {
            vec2 off = nf * refraction * rimBend * chroma * 0.4;
            col = vec3(samplePic(sp + off).r, samplePic(sp).g, samplePic(sp - off).b);
        } else {
            col = samplePic(sp);
        }
        float l = dot(col, vec3(0.2126, 0.7152, 0.0722));
        col = mix(vec3(l), col, saturation);
        col = mix(col, tint.rgb, tint.a);
    } else {
        col = solidColor.rgb;
    }

    // Light from the top left (rows count down from the top). `rim` scales
    // all of it, so the material presets fade it out toward solid.
    vec2  L = normalize(vec2(-0.55, -0.83));
    float facing = dot(n, L);
    float line = 1.0 - smoothstep(0.0, 1.2 + bevel * 0.05, inside);        // hairline edge
    float band = 1.0 - smoothstep(0.0, max(bevel * 0.22, 2.0), inside);    // thin highlight band at the edge
    float key  = pow(max(facing, 0.0), 10.0);                              // narrow specular where the light hits
    float back = pow(max(-facing, 0.0), 8.0) * 0.25;                       // light passing through, opposite edge
    // Edge: an even hairline when frosted, lit from one side when glassy
    float lineLit = mix(0.45, 0.2 + 0.6 * max(facing, 0.0), gloss);
    col += rim * line * lineLit;
    // The 3D part fades with gloss: specular, transmitted glint, inner glow
    col += rim * gloss * band * (key * 0.55 + back);
    col += rim * gloss * 0.08 * (1.0 - t) * max(facing, 0.0);
    // Sheen across the top, as if the surface catches the sky
    float yIn = clamp((p.y + hb.y) / max(hb.y * 2.0, 1.0), 0.0, 1.0);
    col += rim * gloss * 0.04 * pow(1.0 - yIn, 4.0);
    // Inner shadow along the bottom edge gives it thickness
    col *= 1.0 - rim * gloss * 0.12 * band * max(n.y, 0.0) * (1.0 - key);
    // Thick lens: a soft bulge highlight above and left of centre
    if (depth > 0.0) {
        vec2 q = (p + hb * 0.35) / max(min(hb.x, hb.y), 1.0);
        col += rim * gloss * depth * 0.12 * exp(-dot(q, q) * 4.0);
    }

    float a = cov * opacity;
    fragColor = vec4(clamp(col, 0.0, 1.0) * a, a);
}
)";

// The drop shadow round a shape, outside it only (Glass.qml's mode 3, what
// the QML shell draws itself round plugin glass): it falls off over `margin`,
// a little below the shape. Nothing inside the shape, so see-through glass
// isn't darkened. Premultiplied black.
static const char* kShadowFrag = R"(#version 300 es
precision highp float;
uniform vec4  rect;
uniform float radius, margin, strength;
uniform mat2  view;
out vec4 fragColor;

float sdRoundBox(vec2 p, vec2 b, float r) {
    float hm = min(b.x, b.y);
    float k = smoothstep(0.65, 1.0, clamp(r / max(hm, 1e-3), 0.0, 1.0));
    float n = mix(4.0, 2.0, k);
    float re = min(r * mix(1.28, 1.0, k), hm);
    vec2 q = abs(p) - b + re;
    vec2 m = max(q, 0.0);
    float l = pow(pow(m.x, n) + pow(m.y, n), 1.0 / n);
    return l + min(max(q.x, q.y), 0.0) - re;
}

void main() {
    vec2 px = gl_FragCoord.xy;
    vec2 hb = abs(view * (rect.zw * 0.5));
    vec2 p = view * (px - (rect.xy + rect.zw * 0.5));
    float r = min(radius, min(hb.x, hb.y));
    float cov = clamp(0.5 - sdRoundBox(p, hb, r), 0.0, 1.0);
    float sd = sdRoundBox(p - vec2(0.0, margin * 0.2), hb, r);
    float fall = 1.0 - smoothstep(-margin * 0.5, margin * 0.8, sd);
    float a = strength * fall * fall * fall * (1.0 - cov);
    if (a <= 0.0005)
        discard;
    fragColor = vec4(0.0, 0.0, 0.0, a);
}
)";

// The frost: a separable gaussian of the copy, into half-size textures.
// Pass 1 (horizontal) reads the full-size copy, pass 2 (vertical) the first
// pass. `sigma` and the taps are in the source's pixels; reads stay inside
// `area` (the copy's valid pixels, source pixels).
static const char* kBlurFrag = R"(#version 300 es
precision highp float;
uniform sampler2D src;
uniform vec2  srcSize, dstSize, dir;
uniform vec4  area;
uniform float sigma;
out vec4 fragColor;
void main() {
    vec2 p = gl_FragCoord.xy / dstSize * srcSize; // this texel's centre, in source pixels
    float st = sigma * 3.0 / 12.0;
    vec3 acc = vec3(0.0);
    float ws = 0.0;
    for (int i = -12; i <= 12; i++) {
        float x = float(i) * st;
        float w = exp(-0.5 * x * x / (sigma * sigma));
        vec2 q = clamp(p + dir * x, area.xy + 0.5, area.xy + area.zw - 0.5);
        acc += texture(src, q / srcSize).rgb * w;
        ws += w;
    }
    fragColor = vec4(acc / ws, 1.0);
}
)";
static GLuint g_blurProg = 0;
static GLint  ub_src, ub_srcSize, ub_dstSize, ub_dir, ub_area, ub_sigma;

static GLuint compile(GLenum type, const char* src) {
    GLuint s = glCreateShader(type);
    glShaderSource(s, 1, &src, nullptr);
    glCompileShader(s);
    GLint ok = 0;
    glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        char log[1024];
        glGetShaderInfoLog(s, sizeof log, nullptr, log);
        HyprlandAPI::addNotification(g_handle, std::string("[tessera-glass] shader error: ") + log, CHyprColor{1, 0.3, 0.3, 1}, 8000);
        glDeleteShader(s);
        return 0;
    }
    return s;
}

static bool ensureProgram() {
    if (g_prog)
        return true;
    GLuint vs = compile(GL_VERTEX_SHADER, kVert), fs = compile(GL_FRAGMENT_SHADER, kFrag);
    if (!vs || !fs)
        return false;
    g_prog = glCreateProgram();
    glAttachShader(g_prog, vs);
    glAttachShader(g_prog, fs);
    glLinkProgram(g_prog);
    glDeleteShader(vs);
    glDeleteShader(fs);
    GLint ok = 0;
    glGetProgramiv(g_prog, GL_LINK_STATUS, &ok);
    if (!ok) {
        glDeleteProgram(g_prog);
        g_prog = 0;
        return false;
    }
#define U(name) u_##name = glGetUniformLocation(g_prog, #name)
    U(sharp);
    U(blurred);
    U(fbSize);
    U(rect);
    U(copyRect);
    U(radius);
    U(mode);
    U(refraction);
    U(depth);
    U(bevel);
    U(frost);
    U(chroma);
    U(rim);
    U(tint);
    U(saturation);
    U(opacity);
    u_solid = glGetUniformLocation(g_prog, "solidColor");
    u_view  = glGetUniformLocation(g_prog, "view");
    U(hasBlur);
    U(gloss);
#undef U
    glGenVertexArrays(1, &g_vao);
    // (the shadow's own small program; without it the glass still draws)
    GLuint vs2 = compile(GL_VERTEX_SHADER, kVert), fs2 = compile(GL_FRAGMENT_SHADER, kShadowFrag);
    if (vs2 && fs2) {
        g_shadowProg = glCreateProgram();
        glAttachShader(g_shadowProg, vs2);
        glAttachShader(g_shadowProg, fs2);
        glLinkProgram(g_shadowProg);
        glGetProgramiv(g_shadowProg, GL_LINK_STATUS, &ok);
        if (!ok) {
            glDeleteProgram(g_shadowProg);
            g_shadowProg = 0;
        } else {
            us_rect     = glGetUniformLocation(g_shadowProg, "rect");
            us_radius   = glGetUniformLocation(g_shadowProg, "radius");
            us_margin   = glGetUniformLocation(g_shadowProg, "margin");
            us_strength = glGetUniformLocation(g_shadowProg, "strength");
            us_view     = glGetUniformLocation(g_shadowProg, "view");
        }
    }
    if (vs2)
        glDeleteShader(vs2);
    if (fs2)
        glDeleteShader(fs2);
    // (the frost's blur; without it the glass is clear)
    GLuint vs3 = compile(GL_VERTEX_SHADER, kVert), fs3 = compile(GL_FRAGMENT_SHADER, kBlurFrag);
    if (vs3 && fs3) {
        g_blurProg = glCreateProgram();
        glAttachShader(g_blurProg, vs3);
        glAttachShader(g_blurProg, fs3);
        glLinkProgram(g_blurProg);
        glGetProgramiv(g_blurProg, GL_LINK_STATUS, &ok);
        if (!ok) {
            glDeleteProgram(g_blurProg);
            g_blurProg = 0;
        } else {
            ub_src     = glGetUniformLocation(g_blurProg, "src");
            ub_srcSize = glGetUniformLocation(g_blurProg, "srcSize");
            ub_dstSize = glGetUniformLocation(g_blurProg, "dstSize");
            ub_dir     = glGetUniformLocation(g_blurProg, "dir");
            ub_area    = glGetUniformLocation(g_blurProg, "area");
            ub_sigma   = glGetUniformLocation(g_blurProg, "sigma");
        }
    }
    if (vs3)
        glDeleteShader(vs3);
    if (fs3)
        glDeleteShader(fs3);
    return true;
}

static void ensureCopyTarget(int w, int h) {
    auto it = g_copyTargets.find({w, h});
    if (it == g_copyTargets.end()) {
        if (g_copyTargets.size() >= 6) { // drop the one needed longest ago
            auto old = g_copyTargets.begin();
            for (auto c = g_copyTargets.begin(); c != g_copyTargets.end(); ++c)
                if (c->second.used < old->second.used)
                    old = c;
            glDeleteFramebuffers(1, &old->second.fb);
            glDeleteTextures(1, &old->second.tex);
            glDeleteFramebuffers(2, old->second.blurFB);
            glDeleteTextures(2, old->second.blurTex);
            g_copyTargets.erase(old);
        }
        SCopyTarget t;
        glGenTextures(1, &t.tex);
        glGenFramebuffers(1, &t.fb);
        glBindTexture(GL_TEXTURE_2D, t.tex);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, nullptr);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        glBindFramebuffer(GL_FRAMEBUFFER, t.fb);
        glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, t.tex, 0);
        glGenTextures(2, t.blurTex);
        glGenFramebuffers(2, t.blurFB);
        for (int i = 0; i < 2; i++) {
            glBindTexture(GL_TEXTURE_2D, t.blurTex[i]);
            glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, (w + 1) / 2, (h + 1) / 2, 0, GL_RGBA, GL_UNSIGNED_BYTE, nullptr);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            glBindFramebuffer(GL_FRAMEBUFFER, t.blurFB[i]);
            glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, t.blurTex[i], 0);
        }
        it = g_copyTargets.emplace(std::make_pair(w, h), t).first;
    }
    it->second.used = ++g_copyUses;
    g_copyFB     = it->second.fb;
    g_copyTex    = it->second.tex;
    g_blurFB[0]  = it->second.blurFB[0];
    g_blurFB[1]  = it->second.blurFB[1];
    g_blurTex[0] = it->second.blurTex[0];
    g_blurTex[1] = it->second.blurTex[1];
}

// Saves and restores the GL state we touch, so Hyprland's own state caches
// (current program, caps, viewport) stay true.
struct SGLState {
    GLint prog, vao, activeTex, tex0, tex1, drawFB, readFB, viewport[4], scissorBox[4], blendSrcRGB, blendDstRGB, blendSrcA, blendDstA;
    GLboolean blend, scissor, stencil;
    void save() {
        glGetIntegerv(GL_CURRENT_PROGRAM, &prog);
        glGetIntegerv(GL_VERTEX_ARRAY_BINDING, &vao);
        glGetIntegerv(GL_ACTIVE_TEXTURE, &activeTex);
        glActiveTexture(GL_TEXTURE0);
        glGetIntegerv(GL_TEXTURE_BINDING_2D, &tex0);
        glActiveTexture(GL_TEXTURE1);
        glGetIntegerv(GL_TEXTURE_BINDING_2D, &tex1);
        glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &drawFB);
        glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING, &readFB);
        glGetIntegerv(GL_VIEWPORT, viewport);
        glGetIntegerv(GL_SCISSOR_BOX, scissorBox);
        glGetIntegerv(GL_BLEND_SRC_RGB, &blendSrcRGB);
        glGetIntegerv(GL_BLEND_DST_RGB, &blendDstRGB);
        glGetIntegerv(GL_BLEND_SRC_ALPHA, &blendSrcA);
        glGetIntegerv(GL_BLEND_DST_ALPHA, &blendDstA);
        blend   = glIsEnabled(GL_BLEND);
        scissor = glIsEnabled(GL_SCISSOR_TEST);
        stencil = glIsEnabled(GL_STENCIL_TEST);
    }
    void restore() {
        glUseProgram(prog);
        glBindVertexArray(vao);
        glActiveTexture(GL_TEXTURE1);
        glBindTexture(GL_TEXTURE_2D, tex1);
        glActiveTexture(GL_TEXTURE0);
        glBindTexture(GL_TEXTURE_2D, tex0);
        glActiveTexture(activeTex);
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, drawFB);
        glBindFramebuffer(GL_READ_FRAMEBUFFER, readFB);
        glViewport(viewport[0], viewport[1], viewport[2], viewport[3]);
        glScissor(scissorBox[0], scissorBox[1], scissorBox[2], scissorBox[3]);
        glBlendFuncSeparate(blendSrcRGB, blendDstRGB, blendSrcA, blendDstA);
        blend ? glEnable(GL_BLEND) : glDisable(GL_BLEND);
        scissor ? glEnable(GL_SCISSOR_TEST) : glDisable(GL_SCISSOR_TEST);
        stencil ? glEnable(GL_STENCIL_TEST) : glDisable(GL_STENCIL_TEST);
    }
};

// A rotated or flipped output: Hyprland draws its layers into a framebuffer
// turned under the screen. The shapes (and the damage) come in the screen's
// own pixels, as seen; the FB needs them turned, as Hyprland's scissor does.
struct SOrient {
    bool       turned = false;
    eTransform tr     = HYPRUTILS_TRANSFORM_NORMAL;
    double     tw = 0, th = 0;
    // FB offsets to screen offsets, column-major (the shaders' `view`)
    float view[4] = {1.f, 0.f, 0.f, 1.f};
    CBox  fb(CBox b) const {
        if (turned)
            b.transform(tr, tw, th);
        return b;
    }
    void fb(CRegion& r) const {
        if (turned)
            r.transform(tr, tw, th);
    }
};
static SOrient orientOf(PHLMONITOR mon, const SRenderData& rd) {
    SOrient o;
#if TG_057
    // (0.57 draws the monitor upright and turns it at the end; only a
    // framebuffer drawn for the output as is, RPT_FB, is turned)
    if (mon->m_transform == WL_OUTPUT_TRANSFORM_NORMAL || rd.projectionType != RPT_FB)
        return o;
#else
    (void)rd;
    if (mon->m_transform == WL_OUTPUT_TRANSFORM_NORMAL || !g_pHyprRenderer->monitorTransformEnabled())
        return o;
#endif
    o.turned = true;
    o.tr     = Math::wlTransformToHyprutils(Math::invertTransform(mon->m_transform));
    o.tw     = mon->m_transformedSize.x;
    o.th     = mon->m_transformedSize.y;
    // where the screen's x and y axes go in the FB; its inverse (an exact
    // turn or flip) is the transpose
    auto pt = [&](double x, double y) {
        CBox b{x, y, 0, 0};
        b.transform(o.tr, o.tw, o.th);
        return Vector2D{b.x, b.y};
    };
    const auto p0 = pt(0, 0), ex = pt(1, 0) - p0, ey = pt(0, 1) - p0;
    o.view[0] = ex.x;
    o.view[1] = ey.x;
    o.view[2] = ex.y;
    o.view[3] = ey.y;
    return o;
}

static bool          g_lastBlur = false;
static unsigned long g_blits = 0, g_blitPx = 0;
static void drawGlass(const SRenderData& rd, const std::vector<SShape>& shapes, const CBox& box, const CHyprOpenGLImpl::STextureRenderData& data, PHLMONITOR mon, float fade) {
    if (!rd.currentFB || !ensureProgram())
        return;
    auto* fb = GLFB(rd.currentFB);
    if (!fb)
        return;
    const int   fbW = (int)rd.currentFB->m_size.x, fbH = (int)rd.currentFB->m_size.y;
    const float scale = mon->m_scale;
    if (fbW <= 0 || fbH <= 0)
        return;
    const SOrient orient = orientOf(mon, rd);

    SGLState st;
    st.save();
    ensureCopyTarget(fbW, fbH);

    // the frost: the blur of the first shape that has one (a layer's shapes
    // share their material), in FB pixels
    float sigma = 0.f;
    for (const auto& s : shapes)
        if (s.v[17] > 0.001f && s.v[5] < 1.5f && s.v[9] > 0.f) {
            sigma = s.v[9] * scale;
            break;
        }
    if (sigma < 0.5f || !g_blurProg)
        sigma = 0.f;
    g_lastBlur = sigma > 0.f;

    // Which shapes this frame's damage touches, and one copy of the screen
    // behind all of them (plus room for the refraction to reach in from
    // outside), cut to the damaged part: one blit per layer per frame.
    struct SPlaced {
        const SShape* shape;
        const float*  v;
        float        x, y, w, h;
        CRegion      region;
    };
    std::vector<SPlaced> placed;
    placed.reserve(shapes.size());
    int cx0 = fbW, cy0 = fbH, cx1 = 0, cy1 = 0;
    for (const auto& s : shapes) {
        const float* v = s.v;
        if (v[17] <= 0.001f || v[2] < 1 || v[3] < 1)
            continue;
        // Shape in FB pixels. Hyprland's framebuffers are stored top-down, so
        // FB rows (and gl_FragCoord.y) already count from the top.
        const CBox seen{box.x + v[0] * scale, box.y + v[1] * scale, v[2] * scale, v[3] * scale};
        CRegion    region(seen.x - 1, seen.y - 1, seen.w + 2, seen.h + 2);
        if (data.damage)
            region.intersect(*data.damage);
        if (region.empty())
            continue;
        orient.fb(region);
        const CBox  inFB = orient.fb(seen);
        const float x = inFB.x, y = inFB.y, w = inFB.w, h = inFB.h;
        const int  margin = (int)std::ceil(v[6] * scale + 4 + v[7] * std::max(w, h) * 0.08f + sigma * 3.f);
        const auto ext    = region.getExtents(); // the part drawn, grown by how far it samples
        cx0 = std::min(cx0, std::max(0, (int)std::floor(ext.x) - margin));
        cy0 = std::min(cy0, std::max(0, (int)std::floor(ext.y) - margin));
        cx1 = std::max(cx1, std::min(fbW, (int)std::ceil(ext.x + ext.w) + margin));
        cy1 = std::max(cy1, std::min(fbH, (int)std::ceil(ext.y + ext.h) + margin));
        placed.push_back({&s, v, x, y, w, h, std::move(region)});
    }
    // The drop shadows (shapes that carry one), after all the glass: each
    // outside its own shape only, over a neighbour's glass as in the QML,
    // where each Glass item's shadow lies over the plugin's glass. Cut to the
    // layer (whose redraws clear it) and the damage.
    auto shadows = [&] {
        if (!g_shadowProg)
            return;
        bool bound = false;
        for (const auto& s : shapes) {
            const float* v = s.v;
            if (v[19] <= 0.001f || v[20] < 1.f || v[17] <= 0.001f || v[2] < 1 || v[3] < 1)
                continue;
            const CBox  seen{box.x + v[0] * scale, box.y + v[1] * scale, v[2] * scale, v[3] * scale};
            const float m = v[20] * scale;
            CRegion     region(seen.x - m, seen.y - m, seen.w + 2 * m, seen.h + 2 * m + m * 0.2f);
            region.intersect(CRegion(box.x, box.y, box.w, box.h));
            if (data.damage)
                region.intersect(*data.damage);
            if (region.empty())
                continue;
            orient.fb(region);
            const CBox  inFB = orient.fb(seen);
            const float x = inFB.x, y = inFB.y, w = inFB.w, h = inFB.h;
            if (!bound) {
                glBindFramebuffer(GL_DRAW_FRAMEBUFFER, fb->getFBID());
                glViewport(0, 0, fbW, fbH);
                glUseProgram(g_shadowProg);
                glBindVertexArray(g_vao);
                glEnable(GL_BLEND);
                glBlendFuncSeparate(GL_ONE, GL_ONE_MINUS_SRC_ALPHA, GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
                glDisable(GL_STENCIL_TEST);
                glEnable(GL_SCISSOR_TEST);
                glUniformMatrix2fv(us_view, 1, GL_FALSE, orient.view);
                bound = true;
            }
            glUniform4f(us_rect, x, y, w, h);
            glUniform1f(us_radius, v[4] * scale);
            glUniform1f(us_margin, m);
            glUniform1f(us_strength, std::clamp(v[19], 0.f, 1.f) * v[17] * fade);
            for (auto& r : region.getRects()) {
                glScissor(r.x1, r.y1, r.x2 - r.x1, r.y2 - r.y1);
                glDrawArrays(GL_TRIANGLES, 0, 3);
            }
        }
    };
    if (placed.empty() || cx1 <= cx0 || cy1 <= cy0) {
        shadows();
        st.restore();
        return;
    }
    glDisable(GL_SCISSOR_TEST);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, fb->getFBID());
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, g_copyFB);
    glBlitFramebuffer(cx0, cy0, cx1, cy1, cx0, cy0, cx1, cy1, GL_COLOR_BUFFER_BIT, GL_NEAREST);
    g_blits++;
    g_blitPx += (unsigned long)(cx1 - cx0) * (cy1 - cy0);

    // The frost: the copy blurred into the half-size textures, only over the
    // copied part (across from the copy, then down)
    GLuint blurTex = 0;
    if (sigma > 0.f) {
        const int hw = (fbW + 1) / 2, hh = (fbH + 1) / 2;
        const int bx0 = cx0 / 2, by0 = cy0 / 2, bx1 = (cx1 + 1) / 2, by1 = (cy1 + 1) / 2;
        glUseProgram(g_blurProg);
        glBindVertexArray(g_vao);
        glDisable(GL_BLEND);
        glDisable(GL_STENCIL_TEST);
        glEnable(GL_SCISSOR_TEST);
        glViewport(0, 0, hw, hh);
        glScissor(bx0, by0, bx1 - bx0, by1 - by0);
        glUniform1i(ub_src, 0);
        glUniform2f(ub_dstSize, hw, hh);
        glActiveTexture(GL_TEXTURE0);
        // pass 1: the full-size copy, across
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, g_blurFB[0]);
        glBindTexture(GL_TEXTURE_2D, g_copyTex);
        glUniform2f(ub_srcSize, fbW, fbH);
        glUniform2f(ub_dir, 1.f, 0.f);
        glUniform1f(ub_sigma, sigma);
        glUniform4f(ub_area, cx0, cy0, cx1 - cx0, cy1 - cy0);
        glDrawArrays(GL_TRIANGLES, 0, 3);
        // pass 2: the first pass, down (half-size pixels: half the sigma)
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, g_blurFB[1]);
        glBindTexture(GL_TEXTURE_2D, g_blurTex[0]);
        glUniform2f(ub_srcSize, hw, hh);
        glUniform2f(ub_dir, 0.f, 1.f);
        glUniform1f(ub_sigma, sigma * 0.5f);
        glUniform4f(ub_area, bx0, by0, bx1 - bx0, by1 - by0);
        glDrawArrays(GL_TRIANGLES, 0, 3);
        blurTex = g_blurTex[1];
    }

    for (auto& ps : placed) {
        const float* v = ps.v;
        const float  x = ps.x, yGL = ps.y, w = ps.w, h = ps.h;
        // Draw the glass into the current framebuffer, only where damaged
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, fb->getFBID());
        glViewport(0, 0, fbW, fbH);
        glUseProgram(g_prog);
        glBindVertexArray(g_vao);
        glActiveTexture(GL_TEXTURE1);
        glBindTexture(GL_TEXTURE_2D, blurTex);
        glActiveTexture(GL_TEXTURE0);
        glBindTexture(GL_TEXTURE_2D, g_copyTex);
        glUniform1i(u_sharp, 0);
        glUniform1i(u_blurred, 1);
        glUniform2f(u_fbSize, fbW, fbH);
        glUniform4f(u_rect, x, yGL, w, h);
        glUniform4f(u_copyRect, cx0, cy0, cx1 - cx0, cy1 - cy0);
        glUniform1f(u_radius, v[4] * scale);
        glUniform1f(u_mode, v[5]);
        glUniform1f(u_refraction, v[6] * scale);
        glUniform1f(u_depth, v[7]);
        glUniform1f(u_bevel, v[8] * scale);
        // (frost is the blur above: the same over everything behind)
        glUniform1f(u_frost, 0.f);
        glUniform1f(u_chroma, v[10]);
        glUniform1f(u_rim, v[11]);
        glUniform4f(u_tint, v[12], v[13], v[14], v[15]);
        glUniform1f(u_saturation, v[16]);
        glUniform1f(u_opacity, v[17] * fade);
        glUniform4f(u_solid, v[12], v[13], v[14], 1.0f);
        glUniform1f(u_hasBlur, blurTex ? 1.f : 0.f);
        glUniform1f(u_gloss, v[18]);
        glUniformMatrix2fv(u_view, 1, GL_FALSE, orient.view);
        glEnable(GL_BLEND);
        glBlendFuncSeparate(GL_ONE, GL_ONE_MINUS_SRC_ALPHA, GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
        glDisable(GL_STENCIL_TEST);
        glEnable(GL_SCISSOR_TEST);

        for (auto& r : ps.region.getRects()) {
            glScissor(r.x1, r.y1, r.x2 - r.x1, r.y2 - r.y1);
            glDrawArrays(GL_TRIANGLES, 0, 3);
        }
    }
    shadows();
    st.restore();
}

// Hyprland's draw of a texture with blur behind it (0.57 passes the render
// context, 0.56 kept it in the renderer)
#if TG_057
typedef void (*origRenderTextureWithBlur)(void*, CRenderContext&, SP<ITexture>, const CBox&, const CHyprOpenGLImpl::STextureRenderData&);
#define TG_CTX_PARAM CRenderContext &ctx,
#define TG_CTX_ARG ctx,
#define TG_RENDER_DATA ctx.m_data
#else
typedef void (*origRenderTextureWithBlur)(void*, SP<ITexture>, const CBox&, const CHyprOpenGLImpl::STextureRenderData&);
#define TG_CTX_PARAM
#define TG_CTX_ARG
#define TG_RENDER_DATA g_pHyprRenderer->m_renderData
#endif

// Diagnostics for `hyprctl tessera-glass stats` (frames: per monitor, for
// ./dev.sh perf to see what keeps redrawing)
static unsigned long g_calls = 0, g_drawn = 0;
static std::map<std::string, unsigned long> g_frames;
static CHyprSignalListener                  g_frameListener;
// Frame pacing per monitor, for `hyprctl tessera-glass frametimes [reset]`:
// gaps between consecutive frames (under 250 ms, so an idle screen doesn't
// count), sorted into on time (<= 20 ms at 60 Hz), one vsync missed (<= 37),
// two (<= 54) and longer stalls, plus the longest
struct SPacing {
    std::chrono::steady_clock::time_point last{};
    unsigned long                         ok = 0, miss1 = 0, miss2 = 0, stall = 0;
    double                                worst = 0;
};
static std::map<std::string, SPacing> g_pacing;
static std::string   g_lastNs, g_lastBox;

static void hkRenderTextureWithBlur(void* thisptr, TG_CTX_PARAM SP<ITexture> tex, const CBox& box, const CHyprOpenGLImpl::STextureRenderData& data) {
    const SRenderData& rd = TG_RENDER_DATA;
    auto ls  = data.currentLS.lock();
    g_calls++;
    if (ls) {
        g_lastNs  = ls->m_namespace;
        g_lastBox = std::to_string((int)box.x) + "," + std::to_string((int)box.y) + " " + std::to_string((int)box.w) + "x" + std::to_string((int)box.h);
    }
    auto mon = rd.pMonitor.lock();
    if (ls && mon) {
        auto it = g_shapes.find(mon->m_name + "\n" + ls->m_namespace);
        // The layer's own fade (Hyprland draws a Top layer under a fullscreen
        // window at alpha 0): the glass fades with it, so a hidden layer never
        // leaves an empty glass shape over the fullscreen app
        const float fade = std::clamp(data.a, 0.f, 1.f);
        if (it != g_shapes.end() && !it->second.empty() && fade > 0.004f) {
            drawGlass(rd, it->second, box, data, mon, fade);
            g_drawn++;
            // Hyprland's own blur fill would cover the glass: draw it fully transparent
            auto d2  = data;
            d2.blurA = 0.f;
            ((origRenderTextureWithBlur)g_hook->m_original)(thisptr, TG_CTX_ARG tex, box, d2);
            return;
        }
    }
    ((origRenderTextureWithBlur)g_hook->m_original)(thisptr, TG_CTX_ARG tex, box, data);
}

// ── Drag to an edge to tile (macOS Sequoia) ─────────────────────────────────
// While a window is being moved, tell the shell which snap zone the pointer
// is in (only when it changes), and where it was dropped:
//   tessera-drag>>zone,<monitor>,<zone>,<window>   zone: left right fill topLeft
//   tessera-drag>>drop,<monitor>,<zone>,<window>         topRight bottomLeft bottomRight none
// The shell shows the preview and tiles the window on drop.
// Hyprland blurs everything behind a layer that asks for blur, all of it (the
// desktop's is the whole screen, the bar's 420 px of it), each time anything
// under or over it redraws; over a shape of ours that blur was then drawn at
// strength 0. Half of a scrolling terminal's GPU time went there (25 Dec).
// Without it (null: Hyprland's own "no blur to draw") the layer is only drawn,
// over the glass this plugin made. The layer still asks for blur: the damage
// grown for it is what our own frost reads past its edges. Only 0.57: the
// surface being drawn is in its render context. Not hooked: as before.
static CFunctionHook* g_blurHook    = nullptr;
static unsigned long  g_blurSkipped = 0;
#if TG_057
typedef SP<IFramebuffer> (*origBlurMain)(void*, CRenderContext&, float, const CRegion&, const SBlurContext&);

static bool ownGlass(CRenderContext& ctx, float strength) {
    // (the same test as hkRenderTextureWithBlur's, or a layer would get neither)
    if (std::clamp(strength, 0.f, 1.f) <= 0.004f || g_shapes.empty())
        return false;
    const auto mon  = ctx.m_data.pMonitor.lock();
    const auto surf = ctx.m_data.surface.lock();
    if (!mon || !surf)
        return false;
    for (auto& level : mon->m_layerSurfaceLayers)
        for (auto& ref : level) {
            const auto ls = ref.lock();
            if (!ls || !ls->wlSurface() || ls->wlSurface()->resource() != surf)
                continue;
            const auto it = g_shapes.find(mon->m_name + "\n" + ls->m_namespace);
            return it != g_shapes.end() && !it->second.empty();
        }
    return false;
}

static SP<IFramebuffer> hkBlurMain(void* thisptr, CRenderContext& ctx, float strength, const CRegion& damage, const SBlurContext& context) {
    // (Hyprland's shader-blended blur reads the picture: it keeps it)
    static auto PBLEND = CConfigValue<Config::INTEGER>("render:use_shader_blur_blend");
    if (!*PBLEND && ownGlass(ctx, strength)) {
        g_blurSkipped++;
        return nullptr;
    }
    return ((origBlurMain)g_blurHook->m_original)(thisptr, ctx, strength, damage, context);
}

static void blurHookInit(HANDLE handle) {
    void* target = nullptr;
    for (auto& f : HyprlandAPI::findFunctionsByName(handle, "blurMainFramebuffer"))
        if (f.demangled.find("IHyprRenderer::blurMainFramebuffer(Render::CRenderContext&, float, Hyprutils::Math::CRegion const&, Render::SBlurContext const&)") != std::string::npos)
            target = f.address;
    if (!target)
        return;
    g_blurHook = HyprlandAPI::createFunctionHook(handle, target, (void*)&hkBlurMain);
    if (g_blurHook && !g_blurHook->hook())
        g_blurHook = nullptr;
}
#else
static void blurHookInit(HANDLE) {}
#endif

// Hyprland draws a full-screen app alone (nothing under it, or the app straight
// to the screen) unless an overlay layer is up, and it goes by the layer's fade,
// which stays at 1 once the layer has been shown, hidden or not: one panel
// opened and closed ended it for the session (25 Dec). A hidden overlay of ours
// goes back to 0, as before it was first shown; showing it fades it in anew.
static constexpr int       OVERLAY = 3; // (zwlr_layer_shell_v1: background, bottom, top, overlay)
static CHyprSignalListener g_layerClosed;
static void restFade(const PHLLS& ls) {
#if TG_057
    if (ls && (int)ls->m_layer == OVERLAY && ls->m_namespace.starts_with("tessera:"))
        ls->alpha()[Desktop::View::LS_ALPHA_FADE]->setValueAndWarp(0.f);
#endif
}
static void restInit() {
    g_layerClosed = Event::bus()->m_events.layer.closed.listen([](PHLLS ls) { restFade(ls); });
    for (auto& m : State::monitorState()->monitors())
        for (auto& ref : m->m_layerSurfaceLayers[OVERLAY])
            if (auto ls = ref.lock(); ls && !TG_LS_MAPPED(ls))
                restFade(ls);
}

static CHyprSignalListener g_dragMove, g_dragButton;
static bool                g_dragging = false;
static std::string         g_dragZone = "none", g_dragMon, g_dragWin;

static void dragUpdate() {
    if (!g_layoutManager) {
        g_dragging = false;
        return;
    }
    const auto& dc  = g_layoutManager->dragController();
    auto        tgt = dc && dc->mode() == MBIND_MOVE ? dc->target() : nullptr;
    auto        w   = tgt ? tgt->window() : nullptr;
    if (!w) { // (the drag threshold only applies to tiled windows; a still click reports "none")
        // A drag that ended without a button release (the window closed,
        // a keybind drag, the lock): take the shell's preview down
        if (g_dragging && g_dragZone != "none")
            tgPostEvent("tessera-drag", "zone," + g_dragMon + ",none," + g_dragWin);
        g_dragging = false;
        g_dragZone = "none";
        return;
    }
    const Vector2D pos = g_pInputManager->getMouseCoordsInternal();
    PHLMONITOR     mon;
    for (auto& m : State::monitorState()->monitors())
        if (m->logicalBox().containsPoint(pos))
            mon = m;
    std::string zone = "none";
    if (mon) {
        const CBox  b = mon->logicalBox();
        const double e = 6, c = std::min(b.w, b.h) * 0.08; // edge, corner reach
        const bool  L = pos.x <= b.x + e, R = pos.x >= b.x + b.w - e, T = pos.y <= b.y + e, B = pos.y >= b.y + b.h - e;
        const bool  nearT = pos.y <= b.y + c, nearB = pos.y >= b.y + b.h - c, nearL = pos.x <= b.x + c, nearR = pos.x >= b.x + b.w - c;
        if ((L && nearT) || (T && nearL))
            zone = "topLeft";
        else if ((R && nearT) || (T && nearR))
            zone = "topRight";
        else if ((L && nearB) || (B && nearL))
            zone = "bottomLeft";
        else if ((R && nearB) || (B && nearR))
            zone = "bottomRight";
        else if (L)
            zone = "left";
        else if (R)
            zone = "right";
        else if (T)
            zone = "fill";
    }
    const std::string win = std::format("0x{:x}", (uintptr_t)w.get());
    const std::string mn  = mon ? mon->m_name : "";
    if (!g_dragging || zone != g_dragZone || mn != g_dragMon) {
        g_dragZone = zone;
        g_dragMon  = mn;
        g_dragWin  = win;
        tgPostEvent("tessera-drag", "zone," + mn + "," + zone + "," + win);
    }
    g_dragging = true;
}

static void dragInit(HANDLE) {
    g_dragMove   = Event::bus()->m_events.input.mouse.move.listen([](Vector2D, Event::SCallbackInfo&) { dragUpdate(); });
    g_dragButton = Event::bus()->m_events.input.mouse.button.listen([](IPointer::SButtonEvent e, Event::SCallbackInfo&) {
        if (e.state != WL_POINTER_BUTTON_STATE_RELEASED || !g_dragging)
            return;
        g_dragging = false;
        tgPostEvent("tessera-drag", "drop," + g_dragMon + "," + g_dragZone + "," + g_dragWin);
        g_dragZone = "none";
    });
}

// When this copy was loaded (ns): the ping's "load:"
static long long g_loadId = 0;

// hyprctl tessera-glass ...
static std::string onCommand(std::string request) {
    std::istringstream in(request);
    std::string        name, verb;
    in >> name >> verb;
    if (verb == "pointer-policy" || verb == "pointer-confine" || verb == "pointer-refocus" || verb == "pointer-follow" || verb == "input-age")
        return pointerCommand(verb, in);
    if (verb == "ping")
        // (the version is the build's; "nohook:<why>" when pointer boundaries
        // can't work here: the rest, focus-follow included, still does. Until
        // 22 Nov a missing hook answered "2", read as an old build.
        // "load:<n>" is another number each time the plugin loads: the same
        // build loaded again starts blank, and the shell sends all of it
        // again; 24 Dec)
        return "tessera-glass 6 shadow blur turned load:" + std::to_string(g_loadId) + (pointerReady() ? "" : " nohook:" + pointerProblem());
    if (verb == "frametimes") {
        std::string arg;
        in >> arg;
        if (arg == "reset") {
            g_pacing.clear();
            return "ok";
        }
        std::string out;
        for (auto& [name, p] : g_pacing)
            out += name + " ok " + std::to_string(p.ok) + " miss1 " + std::to_string(p.miss1) + " miss2 " + std::to_string(p.miss2) + " stall " + std::to_string(p.stall) +
                " worst " + std::to_string((int)p.worst) + "ms\n";
        return out.empty() ? "no frames" : out;
    }
    if (verb == "window-frost") {
        float f = 0;
        if (!(in >> f))
            return "error: usage: window-frost <0..1>";
        g_windowFrost = std::clamp(f, 0.f, 1.f);
        for (auto& m : State::monitorState()->monitors())
            g_pHyprRenderer->damageMonitor(m);
        return "ok";
    }
    if (verb == "controls-style") {
        std::string style, bg, ink;
        in >> style >> bg >> ink;
        return controlsStyleCommand(style, bg, ink);
    }
    // names given to windows (tags.cpp): "tags <look> [<font>]", "tag <0xaddress> [<name>]",
    // "tag-size <0xaddress> small|medium|large"
    if (verb == "tags" || verb == "tag" || verb == "tag-size") {
        std::string first, rest;
        in >> first;
        std::getline(in >> std::ws, rest);
        return verb == "tags" ? tagsCommand(first, rest) : verb == "tag" ? tagCommand(first, rest) : tagSizeCommand(first, rest);
    }
    if (verb == "controls") {
        std::string state, theme;
        in >> state >> theme;
        return controlsCommand(state, theme);
    }
    // Window tabs: every group's windows in order and which one is in front
    // (Hyprland's own IPC doesn't say), for the shell's tab strip:
    // [{"current":"0x..","windows":["0x..",...],"locked":false}]
    if (verb == "groups") {
        std::string out = "[";
        for (auto& wg : Desktop::View::groups()) {
            auto g = wg.lock();
            if (!g || g->size() == 0)
                continue;
            auto cur = g->current();
            std::string ws;
            for (auto& wr : g->windows())
                if (auto w = wr.lock())
                    ws += (ws.empty() ? "\"" : ",\"") + std::format("0x{:x}", (uintptr_t)w.get()) + "\"";
            out += (out.size() > 1 ? "," : "") + std::format("{{\"current\":\"0x{:x}\",\"windows\":[{}],\"locked\":{}}}", (uintptr_t)cur.get(), ws, g->locked() ? "true" : "false");
        }
        return out + "]";
    }
    if (verb == "stats") {
        std::string frames;
        for (auto& [m, n] : g_frames)
            frames += " frames:" + m + " " + std::to_string(n);
        return "calls " + std::to_string(g_calls) + " drawn " + std::to_string(g_drawn) + " blits " + std::to_string(g_blits) + " blitpx " + std::to_string(g_blitPx) + frames +
            " last " + g_lastNs + " " + g_lastBox + " shapesets " + std::to_string(g_shapes.size()) + " blurskip " + (g_blurHook ? std::to_string(g_blurSkipped) : "off") + " blur " + (g_lastBlur ? "yes" : "no") + " " + earlyStats();
    }
    if (verb == "clear") {
        std::string mon, ns;
        if (in >> mon >> ns)
            g_shapes.erase(mon + "\n" + ns);
        else
            g_shapes.clear();
        // Repaint so the removed glass goes away now
        for (auto& m : State::monitorState()->monitors())
            if (mon.empty() || m->m_name == mon)
                g_pHyprRenderer->damageMonitor(m);
        return "ok";
    }
    if (verb == "set") {
        std::string mon, ns;
        int         n = 0;
        if (!(in >> mon >> ns >> n) || n < 0 || n > 64)
            return "error: usage: set <monitor> <namespace> <n> <floats...>";
        std::vector<float> nums;
        for (float f; in >> f;)
            nums.push_back(f);
        // 21 numbers per shape (with a shadow), 19, or 18 from older shells
        // (gloss then defaults to 1); no shadow unless sent
        int per = kBase - 1;
        for (int c : {kFloats, kBase})
            if (n > 0 && nums.size() == (size_t)n * c)
                per = c;
        if (nums.size() != (size_t)n * per)
            return "error: expected " + std::to_string(n * kBase) + " or " + std::to_string(n * kFloats) + " numbers";
        std::vector<SShape> shapes(n);
        for (int i = 0; i < n; i++) {
            for (int k = 0; k < kFloats; k++)
                shapes[i].v[k] = k < per ? nums[i * per + k] : 0.f;
            if (per < kBase)
                shapes[i].v[kBase - 1] = 1.f;
        }
        const std::string key = mon + "\n" + ns;
        // Repaint so the change shows even if nothing else moved: only where
        // the glass was and is now (an animation sends a set every frame, and
        // a whole-screen repaint each time costs real power), or the whole
        // screen while the layer isn't mapped yet
        for (auto& m : State::monitorState()->monitors()) {
            if (m->m_name != mon)
                continue;
            PHLLS layer;
            for (auto& level : m->m_layerSurfaceLayers)
                for (auto& ref : level)
                    if (auto ls = ref.lock(); ls && TG_LS_MAPPED(ls) && ls->m_namespace == ns)
                        layer = ls;
            // (not yet arranged: no size; position unknown)
            if (!layer || layer->m_geometry.w <= 0 || layer->m_geometry.h <= 0) {
                g_pHyprRenderer->damageMonitor(m);
                continue;
            }
            const auto& g   = layer->m_geometry; // global, logical
            CRegion     dmg;
            // Each shape plus how far its refraction reaches out (as drawGlass
            // samples), so glass nearby that bends this area redraws too
            auto add = [&](const std::vector<SShape>& list) {
                for (const auto& sh : list) {
                    const float* v = sh.v;
                    // (and its shadow's reach: up to its margin, a fifth more below)
                    const double r = std::max<double>(std::ceil(v[6] + 4 + v[7] * std::max(v[2], v[3]) * 0.08f), v[19] > 0.001f ? std::ceil(v[20] * 1.2f) : 0.0) + 1;
                    dmg.add(CBox{std::floor(g.x + v[0] - r), std::floor(g.y + v[1] - r), std::ceil(v[2] + 2 * r) + 1, std::ceil(v[3] + 2 * r) + 1});
                }
            };
            if (auto old = g_shapes.find(key); old != g_shapes.end())
                add(old->second);
            add(shapes);
            g_pHyprRenderer->damageRegion(dmg);
        }
        if (n == 0)
            g_shapes.erase(key);
        else
            g_shapes[key] = std::move(shapes);
        return "ok";
    }
    return "error: unknown verb (set, clear, ping, stats, controls, controls-style, groups, tags, tag, tag-size, window-frost, frametimes)";
}

APICALL EXPORT std::string PLUGIN_API_VERSION() {
    return HYPRLAND_API_VERSION;
}

APICALL EXPORT PLUGIN_DESCRIPTION_INFO PLUGIN_INIT(HANDLE handle) {
    g_handle = handle;
    g_loadId = std::chrono::steady_clock::now().time_since_epoch().count();
    if (std::string(__hyprland_api_get_hash()) != std::string(__hyprland_api_get_client_hash())) {
        HyprlandAPI::addNotification(handle, "[tessera-glass] Built for a different Hyprland version; rebuild it (Tessera falls back to Frosted glass).", CHyprColor{1, 0.3, 0.3, 1},
                                     8000);
        throw std::runtime_error("[tessera-glass] version mismatch");
    }

    void* target = nullptr;
    for (auto& f : HyprlandAPI::findFunctionsByName(handle, "renderTextureWithBlurInternal"))
        if (f.demangled.find("CHyprOpenGLImpl::renderTextureWithBlurInternal") != std::string::npos)
            target = f.address;
    if (!target) {
        HyprlandAPI::addNotification(handle, "[tessera-glass] Couldn't find Hyprland's blur renderer; glass stays Frosted.", CHyprColor{1, 0.3, 0.3, 1}, 8000);
        throw std::runtime_error("[tessera-glass] hook target missing");
    }
    g_hook = HyprlandAPI::createFunctionHook(handle, target, (void*)&hkRenderTextureWithBlur);
    if (!g_hook || !g_hook->hook())
        throw std::runtime_error("[tessera-glass] hook failed");

    blurHookInit(handle); // (an economy: without it the glass is the same)
    pointerInit(handle);
    controlsInit(handle);
    tagsInit(handle);
    dragInit(handle);
    restInit();
    holdInit(); // (trackpad long presses: hold.cpp)
    travelInit();
    earlyInit(handle);
    minimizeInit(); // (apps that minimize themselves: minimize.cpp)
    g_frameListener = Event::bus()->m_events.render.pre.listen([](PHLMONITOR m) {
        if (!m)
            return;
        g_frames[m->m_name]++;
        auto&      p   = g_pacing[m->m_name];
        const auto now = std::chrono::steady_clock::now();
        if (p.last.time_since_epoch().count() != 0) {
            const double ms = std::chrono::duration<double, std::milli>(now - p.last).count();
            if (ms < 250) {
                (ms <= 20 ? p.ok : ms <= 37 ? p.miss1 : ms <= 54 ? p.miss2 : p.stall)++;
                p.worst = std::max(p.worst, ms);
            }
        }
        p.last = now;
    });
#if TG_057
    // (prefix commands: the handler gets the whole request, flags taken off)
    auto cmd = [](const char* name) {
        return SCtlCommand{.name = name, .match = IPC::Socket1::COMMAND_MATCH_PREFIX, .handler = [](const IPC::Socket1::SRequest& r) { return IPC::Socket1::SResponse{onCommand(r.command)}; }};
    };
#else
    auto cmd = [](const char* name) { return SCtlCommand{.name = name, .exact = false, .fn = [](eHyprCtlOutputFormat, std::string request) { return onCommand(std::move(request)); }}; };
#endif
    g_cmd    = HyprlandAPI::registerHyprCtlCommand(handle, cmd("tessera-glass"));
    return {"tessera-glass", "Glass for the Tessera shell", "Tessera", "1.0"};
}

// Taken out, or Hyprland ending as it should: nothing crashed, so the mark
// hypr/tessera/glass.lua left before this load goes, if it's this Hyprland's
// (its own shutdown event isn't sent when Hyprland is told to end by a
// signal: a restart, the session closed; 24 Dec)
static void clearLoadingMark() {
    const char*       data = getenv("XDG_DATA_HOME");
    const char*       home = getenv("HOME");
    const std::string path = (data && *data ? std::string(data) : std::string(home ? home : "") + "/.local/share") + "/tessera/tessera-glass.loading";
    std::string       word, size, boot;
    long              pid = 0;
    if (std::ifstream in(path); !(in >> word >> size >> boot >> pid) || word != "trying" || pid != (long)getpid())
        return;
    unlink(path.c_str());
}

APICALL EXPORT void PLUGIN_EXIT() {
    clearLoadingMark();
    g_shapes.clear();
    g_frameListener.reset();
    g_layerClosed.reset();
    g_dragMove.reset();
    g_dragButton.reset();
    pointerExit();
    controlsExit();
    tagsExit();
    holdExit();
    minimizeExit();
    travelExit();
    earlyExit();
    if (g_cmd)
        HyprlandAPI::unregisterHyprCtlCommand(g_handle, g_cmd);
    // Free our GL objects (the plugin can be reloaded many times)
    for (auto& [size, t] : g_copyTargets) {
        glDeleteFramebuffers(1, &t.fb);
        glDeleteTextures(1, &t.tex);
        glDeleteFramebuffers(2, t.blurFB);
        glDeleteTextures(2, t.blurTex);
    }
    g_copyTargets.clear();
    if (g_vao)
        glDeleteVertexArrays(1, &g_vao);
    if (g_prog)
        glDeleteProgram(g_prog);
    if (g_shadowProg)
        glDeleteProgram(g_shadowProg);
    if (g_blurProg)
        glDeleteProgram(g_blurProg);
    g_vao = g_prog = g_shadowProg = g_blurProg = 0;
    // The hook itself is removed by Hyprland
}

// vkbd: a virtual keyboard in the sandbox compositor (virtual-keyboard-v1),
// with the standard evdev keycodes (an us layout made by xkbcommon), so a
// test presses real keys: modifiers held down one by one, the compositor's
// binds firing as they would from a keyboard. (wtype uploads a keymap of its
// own with keycodes from 9 up: the nested Hyprland reads its binds by the
// usual keycodes, so wtype's Super+Space arrived as Escape.)
//
//   vkbd down NAME | up NAME | tap NAME | type TEXT | sleep MS   (any number in a row)
//   NAME: an xkb keysym name (Super_L, Control_L, Alt_L, Shift_L, space, Tab, Return, c, 2…)
//
// Built by sandbox/tools/build.sh; run in the sandbox (./dev.sh run …).
#define _POSIX_C_SOURCE 200809L
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xkbcommon/xkbcommon.h>
#include "virtual-keyboard-unstable-v1-client-protocol.h"

static struct zwp_virtual_keyboard_manager_v1 *manager;
static struct wl_seat *seat;
static struct zwp_virtual_keyboard_v1 *kb;
static struct xkb_keymap *keymap;
static struct xkb_state *state;
static struct wl_display *dpy;

static void global(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t v) {
    if (!strcmp(iface, zwp_virtual_keyboard_manager_v1_interface.name))
        manager = wl_registry_bind(r, name, &zwp_virtual_keyboard_manager_v1_interface, 1);
    else if (!strcmp(iface, wl_seat_interface.name) && !seat)
        seat = wl_registry_bind(r, name, &wl_seat_interface, 1);
}
static void global_remove(void *d, struct wl_registry *r, uint32_t name) {}
static const struct wl_registry_listener reg = {global, global_remove};

static uint32_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint32_t)(t.tv_sec * 1000 + t.tv_nsec / 1000000);
}

static void sleep_ms(long ms) {
    struct timespec t = {ms / 1000, (ms % 1000) * 1000000L};
    nanosleep(&t, NULL);
}

// the keycode (xkb, evdev + 8) whose first level is this keysym
static xkb_keycode_t code_of(xkb_keysym_t sym) {
    xkb_keycode_t lo = xkb_keymap_min_keycode(keymap), hi = xkb_keymap_max_keycode(keymap);
    for (xkb_keycode_t c = lo; c <= hi; c++) {
        const xkb_keysym_t *syms;
        int n = xkb_keymap_key_get_syms_by_level(keymap, c, 0, 0, &syms);
        for (int i = 0; i < n; i++)
            if (syms[i] == sym) return c;
    }
    // (a capital or a symbol on the shifted level: the key it's on)
    for (xkb_keycode_t c = lo; c <= hi; c++) {
        const xkb_keysym_t *syms;
        int n = xkb_keymap_key_get_syms_by_level(keymap, c, 0, 1, &syms);
        for (int i = 0; i < n; i++)
            if (syms[i] == sym) return c;
    }
    return 0;
}

static void send_mods(void) {
    zwp_virtual_keyboard_v1_modifiers(kb,
        xkb_state_serialize_mods(state, XKB_STATE_MODS_DEPRESSED),
        xkb_state_serialize_mods(state, XKB_STATE_MODS_LATCHED),
        xkb_state_serialize_mods(state, XKB_STATE_MODS_LOCKED),
        xkb_state_serialize_layout(state, XKB_STATE_LAYOUT_EFFECTIVE));
}

static void key(xkb_keycode_t c, int down) {
    zwp_virtual_keyboard_v1_key(kb, now_ms(), c - 8, down ? WL_KEYBOARD_KEY_STATE_PRESSED : WL_KEYBOARD_KEY_STATE_RELEASED);
    xkb_state_update_key(state, c, down ? XKB_KEY_DOWN : XKB_KEY_UP);
    send_mods();
    wl_display_roundtrip(dpy);
}

static xkb_keycode_t named(const char *name) {
    xkb_keysym_t sym = xkb_keysym_from_name(name, XKB_KEYSYM_NO_FLAGS);
    if (sym == XKB_KEY_NoSymbol) sym = xkb_keysym_from_name(name, XKB_KEYSYM_CASE_INSENSITIVE);
    xkb_keycode_t c = sym == XKB_KEY_NoSymbol ? 0 : code_of(sym);
    if (!c) fprintf(stderr, "vkbd: no key %s\n", name);
    return c;
}

int main(int argc, char **argv) {
    dpy = wl_display_connect(NULL);
    if (!dpy) { fprintf(stderr, "vkbd: no wayland display\n"); return 1; }
    struct wl_registry *r = wl_display_get_registry(dpy);
    wl_registry_add_listener(r, &reg, NULL);
    wl_display_roundtrip(dpy);
    if (!manager || !seat) { fprintf(stderr, "vkbd: no virtual-keyboard-v1\n"); return 1; }
    kb = zwp_virtual_keyboard_manager_v1_create_virtual_keyboard(manager, seat);

    struct xkb_context *ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    struct xkb_rule_names names = {"evdev", "pc105", "us", "", ""};
    keymap = xkb_keymap_new_from_names(ctx, &names, XKB_KEYMAP_COMPILE_NO_FLAGS);
    if (!keymap) { fprintf(stderr, "vkbd: no keymap\n"); return 1; }
    state = xkb_state_new(keymap);
    char *text = xkb_keymap_get_as_string(keymap, XKB_KEYMAP_FORMAT_TEXT_V1);
    size_t size = strlen(text) + 1;
    int fd = memfd_create("vkbd-keymap", MFD_CLOEXEC);
    if (fd < 0 || ftruncate(fd, size) < 0) { fprintf(stderr, "vkbd: no memfd\n"); return 1; }
    char *map = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    memcpy(map, text, size);
    munmap(map, size);
    zwp_virtual_keyboard_v1_keymap(kb, WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1, fd, size);
    wl_display_roundtrip(dpy);
    sleep_ms(30);

    for (int i = 1; i < argc; i++) {
        const char *cmd = argv[i];
        const char *arg = i + 1 < argc ? argv[i + 1] : "";
        if (!strcmp(cmd, "sleep")) { sleep_ms(atol(arg)); i++; continue; }
        if (!strcmp(cmd, "type")) {
            for (const char *p = arg; *p; p++) {
                char one[2] = {*p, 0};
                const char *nm = one;
                if (*p == ' ') nm = "space";
                else if (*p == '*') nm = "asterisk";
                else if (*p == '+') nm = "plus";
                else if (*p == '.') nm = "period";
                xkb_keysym_t sym = xkb_keysym_from_name(nm, XKB_KEYSYM_NO_FLAGS);
                xkb_keycode_t c = code_of(sym);
                if (!c) continue;
                // (a shifted character: Shift held for it)
                const xkb_keysym_t *syms;
                int shifted = xkb_keymap_key_get_syms_by_level(keymap, c, 0, 0, &syms) > 0 && syms[0] != sym;
                xkb_keycode_t sh = named("Shift_L");
                if (shifted) key(sh, 1);
                key(c, 1);
                sleep_ms(25);
                key(c, 0);
                if (shifted) key(sh, 0);
                sleep_ms(35);
            }
            i++;
            continue;
        }
        xkb_keycode_t c = named(arg);
        i++;
        if (!c) continue;
        if (!strcmp(cmd, "down")) key(c, 1);
        else if (!strcmp(cmd, "up")) key(c, 0);
        else if (!strcmp(cmd, "tap")) { key(c, 1); sleep_ms(40); key(c, 0); }
    }
    wl_display_roundtrip(dpy);
    sleep_ms(30);
    return 0;
}

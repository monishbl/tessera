# Qt Quick on the GPU that draws (sourced: launch-shell.sh for the QML
# shell, greeter-start.sh for the login screen).
#
# On NVIDIA's EGL/GLES path Qt Quick can't link the shell's shaders ("The
# shader stages of this pipeline have no GLSL ES version in common"), so
# every QML surface draws black: a black desktop, or a black login screen
# (GitHub #3, a hybrid laptop with Hyprland on its NVIDIA GPU). Vulkan draws
# them (the .qsb files carry SPIR-V). So when NVIDIA draws, and its Vulkan
# driver is there, Qt Quick uses Vulkan; never over a QSG_RHI_BACKEND of
# yours. Elsewhere nothing changes.
#
# NVIDIA draws when: its EGL or GLX is asked for by name (the usual NVIDIA
# variables), or the first device in AQ_DRM_DEVICES (Hyprland's primary)
# is driven by nvidia, or no other GPU is there at all.
# TESSERA_SYSFS / TESSERA_VULKAN_ICD_DIR move /sys and the Vulkan driver
# folder (tests).

qt_gpu_driver_of() { # a /dev/dri node or a card name -> its kernel driver
    local sys="${TESSERA_SYSFS:-/sys}" node name
    node="$(readlink -f -- "$1" 2>/dev/null || printf '%s' "$1")"
    name="${node##*/}"
    basename -- "$(readlink -f -- "$sys/class/drm/$name/device/driver" 2>/dev/null)" 2>/dev/null
}

qt_gpu_nvidia_draws() {
    [[ "${__EGL_VENDOR_LIBRARY_FILENAMES:-}" == *nvidia* || "${__GLX_VENDOR_LIBRARY_NAME:-}" == nvidia ]] && return 0
    if [[ -n "${AQ_DRM_DEVICES:-}" ]]; then
        [[ "$(qt_gpu_driver_of "${AQ_DRM_DEVICES%%:*}")" == nvidia ]]
        return
    fi
    local sys="${TESSERA_SYSFS:-/sys}" card drv nvidia=0 other=0
    for card in "$sys"/class/drm/card*; do
        [[ -e "$card" && "${card##*/}" != *-* ]] || continue # (cardN-eDP-1: a connector)
        drv="$(qt_gpu_driver_of "${card##*/}")"
        [[ -z "$drv" ]] && continue
        # (one that can't draw, only show: a DisplayLink dock's evdi, the
        # firmware's framebuffer, a server's display chip. Beside NVIDIA it
        # counted as another GPU, and the login screen stayed black; 29 Dec)
        [[ -d "$sys/class/drm/${card##*/}/device/drm" ]] && ! compgen -G "$sys/class/drm/${card##*/}/device/drm/renderD*" >/dev/null && continue
        if [[ "$drv" == nvidia ]]; then nvidia=1; else other=1; fi
    done
    [[ $nvidia == 1 && $other == 0 ]]
}

qt_gpu_env() {
    [[ -n "${QSG_RHI_BACKEND:-}" ]] && return 0
    qt_gpu_nvidia_draws || return 0
    local icd="${TESSERA_VULKAN_ICD_DIR:-/usr/share/vulkan/icd.d}"
    compgen -G "$icd/nvidia*.json" >/dev/null || return 0
    export QSG_RHI_BACKEND=vulkan
}

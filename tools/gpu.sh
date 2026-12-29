# shellcheck shell=bash
# The GPUs here, and the video driver (VA-API: decoding, recording) each one
# needs. Sourced by install.sh and tools/tessera-packages.sh (so an update
# brings them to an install that never had them); needs tools/packages.sh.
# TESSERA_SYSTEM_ROOT (tests) is where /sys is looked for.

# One line a GPU: vendor, device, kernel driver ("-": unknown or none), from
# the kernel's display devices, else (no graphics driver loaded) lspci
gpu_ids() {
    local sys="${TESSERA_SYSTEM_ROOT:-}" d v seen=""
    for d in "$sys"/sys/class/drm/card[0-9]*/device; do
        [[ -f "$d/vendor" ]] || continue
        v="$(cat "$d/vendor") $(cat "$d/device" 2>/dev/null || echo -)"
        if [[ -e "$d/driver" ]]; then v+=" $(basename "$(readlink -f "$d/driver")")"; else v+=" -"; fi
        printf '%s\n' "$v"
        seen+=" ${v% *} "
    done
    if command -v lspci >/dev/null; then
        lspci -nn 2>/dev/null | grep -E 'VGA|3D|Display' | grep -oE '\[[0-9a-f]{4}:[0-9a-f]{4}\]' | tr -d '[]' | while IFS=: read -r v d; do
            [[ "$seen" == *" 0x$v 0x$d "* ]] || printf '0x%s 0x%s -\n' "$v" "$d"
        done
    fi
    return 0
}
# The makers of the GPUs here (intel, amd, nvidia; one per line). Another
# maker's (a virtual machine's, a server's display chip) isn't listed: it
# needs nothing beyond mesa
gpu_vendors() {
    local sys="${TESSERA_SYSTEM_ROOT:-}" v
    {
        gpu_ids
        [[ -d "$sys/sys/module/nvidia_drm" ]] && echo 0x10de
    } | while read -r v _; do
        case "$v" in 0x8086) echo intel ;; 0x1002) echo amd ;; 0x10de) echo nvidia ;; esac
    done | sort -u
}
# The packages for them, one per line (AMD's is in mesa):
#   Intel   intel-media-driver from Broadwell (2014) on; libva-intel-driver for
#           the ones before and Braswell (GPU_INTEL_OLD_IDS), which it doesn't
#           know. Both may be installed: libva tries one, then the other
#   NVIDIA  only with NVIDIA's own driver (never for nouveau, or a card given
#           to a virtual machine), and not next to libva-vdpau-driver, which
#           it can't be installed with (pacman would stop there)
gpu_video_packages() {
    local sys="${TESSERA_SYSTEM_ROOT:-}" vendor device driver
    gpu_ids | while read -r vendor device driver; do
        [[ $driver == vfio-pci ]] && continue
        case "$vendor" in
            0x8086)
                if [[ " ${GPU_INTEL_OLD_IDS[*]} " == *" ${device#0x} "* ]]; then printf '%s\n' "${GPU_INTEL_OLD[@]}"
                elif [[ " ${GPU_INTEL_NONE_IDS[*]} " != *" ${device#0x} "* ]]; then printf '%s\n' "${GPU_INTEL[@]}"; fi ;;
            0x10de)
                [[ $driver == nvidia || -d "$sys/sys/module/nvidia" ]] || continue
                pacman -Qq libva-vdpau-driver >/dev/null 2>&1 || printf '%s\n' "${GPU_NVIDIA[@]}" ;;
        esac
    done | sort -u
    return 0
}

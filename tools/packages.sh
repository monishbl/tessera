# Packages Tessera needs, shared by install.sh and tools/setup-tty.sh (sourced).
# shellcheck disable=SC2034
PACKAGES=(
    # Compositor, shell, portals; lua's luac checks each merge of your Hyprland files (tools/config-sync.py)
    hyprland hypridle hyprpicker hyprsunset quickshell xdg-desktop-portal-hyprland xdg-desktop-portal-gtk lua
    # Building the glass plugin, shaders and tessera-events (Rust)
    base-devel git pkgconf qt6-shadertools cmake ninja rust
    qt6-declarative qt6-svg qt6-imageformats qt6-multimedia qt6-multimedia-ffmpeg ffmpeg qt6-wayland plasma-integration
    # Sound, network, Bluetooth, power, keyring, polkit
    pipewire pipewire-pulse pipewire-alsa wireplumber networkmanager iw bluez bluez-utils upower power-profiles-daemon
    gnome-keyring libsecret openssl polkit brightnessctl playerctl libnotify mesa mesa-utils xdg-user-dirs
    # External monitors' brightness over DDC/CI (the keys, the slider; its udev rule gives you /dev/i2c-*;
    # the i2c-dev module is loaded by the "monitors" feature: tessera-root.py), on every computer
    ddcutil
    # Commands the shell runs: pactl/paplay, xdg-open, gio/gsettings/gdbus, gtk-launch, sound effects, drives, file dialogs
    libpulse xdg-utils glib2 gtk3 libcanberra udisks2 zenity inotify-tools
    # Tessera's quick-look browser (tessera-web: links, Search the web, Wi-Fi sign-in pages,
    # Quick Look); without it links open in your browser
    webkitgtk-6.0
    # Shared Google sign-in through desktop Online Accounts (no user OAuth project)
    gnome-online-accounts gnome-control-center python-gobject
    # Android Quick Share, built in (shell/assets/scripts/quickshare): its encryption, its
    # message format, and Avahi to find phones and be found on the network (mDNS); without
    # a shared network, Bluetooth LE (bluez above), then Wi-Fi Direct through wpa_supplicant
    # (iw for its links, dnsmasq to hand the phone an address)
    python-cryptography python-protobuf avahi iw wpa_supplicant dnsmasq
    # Wi-Fi networks as QR codes: making them (Share network) and reading them in screenshots
    qrencode zbar
    # Screen tools, clipboard, input
    grim slurp wl-clipboard cliphist gpu-screen-recorder wf-recorder tesseract tesseract-data-eng wtype swappy imagemagick
    # hyprpm, for the optional hyprbars title bars (a package of its own on some
    # systems, part of hyprland on others), and what it builds plugins with
    hyprpm meson cpio
    # Spotlight, Quick Look, sharing, widgets, privacy dots, updates
    libqalculate ripgrep plocate poppler ffmpegthumbnailer file psmisc python jq curl translate-shell pacman-contrib matugen
    # Fonts
    inter-font ttf-jetbrains-mono noto-fonts noto-fonts-emoji
    # Tessera's desktop look (shell/assets/scripts/desktop-look.py): the prompt, and the fixed font with its icons
    starship ttf-jetbrains-mono-nerd
    # GTK 3 apps and dialogs (VS Code's, the pickers) in Tessera's colours and
    # light or dark (desktop-theme.py: adw-gtk3 reads gtk-3.0/tessera-colors.css)
    adw-gtk-theme
)
# Video decoding and recording on the GPU (VA-API) for the GPUs found: Intel's and
# NVIDIA's drivers (AMD's is in mesa). tools/gpu.sh picks them (install.sh and
# updates); left out where a repository doesn't carry them
GPU_INTEL=(intel-media-driver)
GPU_INTEL_OLD=(libva-intel-driver)
GPU_NVIDIA=(libva-nvidia-driver)
# The Intel GPUs (PCI device ids, the kernel's include/drm/intel/pciids.h)
# intel-media-driver doesn't know: 4500 (2008) to Haswell (2013), Bay Trail and
# Braswell. libva-intel-driver drives their video
GPU_INTEL_OLD_IDS=(
    0042 0046 0102 0106 010a 0112 0116 0122 0126 0152 0156 015a 0162 0166 016a 0402 0406 040a 040b 040e
    0412 0416 041a 041b 041e 0422 0426 042a 042b 042e 0a02 0a06 0a0a 0a0b 0a0e 0a12 0a16 0a1a 0a1b 0a1e
    0a22 0a26 0a2a 0a2b 0a2e 0c02 0c06 0c0a 0c0b 0c0e 0c12 0c16 0c1a 0c1b 0c1e 0c22 0c26 0c2a 0c2b 0c2e
    0d02 0d06 0d0a 0d0b 0d0e 0d12 0d16 0d1a 0d1b 0d1e 0d22 0d26 0d2a 0d2b 0d2e 0f30 0f31 0f32 0f33 22b0
    22b1 22b2 22b3 2a42 2e02 2e12 2e22 2e32 2e42 2e92
)
# …and the ones before, whose video no VA-API driver decodes
GPU_INTEL_NONE_IDS=(
    1132 2562 2572 2582 258a 2592 2772 27a2 27ae 2972 2982 2992 29a2 29b2 29c2 29d2 2a02 2a12 3577 3582
    358e 7121 7123 7125 a001 a011
)
APPS=(kitty nautilus gvfs firefox mpv loupe pavucontrol)     # if you have none: terminal, files (the most Finder-like), browser, player, viewer, volume mixer
# Emoji styles beyond the default Noto Color Emoji (shell/common/EmojiFont.qml). Off by
# default; Settings can also install them later, with yay.
EMOJI_AUR=(ttf-apple-emoji ttf-fluent-emoji)
# What tools/build-quickshell.sh needs, installed only when Tessera builds its own
# Quickshell (yours is missing, or older than compat.json's minimum)
QUICKSHELL_BUILD=(git cmake ninja qt6-base qt6-declarative qt6-svg qt6-wayland qt6-shadertools spirv-tools
    wayland wayland-protocols cli11 cpptrace jemalloc libdrm libglvnd libpipewire libxcb mesa pam polkit glib2)
# The pointer, in both looks (GTK apps use Adwaita, which comes with gtk3)
AUR=(bibata-cursor-theme-bin)
# Tessera's app style (desktop-look.py sets them when they're there): Darkly for
# Qt apps and the Breeze Plus icons. install.sh --extras=style or its question
STYLE_AUR=(darkly-bin breeze-plus)
# Icon themes, optional: Tessera styles the apps' own icons without one (Glass
# clear, Material themed). name:package; Papirus is in the repositories, the
# others in the AUR. install.sh --icons=colloid,papirus… or its question
ICON_THEMES=(colloid:colloid-icon-theme-git tela-circle:tela-circle-icon-theme-git numix-circle:numix-circle-icon-theme-git
    flat-remix:flat-remix papirus:papirus-icon-theme)
ICON_THEMES_REPO=(papirus-icon-theme)
# Packages Tessera used to need and no longer does. Software Update offers to
# remove the ones still installed (pacman -Rns, in its root part); install.sh ignores them.
DROPPED=(mactahoe-icon-theme-git mactahoe-gtk-theme apple_cursor apple_hyprcursor)  # (apps' own logos, Adwaita and Bibata since 3 Nov 2026)
# The versions this Tessera needs, when an older one won't do: "name>=version"
# (also <=, <, >), read as text (tools/tessera_deps.py). Every update checks
# them before it's applied: a package installed below one is upgraded first
# (pacman -S --needed, the repositories' version), and when the repositories
# don't have a version that fits, the update stops and says so. Hyprland's
# range and Quickshell's minimum are in compat.json (read the same way).
MINIMUM=(
)

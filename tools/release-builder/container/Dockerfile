# Everything a full Tessera build needs (the shell, the quick-look browser, the glass plugin), at Arch's
# current versions, so the build machine itself needs only Docker. build.sh makes and uses it.
FROM archlinux:latest
RUN pacman -Syu --noconfirm --needed base-devel git rust clang lld mold cmake python libpipewire fontconfig freetype2 libxkbcommon wayland wayland-protocols mesa libglvnd systemd-libs pam openssl dbus libpulse alsa-lib libinput libei seatd webkitgtk-6.0 gtk4 gstreamer gst-plugins-base hyprland cairo pango sqlite qrencode && pacman -Scc --noconfirm
RUN useradd -m -u 1000 build
USER build
ENV CARGO_HOME=/cargo CARGO_TERM_COLOR=never
WORKDIR /src

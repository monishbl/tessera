# What Tessera runs on

Tessera is used every day on a few computers and tested on imitations of many more. This page says which is which.

- **Used:** runs on a real computer every day.
- **Imitated:** its code is tested with what such a computer reports, not on the computer itself.
- **Not tried:** nothing in Tessera is known to stop it, but nobody has checked.
- **No:** doesn't work, or Tessera has no setting for it.

Something doesn't work on yours? Settings → System → Health says what it found. Then [open an issue](https://github.com/monishbl/tessera/issues) with the name of the computer or part.

## Systems

| | |
|---|---|
| CachyOS | Used |
| Arch, EndeavourOS, Garuda, ArcoLinux | Imitated (the installer's checks) |
| Manjaro | Imitated; its stable branch can have too old a Hyprland, and the installer says what to do |
| Hyprland 0.57 | Used |
| Hyprland 0.56 | Imitated |
| Logging in from SDDM or ly, or from the console with bash, zsh or fish | Imitated |
| GDM, LightDM, console with nushell | Not tried |
| Hyprland started by uwsm | Imitated |
| An older Hyprland config, dotfiles linked from a folder | Imitated; backed up first |
| Computers with an ARM processor | Not tried; everything is built on the computer |
| Artix and others without systemd, distributions without pacman, SteamOS, doas instead of sudo | No; the installer says so before it changes anything |

## Graphics and displays

| | |
|---|---|
| Intel | Used |
| Older Intel (up to Haswell, Bay Trail, Braswell), AMD | Imitated |
| NVIDIA with its own driver, alone or beside Intel or AMD | Imitated |
| NVIDIA with nouveau | Imitated |
| NVIDIA drivers before 495 | No |
| No graphics card, virtual machines | Imitated; lighter effects |
| DisplayLink docks | Imitated |
| Projectors and screens that don't say their size, small sharp screens | Imitated |
| External graphics cards, HDR, displays with different scales or high refresh rates together | Not tried |

## Network and Bluetooth

| | |
|---|---|
| Intel Wi-Fi inside the computer | Used |
| Other Wi-Fi cards, on USB or SDIO; two at once; none | Imitated |
| Broadcom Wi-Fi | Imitated; Broadcom's own driver is offered, never chosen for you |
| NetworkManager, with wpa_supplicant or iwd | Imitated |
| iwd, systemd-networkd, dhcpcd, ConnMan, netctl or wicked alone | Left as they are; Tessera's Wi-Fi menus need NetworkManager |
| VPNs, bridges, cable | Imitated |
| Mobile broadband (SIM) | Shown; connecting, PIN and APN: no |
| Open 6 GHz networks (Enhanced Open) | Imitated in the list; joining not tried |
| Two Bluetooth adapters | Imitated; turning Bluetooth off only turns off the main one |

## Sound, cameras, readers

| | |
|---|---|
| Intel (SOF) and AMD laptop sound, HDMI, USB headsets, audio interfaces, no sound card | Imitated |
| Cameras, infrared cameras, virtual cameras | Imitated |
| Intel IPU6 cameras | Not tried |
| Fingerprint readers on USB | Imitated |
| Fingerprint readers on SPI | No |
| Printers that work without a driver (AirPrint, IPP Everywhere), on the network or USB | Imitated: with CUPS' own pretend printer |
| Older printers | No; Settings → Printers says which package to try, and CUPS' own page adds them |
| Files on an Android phone or iPhone over the cable | Imitated; needs a file manager that opens phones |
| SD cards in a built-in reader | Imitated |

## Keyboards, pointers, touch

| | |
|---|---|
| Keyboard layouts other than US, several layouts, keyboards plugged in later | Imitated |
| Keyboard light keys | Imitated |
| Mice, trackpads, trackpoints, trackballs | Imitated |
| Built-in touch screens and pens, also when the screen is turned | Imitated |
| Drawing tablets without a screen: which display, area, left hand, mouse mode | Imitated; pen and tablet buttons only in the drawing app |
| Turning the screen by itself (2-in-1s and tablets), with a rotation lock | Imitated; needs iio-sensor-proxy, off by default |
| Alt or Caps Lock instead of Super; Alt and Super swapped for Mac keyboards | Imitated |

## Power

| | |
|---|---|
| One battery, two batteries, none, a USB UPS | Imitated |
| Computers without a lid, a backlight or sleep | Imitated; what can't work isn't offered |
| Seeing a charge limit | Imitated, where Linux itself reports it |
| Setting a charge limit | No Tessera setting |
| TLP, tuned | Not tried; Tessera doesn't install its own power manager beside them |

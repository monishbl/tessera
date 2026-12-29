//! Files on a phone connected by its cable (Rust only, 30 Dec): which phone it
//! is, by udev's record alone (nothing is opened or claimed until the person
//! chooses Open files), what the file manager needs to open it, and the
//! address it opens. The cards are device_alerts.rs'.
//!
//! KDE's file managers use KIO's workers (kio-extras: mtp, afc), GNOME's and
//! most others gvfs (gvfs-mtp, gvfs-afc); an iPhone also takes usbmuxd.
//! Addresses: solid_mtp.desktop and kio_mtp.cpp (mtp:udi=…), kio's afcurl.cpp
//! (afc://udid/); gvfs' gmtpvolume.c (mtp://ID_SERIAL/) and afcvolume.c.

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// Makers whose USB devices with a file transfer interface are phones or
/// tablets (udev vendor ids; a camera's PTP looks the same, so not by that alone)
const PHONE_VENDORS: [&str; 18] = [
    "18d1", "04e8", "2717", "22b8", "2a70", "22d9", "2d95", "12d1", "339b", "1004", "0bb4", "0fce", "0421", "2e04", "19d2", "2ae5", "1bbb", "2a45",
];

const KIO: [&str; 2] = ["dolphin", "krusader"];
const GVFS: [&str; 6] = ["nautilus", "nemo", "thunar", "caja", "pcmanfm", "pcmanfm-qt"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// An Android phone or tablet, or a player with the same file transfer
    Android,
    Iphone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Phone {
    pub kind: Kind,
    /// it offers its files now (File transfer; an iPhone always does)
    pub files: bool,
    /// udev's DEVPATH, ID_SERIAL and ID_SERIAL_SHORT
    pub path: String,
    pub id: String,
    pub serial: String,
}

/// The phone a USB device's udev record describes, if it's one
pub fn phone(p: &HashMap<String, String>) -> Option<Phone> {
    let g = |k: &str| p.get(k).map(String::as_str).unwrap_or("");
    let vendor = g("ID_VENDOR_ID").to_lowercase();
    let product = g("ID_MODEL_ID").to_lowercase();
    let ifs = g("ID_USB_INTERFACES").to_lowercase();
    let mtp = g("ID_MTP_DEVICE") == "1";
    let make = |kind, files| Some(Phone { kind, files, path: g("DEVPATH").into(), id: g("ID_SERIAL").into(), serial: g("ID_SERIAL_SHORT").into() });
    // (05ac:1290 to 12af: iPhones and iPads, usbmuxd's own rule)
    if vendor == "05ac" && product.len() == 4 && (product.starts_with("129") || product.starts_with("12a")) {
        return make(Kind::Iphone, true);
    }
    if mtp {
        return make(Kind::Android, true);
    }
    // (USB debugging's interface, or a phone maker's file transfer one that
    // libmtp hasn't named: libmtp missing, or the phone in Photo transfer)
    if ifs.contains(":ff4201:") || (PHONE_VENDORS.contains(&vendor.as_str()) && (ifs.contains(":060101:") || ifs.contains(":ffff00:"))) {
        return make(Kind::Android, false);
    }
    None
}

/// The file manager that opens phones, and what it still needs
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Opener {
    /// "" when no file manager here opens phones
    pub manager: String,
    pub kio: bool,
    pub android: bool,
    pub iphone: bool,
}

impl Opener {
    pub fn ready(&self, k: Kind) -> bool {
        match k {
            Kind::Android => self.android,
            Kind::Iphone => self.iphone,
        }
    }
    /// The packages missing (features.py's phonefiles puts them in)
    pub fn missing(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.manager.is_empty() {
            return v;
        }
        if self.kio {
            if !self.android {
                v.push("kio-extras");
            }
            if !self.iphone {
                v.push("usbmuxd");
            }
        } else {
            if !self.android {
                v.push("gvfs-mtp");
            }
            if !self.iphone {
                v.push("gvfs-afc");
            }
        }
        v
    }
}

/// Settings → Desktop's file manager, else the first installed one that has
/// what it needs, else the first installed (as features.py's phone_files_kind)
pub fn opener(cfg: &Value, root: &Path, installed: &dyn Fn(&str) -> bool) -> Opener {
    let has = |p: &str| root.join(p).exists();
    let of = |m: &str| {
        if KIO.contains(&m) {
            let kio = has("usr/lib/qt6/plugins/kf6/kio/mtp.so");
            Opener { manager: m.into(), kio: true, android: kio, iphone: has("usr/lib/qt6/plugins/kf6/kio/afc.so") && has("usr/bin/usbmuxd") }
        } else {
            Opener { manager: m.into(), kio: false, android: has("usr/share/gvfs/mounts/mtp.mount"), iphone: has("usr/share/gvfs/mounts/afc.mount") }
        }
    };
    let want = cfg["desktop"]["fileManager"].as_str().unwrap_or("");
    if (KIO.contains(&want) || GVFS.contains(&want)) && installed(want) {
        return of(want);
    }
    let all: Vec<Opener> = ["nautilus", "dolphin", "thunar", "nemo", "caja", "pcmanfm-qt", "pcmanfm", "krusader"].iter().filter(|m| installed(m)).map(|m| of(m)).collect();
    all.iter().find(|o| o.android && o.iphone).or(all.first()).cloned().unwrap_or_default()
}

pub fn opener_here(cfg: &Value) -> Opener {
    opener(cfg, Path::new("/"), &|m| tessera_core::util::on_path(m))
}

/// An iPhone's id as Apple's tools have it: USB leaves out the dash of the
/// newer, 24 letter ones (usbmuxd puts it back the same way)
fn udid(serial: &str) -> String {
    if serial.len() == 24 {
        format!("{}-{}", &serial[..8], &serial[8..])
    } else {
        serial.to_string()
    }
}

/// The address the file manager opens. A phone names itself: anything but the
/// letters these ids are made of is refused, or percent-escaped
pub fn address(p: &Phone, kio: bool) -> Option<String> {
    match p.kind {
        Kind::Iphone => {
            let ok = (24..=40).contains(&p.serial.len()) && p.serial.bytes().all(|b| b.is_ascii_hexdigit());
            ok.then(|| format!("afc://{}/", udid(&p.serial)))
        }
        Kind::Android if kio => {
            let ok = p.path.starts_with("/devices/") && !p.path.contains("..") && p.path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/:._-".contains(&b));
            ok.then(|| format!("mtp:udi=/org/kde/solid/udev/sys{}/", p.path))
        }
        Kind::Android => (!p.id.is_empty()).then(|| {
            let esc: String = p.id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
            format!("mtp://{esc}/")
        }),
    }
}

/// Opens it, and says what to do when it can't be (gvfs: mounted first, by
/// its own address, or the window would come up empty). Values are arguments,
/// never part of the script
pub fn open_command(o: &Opener, url: &str) -> Vec<String> {
    if o.kio {
        return vec![o.manager.clone(), url.into()];
    }
    let script = "gio mount \"$1\" </dev/null >/dev/null 2>&1; gio info \"$1\" >/dev/null 2>&1 && exec \"$2\" \"$1\"; notify-send -a Tessera -i phone \"Couldn't open the phone\" \"Unlock it, choose File transfer (or tap Trust on an iPhone), then connect its cable again.\"";
    vec!["sh".into(), "-c".into(), script.into(), "sh".into(), url.into(), o.manager.clone()]
}

/// The card's second line and whether it offers Open files (Some(true)), a
/// way to set it up (Some(false)) or neither
pub fn card(p: &Phone, o: &Opener) -> (&'static str, Option<bool>) {
    if o.manager.is_empty() {
        return ("Connected", None);
    }
    if !o.ready(p.kind) {
        return ("Your file manager needs one more part to open its files", Some(false));
    }
    match (p.kind, p.files) {
        (Kind::Iphone, _) => ("Unlock it and tap Trust to see its photos and files", Some(true)),
        (_, true) => ("To see its files, unlock it and choose File transfer", Some(true)),
        (_, false) => ("Unlock the phone and choose File transfer", None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn props(l: &[(&str, &str)]) -> HashMap<String, String> {
        l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }
    fn dev(vendor: &str, product: &str, ifs: &str, mtp: bool) -> Option<Phone> {
        let mut p = props(&[("ID_VENDOR_ID", vendor), ("ID_MODEL_ID", product), ("ID_USB_INTERFACES", ifs), ("DEVPATH", "/devices/pci0000:00/0000:00:14.0/usb1/1-3"), ("ID_SERIAL", "Maker_Phone_A1"), ("ID_SERIAL_SHORT", "A1")]);
        if mtp {
            p.insert("ID_MTP_DEVICE".into(), "1".into());
        }
        phone(&p)
    }

    #[test]
    fn which_phone_it_is() {
        assert_eq!(dev("18d1", "4ee1", ":ffff00:", true).map(|p| (p.kind, p.files)), Some((Kind::Android, true)));
        assert_eq!(dev("04e8", "6860", ":060101:0a0000:", false).map(|p| p.files), Some(false));
        assert_eq!(dev("abcd", "0001", ":ff4201:", false).map(|p| p.files), Some(false));
        assert_eq!(dev("05ac", "12a8", ":060101:fffe02:", false).map(|p| p.kind), Some(Kind::Iphone));
        // (a camera, an SSD of a phone maker's, Apple's keyboard, a stick)
        assert_eq!(dev("04a9", "3299", ":060101:", false), None);
        assert_eq!(dev("04e8", "61f5", ":080650:080662:", false), None);
        assert_eq!(dev("05ac", "024f", ":030101:", false), None);
        assert_eq!(dev("0781", "5583", ":080650:", false), None);
    }

    #[test]
    fn the_file_manager_and_what_it_needs() {
        let d = std::env::temp_dir().join(format!("tessera-phonefiles-{}", std::process::id()));
        let put = |p: &str| {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), "").unwrap();
        };
        let both = |m: &str| m == "nautilus" || m == "dolphin";
        assert_eq!(opener(&json!({}), &d, &|_| false).manager, "");
        let o = opener(&json!({}), &d, &both);
        assert_eq!((o.manager.as_str(), o.missing()), ("nautilus", vec!["gvfs-mtp", "gvfs-afc"]));
        put("usr/lib/qt6/plugins/kf6/kio/mtp.so");
        put("usr/lib/qt6/plugins/kf6/kio/afc.so");
        let o = opener(&json!({"desktop": {"fileManager": "dolphin"}}), &d, &both);
        assert_eq!((o.ready(Kind::Android), o.ready(Kind::Iphone), o.missing()), (true, false, vec!["usbmuxd"]));
        put("usr/bin/usbmuxd");
        // (the one that's ready goes before one that isn't)
        let o = opener(&json!({}), &d, &both);
        assert_eq!((o.manager.as_str(), o.missing().len()), ("dolphin", 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn addresses_hold_nothing_a_phone_made_up() {
        let mut p = dev("18d1", "4ee1", ":ffff00:", true).unwrap();
        assert_eq!(address(&p, true).unwrap(), "mtp:udi=/org/kde/solid/udev/sys/devices/pci0000:00/0000:00:14.0/usb1/1-3/");
        assert_eq!(address(&p, false).unwrap(), "mtp://Maker_Phone_A1/");
        p.id = "a/$(id)\" é".into();
        assert_eq!(address(&p, false).unwrap(), "mtp://a%2F%24%28id%29%22%20%C3%A9/");
        p.path = "/devices/../x y".into();
        assert_eq!(address(&p, true), None);
        let mut i = dev("05ac", "12a8", "", false).unwrap();
        assert_eq!(address(&i, true), None);
        i.serial = "000081100011223344556677".into();
        assert_eq!(address(&i, true).unwrap(), "afc://00008110-0011223344556677/");
        i.serial = "a".repeat(40);
        assert_eq!(address(&i, false).unwrap(), format!("afc://{}/", "a".repeat(40)));
        // (gvfs: the address is an argument of the script, not in it)
        let o = Opener { manager: "nautilus".into(), ..Default::default() };
        let c = open_command(&o, "mtp://x/");
        assert!(!c[2].contains("mtp://") && c[4] == "mtp://x/" && c[5] == "nautilus");
    }

    #[test]
    fn the_card_says_what_to_do() {
        let kio = Opener { manager: "dolphin".into(), kio: true, android: true, iphone: false };
        let mtp = dev("18d1", "4ee1", ":ffff00:", true).unwrap();
        assert_eq!(card(&mtp, &kio).1, Some(true));
        assert_eq!(card(&dev("18d1", "4ee7", ":ff4201:", false).unwrap(), &kio), ("Unlock the phone and choose File transfer", None));
        assert_eq!(card(&dev("05ac", "12a8", "", false).unwrap(), &kio).1, Some(false));
        assert_eq!(card(&mtp, &Opener::default()), ("Connected", None));
    }
}

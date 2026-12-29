//! Printers (Rust only, 30 Dec): the printers CUPS has, what waits to print,
//! and adding one from the network, USB or by its address, without a driver
//! (IPP Everywhere, AirPrint). The state and the work are the shell's
//! (host-system's printers.rs: feed.printers); CUPS stays as it is set up.

use super::super::super::model::{Ctx, Opt, Page, Row};
use super::super::accounts::{action, field};
use super::{ask, feed, s};
use serde_json::{json, Value};

/// A printer's line: "Default · Out of paper · 2 documents waiting · Hall"
pub fn printer_detail(p: &Value) -> String {
    let n = p["jobs"].as_i64().unwrap_or(0);
    let trouble = s(&p["trouble"]);
    let state = match p["state"].as_str().unwrap_or("") {
        "stopped" if trouble.is_empty() => "Paused".to_string(),
        "stopped" => format!("Paused: {}", trouble.to_lowercase()),
        _ if !trouble.is_empty() => trouble,
        "printing" => "Printing".into(),
        _ => "Ready".into(),
    };
    let waiting = match n {
        0 => String::new(),
        1 => "1 document waiting".into(),
        n => format!("{n} documents waiting"),
    };
    let default = if p["default"] == true { "Default" } else { "" };
    [default.to_string(), state, waiting, s(&p["location"])].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// What a printer that was found takes, in words
pub fn found_detail(p: &Value, on: bool) -> String {
    let place = [if p["where"] == "usb" { "USB".to_string() } else { "On your network".into() }, s(&p["location"])].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    match p["kind"].as_str().unwrap_or("") {
        "ready" if on => format!("{place} · works without a driver"),
        // (not put in beside a CUPS of your own: it takes USB printers from their makers' drivers)
        "setup" if on => format!("{place} · works without a driver with the package ipp-usb. With it, USB printers you added with their maker's driver stop working until you add them again"),
        "ready" | "setup" => format!("{place} · works without a driver once printing is set up"),
        _ => {
            let driver = s(&p["driver"]);
            let which = if driver.is_empty() { "Look for the printer's name on openprinting.org to see which package has it".to_string() } else { format!("Try the package {driver}") };
            format!("{place} · an older printer that needs its maker's driver. {which}, then add the printer on CUPS' own page.")
        }
    }
}

/// A waiting document's line
pub fn job_detail(j: &Value, printer: &str) -> String {
    let state = match j["state"].as_str().unwrap_or("") {
        "printing" => "Printing",
        "held" => "On hold",
        "stopped" => "Didn't print",
        _ => "Waiting",
    };
    let who = if j["mine"] == true { String::new() } else { s(&j["user"]) };
    [state.to_string(), printer.to_string(), who].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn act(cx: &Ctx, what: &str, args: Vec<Value>) {
    let mut a = vec![json!(what)];
    a.extend(args);
    ask(cx, "printersDo", json!(a));
}

pub fn printers(cx: &mut Ctx, p: &mut Page) {
    let f = feed(cx);
    let pr = &f["printers"];
    let st = &pr["status"];
    let b = |k: &str| st[k].as_bool().unwrap_or(false);
    let known = st.is_object();
    let on = b("on");
    let admin = b("admin");
    let busy = s(&pr["busy"]);
    let idle = busy.is_empty();
    let none = vec![];
    let list = st["printers"].as_array().unwrap_or(&none).clone();
    let jobs = st["jobs"].as_array().unwrap_or(&none).clone();
    let found = pr["found"].as_array().unwrap_or(&none).clone();

    // Setting it up: all of it, or what finding printers still takes
    let run = &f["featureRun"];
    let setting = run["id"] == "printers" && run["state"] == "running";
    let failed = if run["id"] == "printers" && run["state"] == "failed" { s(&run["error"]) } else { String::new() };
    let more = on && !b("mdns") && found.iter().any(|x| x["kind"] == "ready" && x["where"] == "network");
    let set_up = cx.on(|cx, _| ask(cx, "featureSetUp", json!(["printers"])));
    let button = |primary: bool| {
        let o = Opt::new(if setting { "Setting up…" } else { "Set up" }).on(setting).off(f["updatesRunning"].as_bool().unwrap_or(false) && !setting);
        vec![if primary { o.primary() } else { o }]
    };
    let trouble = s(&st["error"]);
    if known && !on && trouble.is_empty() {
        p.group("")
            .footer("Installs CUPS, the usual print system on Linux, and what finds printers on your network and USB. Your printers aren't shared with the network and the firewall stays as it is.")
            .row(Row::new("Set up printing")
                .icon("printer")
                .detail(if failed.is_empty() { "It asks for your password once.".to_string() } else { failed.clone() })
                .tone(if failed.is_empty() { 0 } else { 2 })
                .buttons(button(true), set_up));
    } else if more || !failed.is_empty() {
        p.group("").row(Row::new("Finding printers takes one more part")
            .detail(if failed.is_empty() { "Your printers and their settings stay as they are. It asks for your password once.".to_string() } else { failed.clone() })
            .tone(if failed.is_empty() { 0 } else { 2 })
            .buttons(button(true), set_up));
    }
    if !trouble.is_empty() {
        p.group("").row(Row::new("Printing isn't working").tone(2).detail(format!("{trouble} Restart the computer, or check CUPS' service (cups.service).")));
    }

    let error = s(&pr["error"]);
    let notice = s(&pr["notice"]);
    if !error.is_empty() || !notice.is_empty() {
        p.group("").row(Row::new(if error.is_empty() { "Done" } else { "That didn't work" }).tone(if error.is_empty() { 0 } else { 2 }).detail(if error.is_empty() { notice } else { error }));
    }

    // The printers
    if on {
        let g = p.group("Your printers");
        g.footer(if !admin {
            "Adding, removing and restarting printers takes an administrator of this computer."
        } else if b("remote") {
            "This computer prints through another one (CUPS' client.conf)."
        } else {
            "A printer that stopped keeps its documents: Resume prints them."
        });
        g.row(Row::new("No printers yet").visible(list.is_empty()).detail("Add one below"));
        for x in &list {
            let name = s(&x["name"]);
            let info = s(&x["info"]);
            let is = |w: &str| busy == format!("{w}:{name}");
            let mut whats: Vec<&'static str> = Vec::new();
            let mut opts = Vec::new();
            if x["state"] == "stopped" {
                whats.push("resume");
                opts.push(Opt::new(if is("resume") { "Starting…" } else { "Resume" }).primary().on(is("resume")).off(!admin || !idle));
            }
            whats.push("test");
            opts.push(Opt::new(if is("test") { "Sending…" } else { "Print test page" }).on(is("test")).off(!idle));
            if x["default"] != true {
                whats.push("default");
                opts.push(Opt::new("Make default").on(is("default")).off(!idle));
            }
            whats.push("remove");
            opts.push(Opt::new(if is("remove") { "Removing…" } else { "Remove" }).on(is("remove")).off(!admin || !idle));
            let (n2, i2) = (name.clone(), info.clone());
            let id = cx.on(move |cx, a| {
                let Some(what) = whats.get(a.i.max(0) as usize) else { return };
                if *what == "remove" && !cx.confirmed(&format!("printer:{n2}"), format!("Press Remove again to remove {i2} and what waits to print on it")) {
                    return;
                }
                act(cx, what, vec![json!(n2)]);
            });
            let bad = x["state"] == "stopped" || x["stops"] == true;
            g.row(Row::new(info).icon("printer").detail(printer_detail(x)).tone(if bad { 2 } else { 0 }).buttons(opts, id));
        }
        if !jobs.is_empty() {
            let g = p.group("Waiting to print");
            for j in &jobs {
                let n = j["id"].as_i64().unwrap_or(0);
                let stopped = j["state"] == "stopped";
                let may = j["mine"] == true || admin;
                let printer = list.iter().find(|x| x["name"] == j["printer"]).map_or_else(|| s(&j["printer"]), |x| s(&x["info"]));
                let mut opts = Vec::new();
                if stopped {
                    opts.push(Opt::new("Try again").off(!idle || !may));
                }
                opts.push(Opt::new("Cancel").on(busy == format!("cancel:{n}")).off(!idle || !may));
                let id = cx.on(move |cx, a| act(cx, if stopped && a.i == 0 { "retry" } else { "cancel" }, vec![json!(n)]));
                g.row(Row::new(s(&j["name"])).detail(job_detail(j, &printer)).tone(if stopped { 2 } else { 0 }).buttons(opts, id));
            }
        }
    }

    // Adding one
    let looking = pr["finding"].as_bool().unwrap_or(false);
    let looked = pr["looked"].as_bool().unwrap_or(false);
    let look = cx.on(|cx, _| ask(cx, "printersFind", Value::Null));
    let cups = cx.on(|cx, _| cx.ask("about", "openLink", json!(["http://localhost:631/admin"])));
    let rows: Vec<Row> = found
        .iter()
        .map(|x| {
            let kind = s(&x["kind"]);
            let r = Row::new(s(&x["name"])).icon("printer").detail(found_detail(x, on));
            if kind == "driver" {
                return if on { r.button("Open CUPS", cups.clone()) } else { r };
            }
            if kind != "ready" || !on {
                return r;
            }
            let (uri, args) = (s(&x["uri"]), vec![x["uri"].clone(), x["backup"].clone(), x["name"].clone(), x["location"].clone()]);
            let adding = busy == format!("add:{uri}");
            let id = cx.on(move |cx, _| act(cx, "add", args.clone()));
            r.buttons(vec![Opt::new(if adding { "Adding…" } else { "Add" }).primary().on(adding).off(!admin || !idle)], id)
        })
        .collect();
    let nothing = rows.is_empty();
    let g = p.group("Add a printer");
    g.footer("Most printers made since 2010 work without a driver (AirPrint or IPP Everywhere). A printer on Wi-Fi has to be on the same network as this computer.");
    for r in rows {
        g.row(r);
    }
    g.row(Row::new(if nothing && looked { "No other printers found" } else { "Look for printers" })
        .detail(if looking { "Looking on your network and USB…" } else { "Turn the printer on, and connect it to your network or by USB" })
        .button(if looking { "Looking…" } else { "Look again" }, look)
        .busy(looking));
    if on {
        let adding = busy.starts_with("address:");
        // (Enter alone adds it: leaving the field, Esc too, tried half an address)
        let can = admin && idle;
        let enter = action(move |cx, a| {
            let at = a.s.trim().to_string();
            if can && !at.is_empty() {
                cx.local_set("printerAddress", String::new());
                act(cx, "address", vec![json!(at)]);
            }
        });
        let mut address = field(cx, "printerAddress", "Add by address", "192.168.1.20", 220.0, false, Some(enter));
        if adding {
            address = address.text_value(busy.trim_start_matches("address:"));
        }
        g.row(address
            .detail(if adding { "Asking the printer…" } else { "Its IP address or name, from the printer's own network settings. Press Enter to add it" })
            .enabled(admin && idle));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printers_in_words() {
        assert_eq!(printer_detail(&json!({"default": true, "state": "idle", "jobs": 0, "trouble": "", "location": "Hall"})), "Default · Ready · Hall");
        assert_eq!(printer_detail(&json!({"state": "stopped", "jobs": 2, "trouble": "Out of paper"})), "Paused: out of paper · 2 documents waiting");
        assert_eq!(printer_detail(&json!({"state": "idle", "trouble": "Toner is low"})), "Toner is low");
    }

    #[test]
    fn an_old_printer_says_what_to_do() {
        let d = found_detail(&json!({"where": "usb", "kind": "driver", "driver": "hplip"}), true);
        assert!(d.contains("needs its maker's driver. Try the package hplip"), "{d}");
        assert!(found_detail(&json!({"where": "network", "kind": "driver", "driver": ""}), true).contains("openprinting.org"));
        assert!(found_detail(&json!({"where": "usb", "kind": "setup"}), true).contains("the package ipp-usb"));
        assert!(!found_detail(&json!({"where": "usb", "kind": "setup"}), false).contains("ipp-usb"));
        assert_eq!(found_detail(&json!({"where": "network", "kind": "ready"}), true), "On your network · works without a driver");
    }

    #[test]
    fn documents_in_words() {
        assert_eq!(job_detail(&json!({"state": "stopped", "mine": true}), "Office"), "Didn't print · Office");
        assert_eq!(job_detail(&json!({"state": "waiting", "mine": false, "user": "sam"}), "Office"), "Waiting · Office · sam");
    }
}

//! "Your usual setups" under the search field (24 Dec): the host's list
//! (`setups.offer`, wm/setups.rs) and what a click asks for.

use super::ui;
use serde_json::{json, Value};
use slint::{Model, ModelRc, VecModel};
use tessera_core::services::bridge::ShellState;
use tessera_core::wayland::State;
use tessera_core::wm;

/// The setups to show: (id, name)
fn offered(offer: &Value) -> Vec<(i32, String)> {
    offer.as_array().map(|a| a.iter().filter_map(|s| Some((s["id"].as_i64()? as i32, s["name"].as_str().filter(|n| !n.is_empty())?.to_string()))).collect()).unwrap_or_default()
}

/// The clicks: to the host straight away (the Overview closes for a setup)
pub fn wire(ui: &ui::OverviewPanel) {
    ui.on_setup_open(|id| {
        wm::ask("panels.closeOpen", json!([]));
        wm::ask("tiling.openSetup", json!([id]));
    });
    ui.on_setup_save(|id| wm::ask("tiling.saveSetup", json!([id])));
}

/// The list into a window, when it's another
pub fn show(st: &State, ui: &ui::OverviewPanel) {
    let now: Vec<ui::OvSetup> = st.shell.get::<ShellState>().map(|s| offered(s.get("setups.offer"))).unwrap_or_default().into_iter().map(|(id, name)| ui::OvSetup { id, name: name.into() }).collect();
    if !ui.get_setups().iter().eq(now.iter().cloned()) {
        ui.set_setups(ModelRc::new(VecModel::from(now)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hosts_list_is_read() {
        let v = json!([{"id": 3, "name": "Code and Firefox", "apps": ["code", "firefox"], "display": "Built-in"}, {"id": 4, "name": ""}, {"name": "x"}]);
        assert_eq!(offered(&v), vec![(3, "Code and Firefox".to_string())]);
        assert!(offered(&Value::Null).is_empty());
    }
}

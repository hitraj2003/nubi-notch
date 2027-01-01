//! The tiles a phone gets and taps: only those that work from afar. A tap goes the same way as one in the notch.
use super::{actions, layout, toggles, Controls, CATALOG};
use crate::host::{Stage, BUSY};
use crate::{ControlsData, ToolsData};
use serde_json::{json, Value};
use slint::ComponentHandle;
use std::time::{Duration, Instant};

/// Reading the toggles is work for Windows, so it is done less often than for the open tab.
const READ: Duration = Duration::from_secs(5);

impl Controls {
    pub(crate) fn show_phone(&mut self) -> Vec<Value> {
        let now = Instant::now();
        if now >= self.phone_read {
            self.phone_read = now + READ;
            let _ = self.toggle_commands.send(toggles::Command::Refresh);
        }
        CATALOG.iter().filter_map(|tile| self.phone_tile(tile)).collect()
    }

    /// None: it does not work on this PC, or someone has to be there. The person's own apps are never offered.
    fn phone_kind(&self, id: &str) -> Option<&'static str> {
        let works = || self.toggles.get(id).is_some_and(|toggle| toggle.available);
        match id {
            "vol" => self.system.volume.map(|_| "level"),
            "bri" => self.system.brightness.map(|_| "level"),
            "batt" => self.system.battery.map(|_| "info"),
            "lock" | "sleep" => Some("press"),
            "project" => works().then_some("press"),
            "awake" => Some("toggle"),
            "wifi" | "bt" | "air" | "hot" | "share" | "focus" | "night" | "dark" | "micmute" => works().then_some("toggle"),
            _ => None,
        }
    }

    fn phone_tile(&self, tile: &layout::Tile) -> Option<Value> {
        let kind = self.phone_kind(tile.id)?;
        let level = || self.levels.values.get(tile.id).map(|value| value.round() as u32);
        let (on, value, detail) = match tile.id {
            "vol" => (None, level(), self.levels.muted.then(|| "Muted".into())),
            "bri" => (None, level(), None),
            "batt" => (None, self.system.battery.map(|battery| battery.percent.into()), self.system.battery.map(|battery| format!("{}%, {}", battery.percent, battery.detail()))),
            // The time that is left would change every second.
            "awake" => (Some(self.on(tile.id)), None, None),
            "project" => (None, None, Some(self.sub(tile.id))),
            _ if kind == "press" => (None, None, None),
            _ => (Some(self.on(tile.id)), None, Some(self.sub(tile.id))),
        };
        Some(json!({ "id": tile.id, "name": tile.name, "kind": kind, "on": on, "value": value, "detail": detail }))
    }
}

/// `set` and `press`. The text is for "What it did today".
pub(crate) fn act(stage: &Stage, action: &Value) -> Result<Option<String>, String> {
    let id = action["tile"].as_str().unwrap_or_default();
    let (tile, kind, mut on) = {
        let controls = stage.controls.try_borrow().map_err(|_| BUSY)?;
        let tile = CATALOG.iter().find(|tile| tile.id == id).ok_or("The PC does not know this tile")?;
        (tile, controls.phone_kind(id).ok_or_else(|| format!("{} does not work on this PC now", tile.name))?, controls.on(id))
    };
    if id == "awake" {
        on = stage.ui.global::<ToolsData>().get_awake_active();
    }
    let data = stage.ui.global::<ControlsData>();
    match (action["do"].as_str().unwrap_or_default(), kind) {
        ("set", "toggle") => {
            let wanted = action["on"].as_bool().ok_or("On or off?")?;
            if wanted == on {
                return Ok(None);
            }
            data.invoke_toggle(id.into());
            Ok(Some(format!("Turned {} {}", if wanted { "on" } else { "off" }, tile.name)))
        }
        ("set", "level") => {
            let value = action["value"].as_f64().ok_or("Which level?")?;
            data.invoke_set_value(id.into(), value.clamp(0., 100.) as f32);
            Ok(None)
        }
        ("press", "press") => match id {
            "lock" => actions::run(id).then(|| Some("Locked this PC".into())).ok_or_else(|| "Windows did not lock".into()),
            "sleep" => {
                // Windows sleeps before it returns: the answer goes first.
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_secs(1));
                    actions::run("sleep");
                });
                Ok(Some("Put this PC to sleep".into()))
            }
            _ => {
                data.invoke_toggle(id.into());
                Ok(Some("Changed the second screen".into()))
            }
        },
        _ => Err(format!("{} cannot do this", tile.name)),
    }
}

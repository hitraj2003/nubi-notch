//! Panel drafts are field patches, so a save cannot overwrite unrelated host changes.
use crate::{FieldChoice, PanelField};
use nubi_core::settings::Settings;
use serde_json::{json, Value};
use slint::{ModelRc, SharedString, VecModel};
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone)]
pub struct Draft {
    baseline: Value,
    edits: BTreeMap<String, Value>,
}
impl Draft {
    pub fn new(settings: &Settings) -> Self {
        Self {
            baseline: serde_json::to_value(settings).unwrap(),
            edits: BTreeMap::new(),
        }
    }
    pub fn dirty(&self) -> bool {
        !self.edits.is_empty()
    }
    pub fn value(&self, key: &str) -> Value {
        self.edits.get(key).unwrap_or(&self.baseline[key]).clone()
    }
    pub fn saved(&self, key: &str) -> Value {
        self.baseline[key].clone()
    }
    pub fn edit(&mut self, key: &str, value: Value) {
        if self.baseline[key] == value {
            self.edits.remove(key);
        } else {
            self.edits.insert(key.into(), value);
        }
    }
    pub fn rebase(&mut self, current: &Settings) {
        self.baseline = serde_json::to_value(current).unwrap();
        self.edits.retain(|key, value| self.baseline[key] != *value);
    }
    pub fn merged(&self, current: &Settings) -> Result<Settings, String> {
        let mut value = serde_json::to_value(current).unwrap();
        for (key, edit) in &self.edits {
            value[key] = edit.clone();
        }
        let settings: Settings = serde_json::from_value(value).map_err(|e| e.to_string())?;
        validate(&settings)?;
        Ok(settings)
    }
    pub fn edit_text(&mut self, key: &str, text: &str) -> Result<(), String> {
        let value = match key {
            "takeover_secs" | "request_popup_secs" | "notch_solid" | "monitor" | "quiet_start_min" | "quiet_end_min" => {
                json!(text.parse::<u32>().map_err(|_| "Type a whole number")?)
            }
            "quiet_start" | "quiet_end" => {
                if text.is_empty() {
                    Value::Null
                } else {
                    json!(text.parse::<u8>().map_err(|_| "Choose an hour")?)
                }
            }
            _ if self.baseline[key].is_boolean() => json!(text == "true"),
            _ => json!(text),
        };
        self.edit(key, value);
        Ok(())
    }
    pub fn choice(&mut self, key: &str, item: &str) -> Result<(), String> {
        let mut values = self.value(key).as_array().cloned().unwrap_or_default();
        let item = if key == "work_days" {
            json!(item.parse::<u8>().map_err(|_| "Invalid weekday")?)
        } else {
            json!(item)
        };
        if values.contains(&item) {
            values.retain(|v| *v != item);
        } else {
            values.push(item);
        }
        self.edit(key, json!(values));
        Ok(())
    }
    pub fn date(&mut self, key: &str, date: &str, remove: bool) -> Result<(), String> {
        if !["holidays", "half_days"].contains(&key) {
            return Err("Invalid date list".into());
        }
        chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| "Choose a valid date")?;
        let mut values = self.value(key).as_array().cloned().unwrap_or_default();
        if remove {
            values.retain(|v| v.as_str() != Some(date));
        } else {
            if values.iter().any(|v| v.as_str() == Some(date)) {
                return Err(format!("{date} is already in the list"));
            }
            if values.len() >= 366 {
                return Err("The list is full (366 days)".into());
            }
            values.push(json!(date));
            values.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        self.edit(key, json!(values));
        Ok(())
    }
}

pub fn validate(settings: &Settings) -> Result<(), String> {
    if !(3..=95).contains(&settings.takeover_secs) {
        return Err("The terminal can ask after 3 to 95 seconds".into());
    }
    if settings.request_popup_secs > 120 {
        return Err("A request can close after up to 120 seconds".into());
    }
    if settings.quiet_start.is_some_and(|v| v > 23) || settings.quiet_end.is_some_and(|v| v > 23) {
        return Err("Pick quiet hours between 00:00 and 23:59".into());
    }
    let at = &settings.daily_at;
    if !at.is_empty() && (at.len() != 5 || chrono::NaiveTime::parse_from_str(at, "%H:%M").is_err()) {
        return Err("Pick a time from 00:00 to 23:59".into());
    }
    crate::tray::parse_shortcuts(settings).map(|_| ())
}

pub struct Spec {
    pub pane: i32,
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub section: &'static str,
    pub kind: &'static str,
    pub options: &'static [(&'static str, &'static str)],
}
type Clock = Option<(i32, i32)>;
/// Both ends of the quiet hours as hour and minute, each if it is set.
pub fn quiet_hours(value: impl Fn(&str) -> Value) -> (Clock, Clock) {
    let read = |key: &str| Some((value(key).as_i64()? as i32, value(&format!("{key}_min")).as_i64().unwrap_or(0) as i32));
    (read("quiet_start"), read("quiet_end"))
}
/// "ctrl+shift+arrowleft" as the words on the keys.
pub fn key_names(shortcut: &str) -> Vec<String> {
    shortcut
        .split('+')
        .filter(|part| !part.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".into(),
            "super" | "meta" => "Win".into(),
            "arrowleft" => "←".into(),
            "arrowright" => "→".into(),
            "arrowup" => "↑".into(),
            "arrowdown" => "↓".into(),
            "escape" => "Esc".into(),
            "pageup" => "Page Up".into(),
            "pagedown" => "Page Down".into(),
            "backquote" => "`".into(),
            "backslash" => "\\".into(),
            "bracketleft" => "[".into(),
            "bracketright" => "]".into(),
            "comma" => ",".into(),
            "equal" => "=".into(),
            "minus" => "-".into(),
            "period" => ".".into(),
            "quote" => "'".into(),
            "semicolon" => ";".into(),
            "slash" => "/".into(),
            _ => {
                let mut letters = part.chars();
                letters.next().map(|first| first.to_uppercase().to_string() + letters.as_str()).unwrap_or_default()
            }
        })
        .collect()
}
macro_rules! field {
    ($p:expr,$k:expr,$l:expr,$d:expr,$s:expr,$t:expr,$o:expr) => {
        Spec {
            pane: $p,
            key: $k,
            label: $l,
            description: $d,
            section: $s,
            kind: $t,
            options: $o,
        }
    };
}
const THEMES: &[(&str, &str)] = &[("light", "Light"), ("dark", "Dark"), ("system", "Like Windows")];
const ACCENTS: &[(&str, &str)] = &[
    ("yellow", "Yellow"),
    ("terracotta", "Terracotta"),
    ("blue", "Blue"),
    ("green", "Green"),
    ("violet", "Violet"),
    ("black", "Ink"),
];
pub const SPECS: &[Spec] = &[
    field!(0,"providers","Show","","","select", &[("both","Claude and Codex"),("claude","Claude"),("codex","Codex")]),
    field!(0,"auto_start","Open Nubi when I sign in","","","bool", &[]),
    field!(0,"auto_update","Download updates for me","Nubi asks before it installs","","bool", &[]),
    field!(0,"agents_hotkey","Open the Agents window","What each terminal is doing, in a window of its own","","shortcut", &[]),
    field!(0,"notch_hotkey","Open the notch","Press the same keys again to close it","","shortcut", &[]),
    field!(0,"launch_hotkey","Open Claude or Codex in a folder","Press the keys while a folder is open","","shortcut", &[]),
    // Pane -1: a value without a row of its own; another row shows and edits it.
    field!(-1,"launcher_enabled","","","","bool", &[]),
    field!(-1,"monitor","","","","monitor", &[]),
    field!(-1,"quiet_end","","","","hour", &[]),
    field!(1,"edge","Where the notch sits","Click a side of the screen","Notch","place", &[("top","Top"),("right","Right"),("left","Left"),("bottom","Bottom")]),
    field!(1,"follow_screen","Follow the screen I'm using","The notch, its messages and Nubi's windows","","bool", &[]),
    field!(1,"apps_follow","Open new windows there too","Windows of other apps","","bool", &[]),
    field!(1,"notch_on_hover","Shrink to a thin line when I'm not using it","","","bool", &[]),
    field!(1,"notch_theme","Look","","","theme", THEMES),
    field!(1,"notch_surface","Surface","For the notch, its messages and the Agents window","","surface", crate::surface::SURFACES),
    field!(1,"notch_own","Surface color","","","own", crate::surface::OWN),
    field!(1,"notch_solid","See-through","How much shows through the notch","","solid", &[]),
    field!(1,"notch_accent","Color","","","accent", ACCENTS),
    field!(1,"theme","Look","","This window","theme", THEMES),
    field!(1,"accent","Color","","","accent", ACCENTS),
    field!(1,"reduce_motion","Less movement","Things fade instead of sliding","More","bool", &[]),
    field!(1,"lyrics_online","Find lyrics online","Sends the song's title, artist, album and length to lrclib.net","","bool", &[]),
    field!(4,"sounds","Play sounds","","","bool", &[]),
    field!(4,"notifications_inside_notch","Always show alerts in the notch","Even in full screen","","bool", &[]),
    field!(4,"toast_when_fullscreen","In full screen, use Windows notifications","","","bool", &[]),
    field!(4,"quiet_start","Quiet hours","","Do not disturb","hour", &[]),
    field!(4,"follow_quiet_time","Stay quiet when Windows is","During Windows Focus or its own Do not disturb","","bool", &[]),
    field!(4,"dnd_hotkey","Keys for Do not disturb","","","shortcut", &[]),
    field!(4,"questions_mode","Answer Claude's questions in Nubi","","When an agent asks","select", &[("off","No"),("system","Pick an answer"),("full","Pick or type")]),
    field!(4,"takeover_secs","Ask in the terminal after","","","number", &[]),
    field!(4,"request_popup_secs","Close a request after","It still waits for you in the notch","","number", &[]),
    field!(4,"warn_stuck","Tell me when an agent seems stuck","The same step keeps failing, or nothing happens for a while","","bool", &[]),
    field!(4,"warn_limit","Tell me when a limit will not last","","","bool", &[]),
    field!(4,"away_card","Sum up what I missed","When you unlock the PC or come back to it","","bool", &[]),
    field!(4,"daily_at","Daily summary at","Nubi shows what you did, and you choose what goes in","","clock", &[]),
    field!(4,"remember_day","Remember my day for the summary","Kept on this PC for 90 days","","bool", &[]),
];
pub fn text(value: &Value) -> String {
    value.as_str().map(str::to_owned).unwrap_or_else(|| {
        if value.is_null() {
            String::new()
        } else {
            value.to_string()
        }
    })
}
pub fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(rows)).into()
}
/// A row that means nothing with the other choices takes no space.
pub fn offered(key: &str, draft: &Draft, screens: usize) -> bool {
    let surface = text(&draft.value("notch_surface"));
    match key {
        "follow_screen" | "apps_follow" => screens > 1,
        "notch_own" => surface == "color",
        "notch_solid" => matches!(surface.as_str(), "fade" | "clear" | "acrylic"),
        _ => true,
    }
}
pub fn row(spec: &Spec, draft: &Draft, monitors: &[String]) -> PanelField {
    let value = draft.value(spec.key);
    let string = text(&value);
    let mut options: Vec<_> = spec
        .options
        .iter()
        .map(|(_, label)| SharedString::from(*label))
        .collect();
    let selected = spec
        .options
        .iter()
        .position(|(key, _)| *key == string)
        .unwrap_or(0) as i32;
    if spec.kind == "shortcut" {
        options = key_names(&string).into_iter().map(Into::into).collect();
    }
    let choices = if spec.kind == "place" {
        // A screen that is gone puts the notch on the first one.
        let saved = draft.value("monitor").as_u64().unwrap_or(0) as usize;
        let here = if saved < monitors.len() { saved } else { 0 };
        // With a notch that follows, only the side is left to pick: one picture stands for every screen.
        let follows = draft.value("follow_screen") == true;
        monitors
            .iter()
            .enumerate()
            .filter(|(index, _)| !follows || *index == here)
            .map(|(index, name)| FieldChoice {
                value: index.to_string().into(),
                label: name.as_str().into(),
                selected: index == here,
            })
            .collect()
    } else if spec.kind == "dates" {
        value
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| FieldChoice {
                value: text(v).into(),
                label: text(v).into(),
                selected: true,
            })
            .collect()
    } else {
        spec.options
            .iter()
            .map(|(key, label)| FieldChoice {
                value: (*key).into(),
                label: (*label).into(),
                selected: value
                    .as_array()
                    .is_some_and(|list| list.iter().any(|v| text(v) == *key)),
            })
            .collect()
    };
    // One idea, one switch: quiet hours are on only when both ends are set and differ.
    let quiet = quiet_hours(|key| draft.value(key));
    let quiet_on = quiet.0.is_some() && quiet.1.is_some() && quiet.0 != quiet.1;
    let (end_hour, end_minute) = quiet.1.unwrap_or_default();
    let (hour, minute) = if spec.kind == "hour" {
        quiet.0.unwrap_or_default()
    } else {
        string
            .split_once(':')
            .and_then(|(h, m)| Some((h.parse().ok()?, m.parse().ok()?)))
            .unwrap_or((0, 0))
    };
    let mut minutes: Vec<_> = (0..60).step_by(5).collect();
    if !minutes.contains(&minute) {
        minutes.push(minute);
        minutes.sort();
    }
    let minute_index = minutes.iter().position(|v| *v == minute).unwrap_or(0) as i32;
    PanelField {
        key: spec.key.into(),
        label: spec.label.into(),
        description: spec.description.into(),
        section: spec.section.into(),
        kind: spec.kind.into(),
        value: string.clone().into(),
        checked: match spec.kind {
            "hour" => quiet_on,
            "clock" => !string.is_empty(),
            "shortcut" => !string.is_empty() && (spec.key != "launch_hotkey" || draft.value("launcher_enabled") == true),
            _ => value.as_bool().unwrap_or(false),
        },
        selected,
        options: model(options),
        choices: model(choices),
        minimum: match spec.key { "takeover_secs" => 3, "notch_solid" => i32::from(*crate::surface::SOLID.start()), _ => 0 },
        maximum: match spec.key { "takeover_secs" => 95, "notch_solid" => i32::from(*crate::surface::SOLID.end()), _ => 120 },
        number: value.as_i64().unwrap_or(0) as i32,
        hour,
        minute,
        end_hour,
        end_minute,
        enabled: match spec.key {
            "toast_when_fullscreen" => draft.value("notifications_inside_notch") != true,
            _ => true,
        },
        error: SharedString::default(),
        first: false,
        last: false,
        hours: model((0..24).map(|h| format!("{h:02}").into()).collect()),
        minutes: model(
            minutes
                .into_iter()
                .map(|m| format!("{m:02}").into())
                .collect(),
        ),
        minute_index,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_patches_preserve_untouched_and_concurrent_host_updates() {
        let original: Settings = serde_json::from_str("{}").unwrap();
        assert!(!original.notifications_inside_notch);
        let mut draft = Draft::new(&original);
        draft.edit("sounds", json!(false));
        draft.edit_text("notifications_inside_notch", "true").unwrap();
        let mut concurrent = original.clone();
        concurrent.notch_along = 0.73;
        concurrent.launch_hotkey = "ctrl+shift+y".into();
        let merged = draft.merged(&concurrent).unwrap();
        assert!(!merged.sounds);
        assert!(merged.notifications_inside_notch);
        assert_eq!(merged.notch_along, 0.73);
        assert_eq!(merged.launch_hotkey, "ctrl+shift+y");
        draft.rebase(&concurrent);
        assert_eq!(draft.value("launch_hotkey"), "ctrl+shift+y");
        assert!(draft.dirty());
    }
    #[test]
    fn validates_numbers_and_shortcuts() {
        let mut draft = Draft::new(&Settings::default());
        draft.edit("takeover_secs", json!(1));
        assert!(draft.merged(&Settings::default()).is_err());
        draft.edit("takeover_secs", json!(30));
        draft.edit_text("launch_hotkey", "ctrl+alt+d").unwrap();
        assert!(draft.merged(&Settings::default()).is_err());
        draft.edit_text("launch_hotkey", "ctrl+shift+y").unwrap();
        assert!(draft.merged(&Settings::default()).is_ok());
    }
}

//! When a usage limit runs out, if the work goes on as it does now.
use crate::state::Window;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

const HOUR_MS: u64 = 3_600_000;
/// This long without more use is a pause.
const IDLE_MS: u64 = 30 * 60_000;
/// Before this a week says nothing: its first days were off by up to three times.
const WEEK_SAYS_S: i64 = 3 * 86_400;
/// Percent used. Below it, "runs out" came true in one of three windows; above it, in two of three.
pub const LIKELY: f64 = 60.;
/// Running out this close to the reset does not matter.
const MARGIN_S: i64 = 5 * 60;
/// Within one window use only grows. A smaller step down is rounding or a late report, a larger one a real reset.
const DROP: f64 = 5.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Forecast {
    /// Unix seconds.
    RunsOut(i64),
    Lasts,
    Unknown,
}

#[derive(Default, Serialize, Deserialize)]
struct Track {
    resets_at: i64,
    /// Time in ms and percent used: the whole five-hour window for its graph, the last hour for the others.
    readings: VecDeque<(u64, f64)>,
}

#[derive(Default)]
pub struct Pace {
    tracks: BTreeMap<String, Track>,
    warned: BTreeMap<String, i64>,
    /// Readings that are not in the file yet.
    unsaved: bool,
}

fn path() -> std::path::PathBuf {
    crate::settings::data_dir().join("usage_history.json")
}
pub fn save(text: &str) {
    let _ = std::fs::create_dir_all(crate::settings::data_dir());
    let new = path().with_extension("json.tmp");
    let _ = std::fs::write(&new, text).and_then(|_| std::fs::rename(&new, path()));
}
pub fn load() -> String {
    std::fs::read_to_string(path()).unwrap_or_default()
}

fn id(provider: &str, window: &Window) -> String {
    format!("{provider}:{}", window.label)
}
fn same_window(a: i64, b: i64) -> bool {
    (a - b).abs() < 600 // Providers move the reset by a few seconds between readings.
}

impl Pace {
    /// The readings as text, when there are new ones since the last call.
    pub fn unsaved(&mut self) -> Option<String> {
        std::mem::take(&mut self.unsaved).then(|| serde_json::to_string(&self.tracks).ok()).flatten()
    }
    /// Readings from before a restart. What was read since then stays.
    pub fn restore(&mut self, text: &str) {
        for (id, track) in serde_json::from_str::<BTreeMap<String, Track>>(text).unwrap_or_default() {
            self.tracks.entry(id).or_insert(track);
        }
    }

    /// Every open terminal reports what it saw last, and an idle one repeats old numbers: a window that
    /// has ended, or less use than is known. Those are replaced with what is known.
    pub fn current(&self, provider: &str, mut windows: Vec<Window>, now_ms: u64) -> Vec<Window> {
        let now = (now_ms / 1000) as i64;
        for window in &mut windows {
            let Some(track) = self.tracks.get(&id(provider, window)).filter(|track| track.resets_at > now) else { continue };
            let (Some(at), Some((_, used))) = (window.resets_at, track.readings.back()) else { continue };
            if at <= now || (same_window(at, track.resets_at) && window.used_percent < *used) {
                window.resets_at = Some(track.resets_at);
                window.used_percent = *used;
            }
        }
        windows
    }

    pub fn note(&mut self, provider: &str, windows: &[Window], now_ms: u64) {
        for window in windows {
            let Some(resets_at) = window.resets_at else { continue };
            let track = self.tracks.entry(id(provider, window)).or_default();
            let down = track.readings.back().map_or(0., |(_, used)| used - window.used_percent);
            if !same_window(track.resets_at, resets_at) || down >= DROP {
                track.readings.clear();
            } else if down > 0. {
                continue;
            }
            track.resets_at = resets_at;
            if track.readings.back().is_none_or(|(at, used)| *used != window.used_percent || now_ms.saturating_sub(*at) >= 60_000) {
                track.readings.push_back((now_ms, window.used_percent));
                self.unsaved = true;
            }
            let keep = if window.label == "5h" { 5 * HOUR_MS } else { HOUR_MS };
            while track.readings.front().is_some_and(|(at, _)| now_ms.saturating_sub(*at) > keep) {
                track.readings.pop_front();
            }
        }
    }

    /// Time in ms and percent used, oldest first. Only since Nubi was started.
    pub fn readings(&self, provider: &str, window: &Window) -> Vec<(u64, f64)> {
        self.tracks.get(&id(provider, window)).filter(|track| window.resets_at.is_some_and(|at| same_window(track.resets_at, at))).map(|track| track.readings.iter().copied().collect()).unwrap_or_default()
    }

    /// Percent used when the window ends, if the work goes on as it does now.
    pub fn at_reset(&self, provider: &str, window: &Window, now_ms: u64) -> Option<f64> {
        let left = window.resets_at? - (now_ms / 1000) as i64;
        self.per_second(provider, window, now_ms).map(|rate| (window.used_percent + rate * left as f64).min(100.))
    }

    pub fn forecast(&self, provider: &str, window: &Window, now_ms: u64) -> Forecast {
        let now = (now_ms / 1000) as i64;
        let (Some(per_second), Some(resets_at)) = (self.per_second(provider, window, now_ms), window.resets_at) else {
            return Forecast::Unknown;
        };
        // Nothing is used: the division has no answer, and the limit lasts.
        if per_second <= 0. {
            return Forecast::Lasts;
        }
        let out = now + ((100. - window.used_percent) / per_second) as i64;
        if out < resets_at - MARGIN_S { Forecast::RunsOut(out) } else { Forecast::Lasts }
    }

    /// Percent per second. None when there is too little to go on.
    fn per_second(&self, provider: &str, window: &Window, now_ms: u64) -> Option<f64> {
        let now = (now_ms / 1000) as i64;
        let resets_at = window.resets_at.filter(|at| *at > now)?;
        if window.used_percent >= 100. {
            return None;
        }
        let short = window.label == "5h";
        let span = if short { 5 * 3600 } else if window.label.starts_with("7d") { 7 * 86_400 } else { return None };
        let elapsed = now - (resets_at - span);
        let enough = if short { elapsed >= span / 10 && window.used_percent >= 5. } else { elapsed >= WEEK_SAYS_S || window.used_percent >= LIKELY };
        if !enough || elapsed <= 0 {
            return None;
        }
        // Nothing gained for a while: nobody works, so nothing runs out.
        let idle = short && self.tracks.get(&id(provider, window)).filter(|track| same_window(track.resets_at, resets_at)).is_some_and(|track| {
            track.readings.iter().rev().find(|(at, _)| now_ms.saturating_sub(*at) >= IDLE_MS).is_some_and(|(_, used)| window.used_percent <= *used)
        });
        // The average since the window began. Replayed over 69 real windows it came closer than the pace of the
        // last hour, and it does not swing with each burst of work (DECISIONS, 2026-12-28).
        Some(if idle { 0. } else { window.used_percent / elapsed as f64 })
    }

    /// True once per limit window: the five-hour limit is well used and will not last.
    pub fn should_warn(&mut self, provider: &str, window: &Window, now_ms: u64) -> Option<i64> {
        let Forecast::RunsOut(out) = self.forecast(provider, window, now_ms) else { return None };
        let resets_at = window.resets_at?;
        if window.label != "5h" || window.used_percent < LIKELY || resets_at - out < 600 {
            return None;
        }
        let warned = self.warned.entry(id(provider, window)).or_default();
        if same_window(*warned, resets_at) {
            return None;
        }
        *warned = resets_at;
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW_S: i64 = 1_800_000_000;
    const NOW: u64 = NOW_S as u64 * 1000;
    fn window(label: &str, used: f64, resets_in: i64) -> Window {
        Window { id: label.into(), label: label.into(), used_percent: used, resets_at: Some(NOW_S + resets_in) }
    }
    const MIN: u64 = 60_000;

    #[test]
    fn the_average_decides_and_a_burst_does_not_swing_it() {
        let mut pace = Pace::default();
        // 75% in 3 hours: 1 more hour, and the reset is 2 hours away.
        let now = window("5h", 75., 7200);
        for used in [40., 60., 74.] {
            pace.note("claude", &[window("5h", used, 7200)], NOW - 20 * MIN + used as u64);
            assert_eq!(pace.forecast("claude", &now, NOW), Forecast::RunsOut(NOW_S + 3600), "how it got there does not matter");
        }
        assert_eq!(pace.should_warn("claude", &now, NOW), Some(NOW_S + 3600));
        assert_eq!(pace.should_warn("claude", &now, NOW), None, "once per window");
        // The reset comes first.
        assert_eq!(pace.forecast("claude", &window("5h", 60., 3000), NOW), Forecast::Lasts);
        // Below 60% it may run out, but that is no reason to interrupt.
        let early = window("5h", 50., 12_000);
        assert!(matches!(pace.forecast("codex", &early, NOW), Forecast::RunsOut(_)));
        assert_eq!(pace.should_warn("codex", &early, NOW), None);
        // Nobody works any more; then the work goes on.
        pace.note("claude", std::slice::from_ref(&now), NOW);
        assert_eq!(pace.forecast("claude", &now, NOW + 31 * MIN), Forecast::Lasts);
        assert_eq!(pace.at_reset("claude", &now, NOW + 31 * MIN), Some(75.));
        assert!(matches!(pace.forecast("claude", &window("5h", 90., 7200), NOW + 31 * MIN), Forecast::RunsOut(_)));
    }

    #[test]
    fn a_young_week_says_nothing() {
        let pace = Pace::default();
        let day = 86_400;
        assert_eq!(pace.forecast("claude", &window("7d", 40., 6 * day), NOW), Forecast::Unknown);
        assert_eq!(pace.forecast("claude", &window("7d", 65., 6 * day), NOW), Forecast::RunsOut(NOW_S + 46_523), "much of it is gone already");
        assert!(matches!(pace.forecast("claude", &window("7d", 50., 4 * day), NOW), Forecast::RunsOut(_)));
    }

    #[test]
    fn what_was_used_stays_through_old_reports_and_a_restart() {
        let mut pace = Pace::default();
        for (used, ago) in [(20., 60), (35., 40), (35.4, 39), (76., 5)] {
            pace.note("claude", &[window("5h", used, 7200)], NOW - ago * MIN);
        }
        let marks = pace.readings("claude", &window("5h", 76., 7200));
        assert_eq!(marks.iter().map(|(_, used)| *used).collect::<Vec<_>>(), [20., 35., 35.4, 76.]);
        // An idle terminal: less use in this window, then a window that has ended.
        for old in [window("5h", 35., 7200), window("5h", 90., -600)] {
            let shown = pace.current("claude", vec![old], NOW);
            assert_eq!((shown[0].used_percent, shown[0].resets_at), (76., Some(NOW_S + 7200)));
            pace.note("claude", &shown, NOW - 4 * MIN - 30_000);
        }
        pace.note("claude", &[window("5h", 75.6, 7200)], NOW); // The other source rounds in its own way.
        assert_eq!(pace.readings("claude", &window("5h", 76., 7200)), marks);

        let text = pace.unsaved().unwrap();
        assert!(pace.unsaved().is_none(), "nothing new to save");
        let mut again = Pace::default();
        again.restore(&text);
        assert_eq!(again.readings("claude", &window("5h", 76., 7200)), marks);
        again.restore("not json");
        // More use, another account and a new window are news, not old reports.
        for news in [window("5h", 77., 7200), window("5h", 3., 9000), window("5h", 1., 18_000)] {
            assert_eq!(again.current("claude", vec![news.clone()], NOW)[0].used_percent, news.used_percent);
        }
        again.note("claude", &[window("5h", 2., 7200)], NOW); // The limit was reset early.
        assert_eq!(again.readings("claude", &window("5h", 2., 7200)), [(NOW, 2.)]);
    }

    #[test]
    fn a_first_reading_uses_the_average_and_a_new_window_starts_over() {
        let mut pace = Pace::default();
        // 3 of 5 hours gone, 75% used.
        assert_eq!(pace.forecast("claude", &window("5h", 75., 7200), NOW), Forecast::RunsOut(NOW_S + 3600));
        assert_eq!(pace.forecast("claude", &window("5h", 30., 7200), NOW), Forecast::Lasts);
        assert_eq!(pace.forecast("claude", &window("5h", 20., 17_000), NOW), Forecast::Unknown, "too early to say");
        assert_eq!(pace.forecast("claude", &window("7d", 90., 3 * 86_400), NOW), Forecast::RunsOut(NOW_S + 38_400));
        assert_eq!(pace.should_warn("claude", &window("7d", 90., 3 * 86_400), NOW), None);
        assert_eq!(pace.forecast("claude", &window("5h", 100., 7200), NOW), Forecast::Unknown);
        assert_eq!(pace.forecast("claude", &window("30d", 50., 7200), NOW), Forecast::Unknown);
        assert_eq!(pace.forecast("claude", &Window { resets_at: None, ..window("5h", 50., 0) }, NOW), Forecast::Unknown);
        pace.note("claude", &[window("5h", 90., 60)], NOW - 20 * MIN);
        pace.note("claude", &[window("5h", 2., 17_000)], NOW);
        assert_eq!(pace.tracks["claude:5h"].readings.len(), 1);
    }
}

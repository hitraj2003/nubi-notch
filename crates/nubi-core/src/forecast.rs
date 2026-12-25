//! When a usage limit runs out, if the work goes on as it does now.
use crate::state::Window;
use std::collections::{BTreeMap, VecDeque};

const HOUR_MS: u64 = 3_600_000;
/// Readings closer than this say more about rounding than about pace.
const SHORT_MS: u64 = 10 * 60_000;
/// Running out this close to the reset does not matter.
const MARGIN_S: i64 = 5 * 60;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Forecast {
    /// Unix seconds.
    RunsOut(i64),
    Lasts,
    Unknown,
}

#[derive(Default)]
struct Track {
    resets_at: i64,
    /// Time in ms and percent used: the whole five-hour window for its graph, the last hour for the others.
    readings: VecDeque<(u64, f64)>,
}

#[derive(Default)]
pub struct Pace {
    tracks: BTreeMap<String, Track>,
    warned: BTreeMap<String, i64>,
}

fn id(provider: &str, window: &Window) -> String {
    format!("{provider}:{}", window.label)
}
fn same_window(a: i64, b: i64) -> bool {
    (a - b).abs() < 600 // Providers move the reset by a few seconds between readings.
}

impl Pace {
    pub fn note(&mut self, provider: &str, windows: &[Window], now_ms: u64) {
        for window in windows {
            let Some(resets_at) = window.resets_at else { continue };
            let track = self.tracks.entry(id(provider, window)).or_default();
            if !same_window(track.resets_at, resets_at) || track.readings.back().is_some_and(|(_, used)| window.used_percent < *used) {
                track.readings.clear();
            }
            track.resets_at = resets_at;
            if track.readings.back().is_none_or(|(at, used)| *used != window.used_percent || now_ms.saturating_sub(*at) >= 60_000) {
                track.readings.push_back((now_ms, window.used_percent));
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
        // The last hour shows the pace of a work session. Over a week, nights and pauses belong to it.
        let recent = self.tracks.get(&id(provider, window)).filter(|_| short).and_then(|track| {
            let last = track.readings.back()?.0;
            let (from, used) = *track.readings.iter().find(|(at, _)| last.saturating_sub(*at) <= HOUR_MS)?;
            let ms = now_ms.saturating_sub(from);
            (ms >= SHORT_MS).then(|| ((window.used_percent - used).max(0.), ms))
        });
        match recent {
            Some((gained, ms)) if gained >= 2. => Some(gained / (ms as f64 / 1000.)),
            // A small gain counts only over a longer time. None at all: nothing is being used right now.
            Some((gained, ms)) if ms >= 30 * 60_000 => Some(gained / (ms as f64 / 1000.)),
            _ => {
                let elapsed = now - (resets_at - span);
                (elapsed >= span / 10 && window.used_percent >= 5.).then(|| window.used_percent / elapsed as f64)
            }
        }
    }

    /// True once per limit window: the five-hour limit is half used and will not last.
    pub fn should_warn(&mut self, provider: &str, window: &Window, now_ms: u64) -> Option<i64> {
        let Forecast::RunsOut(out) = self.forecast(provider, window, now_ms) else { return None };
        let resets_at = window.resets_at?;
        if window.label != "5h" || window.used_percent < 50. || resets_at - out < 600 {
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
    fn the_last_hour_decides_for_the_five_hour_limit() {
        let mut pace = Pace::default();
        // 40% to 60% in 40 minutes: 80 more minutes, and the reset is 2 hours away.
        pace.note("claude", &[window("5h", 40., 7200)], NOW - 40 * MIN);
        pace.note("claude", &[window("5h", 60., 7203)], NOW);
        let now = window("5h", 60., 7200);
        assert_eq!(pace.forecast("claude", &now, NOW), Forecast::RunsOut(NOW_S + 4800));
        assert_eq!(pace.should_warn("claude", &now, NOW), Some(NOW_S + 4800));
        assert_eq!(pace.should_warn("claude", &now, NOW), None, "once per window");
        assert_eq!(pace.forecast("codex", &window("5h", 3., 7200), NOW), Forecast::Unknown);
        // The reset comes first.
        assert_eq!(pace.forecast("claude", &window("5h", 60., 3000), NOW), Forecast::Lasts);
        // Nobody works any more.
        pace.note("claude", &[window("5h", 60., 7200)], NOW + 45 * MIN);
        assert_eq!(pace.forecast("claude", &now, NOW + 100 * MIN), Forecast::Lasts);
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

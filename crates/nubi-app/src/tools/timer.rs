//! Monotonic clocks; wall-clock changes cannot skip or extend a countdown.
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Countdown {
    pub duration: Duration,
    remaining: Duration,
    since: Option<Instant>,
}
impl Countdown {
    pub fn start(&mut self, duration: Duration, now: Instant) {
        self.duration = duration;
        self.remaining = duration;
        self.since = Some(now);
    }
    pub fn remaining(&self, now: Instant) -> Duration {
        self.remaining.saturating_sub(
            self.since
                .map_or(Duration::ZERO, |since| now.saturating_duration_since(since)),
        )
    }
    pub fn running(&self) -> bool {
        self.since.is_some()
    }
    pub fn pause(&mut self, now: Instant) {
        self.remaining = self.remaining(now);
        self.since = None;
    }
    pub fn resume(&mut self, now: Instant) {
        if !self.remaining.is_zero() {
            self.since = Some(now);
        }
    }
    pub fn finish(&mut self, now: Instant) -> Option<Duration> {
        let elapsed = now.saturating_duration_since(self.since?);
        if elapsed < self.remaining {
            return None;
        }
        let overflow = elapsed - self.remaining;
        self.remaining = Duration::ZERO;
        self.since = None;
        Some(overflow)
    }
    pub fn progress(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            0.
        } else {
            (1. - self.remaining(now).as_secs_f32() / self.duration.as_secs_f32()).clamp(0., 1.)
        }
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Default)]
pub struct Stopwatch {
    elapsed: Duration,
    since: Option<Instant>,
}
impl Stopwatch {
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.elapsed
            + self
                .since
                .map_or(Duration::ZERO, |since| now.saturating_duration_since(since))
    }
    pub fn running(&self) -> bool {
        self.since.is_some()
    }
    pub fn toggle(&mut self, now: Instant) {
        if self.running() {
            self.elapsed = self.elapsed(now);
            self.since = None;
        } else {
            self.since = Some(now);
        }
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

pub struct Pomodoro {
    pub clock: Countdown,
    pub work: Duration,
    pub rest: Duration,
    pub on_break: bool,
}
impl Default for Pomodoro {
    fn default() -> Self {
        Self {
            clock: Default::default(),
            work: Duration::from_secs(25 * 60),
            rest: Duration::from_secs(5 * 60),
            on_break: false,
        }
    }
}
impl Pomodoro {
    pub fn start(&mut self, work: Duration, rest: Duration, now: Instant) {
        self.work = work;
        self.rest = rest;
        self.on_break = false;
        self.clock.start(work, now);
    }
    pub fn tick(&mut self, now: Instant) -> Option<&'static str> {
        let overflow = self.clock.finish(now)?;
        self.on_break = !self.on_break;
        let cycle = self.work + self.rest;
        if cycle.is_zero() {
            return None;
        }
        // Skip complete cycles after sleep without emitting an alert storm.
        let mut left = Duration::from_secs_f64(overflow.as_secs_f64() % cycle.as_secs_f64());
        let phase_duration = loop {
            let duration = if self.on_break { self.rest } else { self.work };
            if duration.is_zero() {
                self.clock.reset();
                return None;
            }
            if left < duration {
                break duration;
            }
            left -= duration;
            self.on_break = !self.on_break;
        };
        self.clock.start(phase_duration, now);
        self.clock.remaining = phase_duration - left;
        Some(if self.on_break {
            "Pomodoro: break time"
        } else {
            "Pomodoro: focus time"
        })
    }
    pub fn reset(&mut self) {
        self.clock.reset();
        self.on_break = false;
    }
}

#[derive(Default)]
pub struct Clocks {
    pub timer: Countdown,
    pub stopwatch: Stopwatch,
    pub pomodoro: Pomodoro,
}
impl Clocks {
    pub fn running(&self) -> bool {
        self.timer.running() || self.stopwatch.running() || self.pomodoro.clock.running()
    }
    pub fn tick(&mut self, now: Instant) -> Vec<&'static str> {
        let mut alerts = Vec::new();
        if self.timer.finish(now).is_some() {
            alerts.push("Timer finished");
        }
        if let Some(message) = self.pomodoro.tick(now) {
            alerts.push(message);
        }
        alerts
    }
}
pub fn minutes(text: &str) -> Result<Duration, String> {
    let value: f64 = text
        .trim()
        .parse()
        .map_err(|_| "Enter minutes greater than zero")?;
    if !value.is_finite() || !(1. / 60. ..=7. * 24. * 60.).contains(&value) {
        return Err("Use 1 second to 7 days".into());
    }
    Ok(Duration::from_secs_f64(value * 60.))
}
pub fn display(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}
/// The same time without empty hours: "24:58", "1:04:58".
pub fn short(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn countdown_pause_resume_finish_once() {
        let now = Instant::now();
        let mut clock = Countdown::default();
        clock.start(Duration::from_secs(10), now);
        clock.pause(now + Duration::from_secs(3));
        assert_eq!(
            clock.remaining(now + Duration::from_secs(100)),
            Duration::from_secs(7)
        );
        clock.resume(now + Duration::from_secs(100));
        assert!(clock.finish(now + Duration::from_secs(106)).is_none());
        assert_eq!(
            clock.finish(now + Duration::from_secs(108)),
            Some(Duration::from_secs(1))
        );
        assert!(clock.finish(now + Duration::from_secs(109)).is_none());
        clock.reset();
        assert_eq!(clock.progress(now), 0.);
    }
    #[test]
    fn pomodoro_transitions_preserve_overshoot_and_sleep() {
        let now = Instant::now();
        let mut pomo = Pomodoro::default();
        pomo.start(
            Duration::from_secs(25 * 60),
            Duration::from_secs(5 * 60),
            now,
        );
        assert_eq!(
            pomo.tick(now + Duration::from_secs(25 * 60 + 2)),
            Some("Pomodoro: break time")
        );
        assert_eq!(
            pomo.clock.remaining(now + Duration::from_secs(25 * 60 + 2)),
            Duration::from_secs(298)
        );
        assert_eq!(
            pomo.tick(now + Duration::from_secs(90 * 60 + 5)),
            Some("Pomodoro: focus time")
        );
        assert_eq!(
            pomo.clock.remaining(now + Duration::from_secs(90 * 60 + 5)),
            Duration::from_secs(1495)
        );
        pomo.reset();
        assert!(!pomo.clock.running());
        assert!(!pomo.on_break);
    }
    #[test]
    fn stopwatch_excludes_pauses() {
        let now = Instant::now();
        let mut watch = Stopwatch::default();
        watch.toggle(now);
        watch.toggle(now + Duration::from_secs(3));
        watch.toggle(now + Duration::from_secs(100));
        assert_eq!(
            watch.elapsed(now + Duration::from_secs(102)),
            Duration::from_secs(5)
        );
        watch.reset();
        assert_eq!(watch.elapsed(now), Duration::ZERO);
    }
    #[test]
    fn short_time_drops_empty_hours() {
        assert_eq!(short(Duration::from_secs(1498)), "24:58");
        assert_eq!(short(Duration::from_secs(3898)), "1:04:58");
    }
    #[test]
    fn duration_inputs_are_bounded() {
        assert_eq!(minutes("0.5").unwrap(), Duration::from_secs(30));
        for text in ["0", "-1", "NaN", "inf", "10081", "bad"] {
            assert!(minutes(text).is_err());
        }
    }
}

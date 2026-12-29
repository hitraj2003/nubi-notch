//! How often the main loop turns: every frame while something moves or the pointer is close, seldom while nothing happens.
//! Whatever comes from outside (an agent, a shortcut, the tray) wakes it at once.
use slint::Timer;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub const FAST: Duration = Duration::from_millis(16);
const SLOW: Duration = Duration::from_millis(50);
/// The loop stays fast this long after the last reason, so that it does not go up and down.
const CALM: Duration = Duration::from_millis(500);
/// From this far (logical pixels) the pointer cannot reach the notch within one slow turn.
pub const NEAR: f64 = 300.;
/// Music and Controls: smooth while the notch is open, else only often enough to keep up.
const OPEN: Duration = Duration::from_millis(48);
const CLOSED: Duration = Duration::from_millis(250);

static RESTING: AtomicBool = AtomicBool::new(false);
thread_local! {
    static LOOP: RefCell<Option<Rc<Timer>>> = const { RefCell::new(None) };
}

/// The timer of the main loop. None at the end.
pub fn set(timer: Option<Rc<Timer>>) {
    LOOP.set(timer);
}

/// From any thread: the next turn comes now, not after the rest of a slow one.
pub fn wake() {
    if RESTING.swap(false, Ordering::AcqRel) {
        let _ = slint::invoke_from_event_loop(|| every(Duration::from_millis(1)));
    }
}

fn every(interval: Duration) {
    LOOP.with_borrow(|timer| {
        if let Some(timer) = timer.as_ref().filter(|timer| timer.interval() != interval) {
            timer.set_interval(interval);
        }
    });
}

pub struct Pace {
    busy: Instant,
    pointer: (i32, i32),
    polled: Option<(Instant, bool)>,
}

impl Pace {
    pub fn new(now: Instant) -> Self {
        Self { busy: now, pointer: (0, 0), polled: None }
    }

    /// The pointer is at `at`. One that rests is no reason to hurry, however close it is.
    pub fn pointer(&mut self, now: Instant, at: (i32, i32), near: bool) {
        if std::mem::replace(&mut self.pointer, at) != at && near {
            self.busy = now;
        }
    }

    /// At the end of a turn. `busy`: something moves or waits for the next frame.
    pub fn next(&mut self, now: Instant, busy: bool) -> Duration {
        if busy {
            self.busy = now;
        }
        if now.duration_since(self.busy) < CALM { FAST } else { SLOW }
    }

    /// Whether Music and Controls take their news in this turn. At once when the notch opens or closes.
    pub fn poll(&mut self, now: Instant, open: bool) -> bool {
        let due = self.polled.is_none_or(|(at, was)| was != open || now.duration_since(at) >= if open { OPEN } else { CLOSED });
        if due {
            self.polled = Some((now, open));
        }
        due
    }
}

/// Puts the pace into effect. `news`: something came in during the turn.
pub fn go(interval: Duration, news: impl FnOnce() -> bool) {
    RESTING.store(interval == SLOW, Ordering::Release);
    every(if interval == SLOW && news() { FAST } else { interval });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_rests_only_when_nothing_happens() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pace = Pace::new(start);
        assert_eq!(pace.next(at(499), false), FAST);
        assert_eq!(pace.next(at(500), false), SLOW);
        assert_eq!(pace.next(at(600), true), FAST);
        assert_eq!(pace.next(at(1099), false), FAST);
        assert_eq!(pace.next(at(1100), false), SLOW);
        // Moving far away or resting close by changes nothing; moving close by does.
        pace.pointer(at(2000), (5, 5), false);
        pace.pointer(at(2000), (5, 5), true);
        assert_eq!(pace.next(at(2000), false), SLOW);
        pace.pointer(at(2050), (6, 5), true);
        assert_eq!(pace.next(at(2050), false), FAST);
    }

    #[test]
    fn music_and_controls_keep_up_and_are_fresh_when_the_notch_opens() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pace = Pace::new(start);
        let turns = [(0, false, true), (100, false, false), (250, false, true), (260, true, true), (290, true, false), (308, true, true), (310, false, true)];
        for (ms, open, due) in turns {
            assert_eq!(pace.poll(at(ms), open), due, "{ms}");
        }
    }
}

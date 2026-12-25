//! A cancelable deadline, independent of the system idle timer.
use std::time::{Duration, Instant};
#[derive(Default)]
pub struct AutoLock {
    deadline: Option<Instant>,
}
impl AutoLock {
    pub fn start(&mut self, duration: Duration, now: Instant) {
        self.deadline = Some(now + duration);
    }
    pub fn cancel(&mut self) {
        self.deadline = None;
    }
    pub fn active(&self) -> bool {
        self.deadline.is_some()
    }
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(now))
    }
    fn take_due(&mut self, now: Instant) -> bool {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            self.deadline = None;
            true
        } else {
            false
        }
    }
    pub fn tick(&mut self, now: Instant) -> Result<(), String> {
        if self.take_due(now) {
            lock_desktop()?;
        }
        Ok(())
    }
}
#[cfg(not(test))]
fn lock_desktop() -> Result<(), String> {
    unsafe { windows::Win32::System::Shutdown::LockWorkStation() }
        .map_err(|error| error.to_string())
}
// Unit tests must never lock the developer's desktop.
#[cfg(test)]
fn lock_desktop() -> Result<(), String> {
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancel_and_fire_once_without_locking_desktop() {
        let now = Instant::now();
        let mut lock = AutoLock::default();
        lock.start(Duration::from_secs(60), now);
        lock.cancel();
        assert!(!lock.take_due(now + Duration::from_secs(61)));
        lock.start(Duration::from_secs(60), now);
        assert!(!lock.take_due(now + Duration::from_secs(59)));
        assert!(lock.take_due(now + Duration::from_secs(60)));
        assert!(!lock.take_due(now + Duration::from_secs(61)));
    }
}

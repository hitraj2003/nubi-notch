//! The execution request belongs to the UI thread and is released on that same thread.
use std::time::{Duration, Instant};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};

#[derive(Default)]
pub struct Lease {
    pub active: bool,
    deadline: Option<Instant>,
}
impl Lease {
    pub fn start(&mut self, now: Instant, duration: Option<Duration>) {
        self.active = true;
        self.deadline = duration.map(|duration| now + duration);
    }
    pub fn expired(&self, now: Instant) -> bool {
        self.active && self.deadline.is_some_and(|deadline| now >= deadline)
    }
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(now))
    }
}
#[derive(Default)]
pub struct Awake {
    pub lease: Lease,
    /// An agent is working and the user asked to stay awake for that.
    pub agents: bool,
}
impl Awake {
    pub fn start(&mut self, now: Instant, duration: Option<Duration>) -> Result<(), String> {
        execution(true, self.agents)?;
        self.lease.start(now, duration);
        Ok(())
    }
    pub fn stop(&mut self) -> Result<(), String> {
        if self.lease.active {
            execution(false, self.agents)?;
            self.lease = Lease::default();
        }
        Ok(())
    }
    /// Agents only need the PC: the screen may still turn off.
    pub fn set_agents(&mut self, working: bool) -> Result<(), String> {
        if self.agents != working {
            execution(self.lease.active, working)?;
            self.agents = working;
        }
        Ok(())
    }
    pub fn tick(&mut self, now: Instant) -> Result<(), String> {
        if self.lease.expired(now) {
            self.stop()?;
        }
        Ok(())
    }
}
impl Drop for Awake {
    fn drop(&mut self) {
        let _ = self.set_agents(false);
        let _ = self.stop();
    }
}
fn execution(lease: bool, agents: bool) -> Result<(), String> {
    let flags = if lease {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
    } else if agents {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    if unsafe { SetThreadExecutionState(flags) }.0 == 0 {
        Err("Windows rejected the keep-awake request".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finite_lease_expires_exactly_at_deadline() {
        let now = Instant::now();
        let mut lease = Lease::default();
        lease.start(now, Some(Duration::from_secs(900)));
        assert!(!lease.expired(now + Duration::from_secs(899)));
        assert!(lease.expired(now + Duration::from_secs(900)));
        assert_eq!(
            lease.remaining(now + Duration::from_secs(1000)),
            Some(Duration::ZERO)
        );
    }
    #[test]
    fn indefinite_and_replaced_leases() {
        let now = Instant::now();
        let mut lease = Lease::default();
        assert!(!lease.expired(now));
        lease.start(now, None);
        assert!(!lease.expired(now + Duration::from_secs(1_000_000)));
        assert_eq!(lease.remaining(now), None);
        lease.start(now, Some(Duration::from_secs(60)));
        assert!(lease.expired(now + Duration::from_secs(60)));
    }
}

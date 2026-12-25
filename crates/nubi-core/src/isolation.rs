//! Explicit process-wide isolation, selected before starting any services.
use std::sync::atomic::{AtomicBool, Ordering};

static DEVELOPMENT: AtomicBool = AtomicBool::new(false);

/// Call once during startup, before spawning threads or opening configuration.
pub fn enable_development() {
    DEVELOPMENT.store(true, Ordering::SeqCst);
}

pub fn development() -> bool {
    DEVELOPMENT.load(Ordering::SeqCst)
}

/// Keeps the pipe and the single-instance lock of a development copy apart from the installed app.
/// `NUBI_DEV_NAME` lets a test copy run beside a development copy that is in use.
pub fn suffix() -> String {
    if !development() {
        return String::new();
    }
    match std::env::var("NUBI_DEV_NAME") {
        Ok(name) if cfg!(debug_assertions) && !name.is_empty() => format!("-dev-{name}"),
        _ => "-dev".into(),
    }
}

//! Rule files, memory and skills of Claude and Codex, the same on all PCs of one person, through that person's own private repository.
//! Format, threat model and what to check in a review: `README.md`.
pub mod engine;
pub mod merge;
pub mod pcs;
pub mod places;
pub mod seal;
pub mod store;

#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// Somebody else wrote first: read again, then try again.
    Conflict,
    Offline,
    SignedOut,
    /// Another PC of the person took this one off the list.
    Removed,
    /// Forged, damaged, or older than what this PC has already seen. Nothing of it was used.
    Refused(String),
    Other(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Conflict => "Another PC is writing. Nubi tries again.",
            Self::Offline => "GitHub cannot be reached.",
            Self::SignedOut => "Sign in to GitHub again.",
            Self::Removed => "This PC was removed from sync. Its files stay as they are.",
            Self::Refused(why) | Self::Other(why) => why,
        })
    }
}

impl From<std::io::Error> for Fault {
    fn from(error: std::io::Error) -> Self {
        Self::Other(error.to_string())
    }
}

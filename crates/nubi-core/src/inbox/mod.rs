//! "Today": mail and direct messages that wait, and the meetings named in them. Read only.
pub mod gmail;
pub mod keys;
pub mod meeting;
pub mod oauth;
pub mod slack;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

/// A mail or message that waits for the person.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    /// "gmail" | "slack"
    pub source: String,
    pub from: String,
    pub text: String,
    pub at_ms: i64,
    /// Opens it in the browser or in Slack.
    pub open: String,
    /// What an answer needs. Only for mail.
    pub reply: Option<Reply>,
}

/// Where an answer goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub to: String,
    pub subject: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meeting {
    pub id: String,
    pub source: String,
    pub title: String,
    pub from: String,
    pub start_ms: i64,
    pub end_ms: i64,
    /// Empty: no link was given.
    pub join: String,
    pub open: String,
}

/// A line of the to-do list. `open` leads back to the mail or message it came from.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Todo {
    pub id: u64,
    pub text: String,
    pub open: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Batch {
    pub items: Vec<Item>,
    pub meetings: Vec<Meeting>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// The sign-in ran out or was taken back.
    SignedOut,
    /// Asked too often: seconds to wait.
    Wait(u64),
    Other(String),
}

/// The two kinds of request this part makes. Tests answer them from memory.
pub trait Net: Send + Sync {
    fn get(&self, url: &str, token: &str) -> Result<Value, Fault>;
    fn post(&self, url: &str, form: &[(&str, &str)]) -> Result<Value, Fault>;
}

pub struct Web(ureq::Agent);

impl Default for Web {
    fn default() -> Self {
        // A redirect could carry the key to another host.
        Self(ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).redirects(0).build())
    }
}

fn answer(result: Result<ureq::Response, ureq::Error>) -> Result<Value, Fault> {
    match result {
        Ok(response) if response.status() == 200 => response.into_json().map_err(|_| Fault::Other("The answer could not be read".into())),
        Ok(response) => Err(Fault::Other(format!("Error {}", response.status()))),
        Err(ureq::Error::Status(429, response)) => Err(Fault::Wait(response.header("Retry-After").and_then(|s| s.parse().ok()).unwrap_or(60))),
        Err(ureq::Error::Status(401, _)) => Err(Fault::SignedOut),
        Err(ureq::Error::Status(code, response)) => {
            // Google says "invalid_grant" with 400 when the person took the permission back.
            let gone = code == 400 && response.into_json::<Value>().is_ok_and(|body| body["error"] == "invalid_grant");
            Err(if gone { Fault::SignedOut } else { Fault::Other(format!("Error {code}")) })
        }
        // The error of ureq names the address, and with it search words. Not for the screen or a log.
        Err(ureq::Error::Transport(_)) => Err(Fault::Other("No connection".into())),
    }
}

impl Net for Web {
    fn get(&self, url: &str, token: &str) -> Result<Value, Fault> {
        answer(self.0.get(url).set("Authorization", &format!("Bearer {token}")).call())
    }
    fn post(&self, url: &str, form: &[(&str, &str)]) -> Result<Value, Fault> {
        answer(self.0.post(url).send_form(form))
    }
}

pub(crate) fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// The few marks that mail and Slack write in code.
pub(crate) fn decode_marks(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ").replace("&amp;", "&")
}

/// One line, at most `most` letters.
pub(crate) fn line(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= most {
        return text;
    }
    let short: String = text.chars().take(most - 1).collect();
    format!("{}…", short.trim_end())
}

/// Addresses Nubi may open from this part: the mail, the message and a known meeting service.
pub fn may_open(url: &str) -> bool {
    meeting::is_join(url) || meeting::host(url).is_some_and(|host| ["mail.google.com", "slack.com", "app.slack.com"].contains(&host))
}

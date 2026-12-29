//! Sign-in in the browser. The answer comes back to a door on this PC that is open only while someone signs in.
//! No secret is built in: a fresh random word (PKCE) proves that the one who asked is the one who gets the key.
use super::{encode, keys::{self, Key}, Fault, Net};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Gmail,
    Slack,
}

/// Slack compares the whole address with the one that is written down for the app, so its port is fixed.
const SLACK_PORT: u16 = 47615;
const PATIENCE: Duration = Duration::from_secs(300);

impl Service {
    pub const ALL: [Service; 2] = [Service::Gmail, Service::Slack];
    pub fn id(self) -> &'static str {
        match self { Self::Gmail => "gmail", Self::Slack => "slack" }
    }
    pub fn name(self) -> &'static str {
        match self { Self::Gmail => "Gmail", Self::Slack => "Slack" }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|service| service.id() == id)
    }
    /// The public name of Nubi at Google and Slack, set when Nubi is built. Not a secret.
    /// A test version can also take it from the environment.
    pub fn client(self) -> Option<String> {
        let (built, name) = match self {
            Self::Gmail => (option_env!("NUBI_GOOGLE_CLIENT_ID"), "NUBI_GOOGLE_CLIENT_ID"),
            Self::Slack => (option_env!("NUBI_SLACK_CLIENT_ID"), "NUBI_SLACK_CLIENT_ID"),
        };
        let given = crate::isolation::development().then(|| std::env::var(name).ok()).flatten();
        given.or(built.map(Into::into)).filter(|id: &String| !id.is_empty())
    }
    fn token_url(self) -> &'static str {
        match self { Self::Gmail => "https://oauth2.googleapis.com/token", Self::Slack => "https://slack.com/api/oauth.v2.access" }
    }
    fn page(self, client: &str, back: &str, challenge: &str, state: &str) -> String {
        let (start, scope) = match self {
            Self::Gmail => ("https://accounts.google.com/o/oauth2/v2/auth?response_type=code&access_type=offline&prompt=consent", format!("&scope={}", encode(super::gmail::SCOPE))),
            Self::Slack => ("https://slack.com/oauth/v2/authorize?scope=", format!("&user_scope={}", encode(super::slack::SCOPE))),
        };
        format!("{start}{scope}&client_id={}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&state={state}", encode(client), encode(back))
    }
}

fn key(service: Service, body: &Value, old: &Key, now: i64) -> Result<Key, Fault> {
    // Slack says what went wrong inside a normal answer.
    if body["ok"] == false {
        let error = body["error"].as_str().unwrap_or("");
        return Err(match error {
            "invalid_refresh_token" | "token_expired" | "token_revoked" | "invalid_auth" => Fault::SignedOut,
            _ => Fault::Other(format!("Slack said: {error}")),
        });
    }
    // A person's own key is inside "authed_user" at sign-in, and may be at the top on renewal.
    let own = if body["authed_user"]["access_token"].is_string() { &body["authed_user"] } else { body };
    let text = |value: &Value| value.as_str().unwrap_or("").to_string();
    let access = text(&own["access_token"]);
    if access.is_empty() {
        return Err(Fault::Other(format!("{} sent no key", service.name())));
    }
    let or_old = |new: String, old: &String| if new.is_empty() { old.clone() } else { new };
    Ok(Key {
        access,
        refresh: or_old(text(&own["refresh_token"]), &old.refresh),
        expires: own["expires_in"].as_i64().map_or(0, |lasts| now + lasts),
        account: or_old(text(&body["team"]["name"]), &old.account),
        user: or_old(text(&own["id"]), &old.user),
    })
}

/// A key that still works for a few minutes. The second value: it is new and must be saved.
pub fn fresh(net: &dyn Net, service: Service, client: &str, old: &Key, now: i64) -> Result<(Key, bool), Fault> {
    if old.expires == 0 || old.expires > now + 120 {
        return Ok((old.clone(), false));
    }
    if old.refresh.is_empty() {
        return Err(Fault::SignedOut);
    }
    let body = net.post(service.token_url(), &[("grant_type", "refresh_token"), ("refresh_token", &old.refresh), ("client_id", client)])?;
    Ok((key(service, &body, old, now)?, true))
}

/// Tells the service that the key is no longer in use. The key on this PC goes in any case.
pub fn revoke(net: &dyn Net, service: Service, old: &Key) {
    let _ = match service {
        Service::Gmail => net.post("https://oauth2.googleapis.com/revoke", &[("token", if old.refresh.is_empty() { &old.access } else { &old.refresh })]),
        Service::Slack => net.get("https://slack.com/api/auth.revoke", &old.access),
    };
}

/// Opens the page of the service and waits for the person. `stop` ends the wait.
pub fn sign_in(net: &dyn Net, service: Service, client: &str, open: &dyn Fn(&str) -> Result<(), String>, stop: &dyn Fn() -> bool, now: i64) -> Result<Key, Fault> {
    let other = |error: String| Fault::Other(error);
    let port = if service == Service::Slack { SLACK_PORT } else { 0 };
    let door = TcpListener::bind(("127.0.0.1", port)).map_err(|_| other("Another program uses the door Nubi needs. Try again.".into()))?;
    let port = door.local_addr().map_err(|e| other(e.to_string()))?.port();
    let back = match service {
        Service::Gmail => format!("http://127.0.0.1:{port}"),
        Service::Slack => format!("http://localhost:{port}/slack"),
    };
    let verifier = URL_SAFE_NO_PAD.encode(keys::random().map_err(other)?);
    let state = URL_SAFE_NO_PAD.encode(keys::random().map_err(other)?);
    let challenge = URL_SAFE_NO_PAD.encode(keys::sha256(verifier.as_bytes()).map_err(other)?);
    open(&service.page(client, &back, &challenge, &state)).map_err(other)?;
    let code = wait(&door, service, &state, stop, PATIENCE)?;
    drop(door);
    let body = net.post(service.token_url(), &[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &verifier), ("client_id", client), ("redirect_uri", &back)])?;
    // Google lets the person leave a tick box empty.
    if service == Service::Gmail && !body["scope"].as_str().unwrap_or("").split(' ').any(|scope| scope == super::gmail::SCOPE) {
        return Err(other("Nubi was not allowed to read your mail. Connect again and tick the box.".into()));
    }
    key(service, &body, &Key::default(), now)
}

fn wait(door: &TcpListener, service: Service, state: &str, stop: &dyn Fn() -> bool, patience: Duration) -> Result<String, Fault> {
    door.set_nonblocking(true).map_err(|e| Fault::Other(e.to_string()))?;
    let until = Instant::now() + patience;
    while Instant::now() < until {
        if stop() {
            return Err(Fault::Other(String::new()));
        }
        match door.accept() {
            Ok((stream, _)) => {
                if let Some(result) = visitor(stream, service, state) {
                    return result;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Err(Fault::Other("Nobody signed in for five minutes. Try again.".into()))
}

/// One request at the door. Nothing: it was not the answer (an icon, a stranger), so the wait goes on.
fn visitor(mut stream: TcpStream, service: Service, state: &str) -> Option<Result<String, Fault>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut data = Vec::new();
    let mut part = [0u8; 2048];
    while data.len() < 16 * 1024 && !data.windows(4).any(|end| end == b"\r\n\r\n") {
        match stream.read(&mut part) {
            Ok(0) | Err(_) => break,
            Ok(count) => data.extend_from_slice(&part[..count]),
        }
    }
    let text = String::from_utf8_lossy(&data);
    let query = text.lines().next()?.strip_prefix("GET ")?.split(' ').next()?.split_once('?').map_or("", |(_, query)| query).to_string();
    let field = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=')).map(decode);
    let ours = field("state").as_deref() == Some(state);
    let (status, words) = match (ours, field("code")) {
        (true, Some(_)) => ("200 OK", format!("{} is connected. You can close this page.", service.name())),
        (true, None) => ("200 OK", format!("{} was not connected. You can close this page.", service.name())),
        _ => ("404 Not Found", String::new()),
    };
    let body = format!("<!doctype html><meta charset=utf-8><title>Nubi</title><body style=\"font:16px system-ui;margin:20vh auto;max-width:26em;text-align:center\">{words}");
    let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}", body.len());
    if !ours {
        return None;
    }
    Some(field("code").ok_or_else(|| Fault::Other(if field("error").as_deref() == Some("access_denied") { "You did not allow it.".into() } else { format!("{} did not allow it.", service.name()) })))
}

/// Opens a long address. Windows may cut one, so the browser gets a short one on this PC that leads on to it.
/// It works once and only for a moment. False: the browser did not come.
pub fn hand_over(url: &str, open: &dyn Fn(&str) -> bool, patience: Duration) -> bool {
    let Ok(word) = keys::random().map(|bytes| URL_SAFE_NO_PAD.encode(bytes)) else { return false };
    let Ok(door) = TcpListener::bind(("127.0.0.1", 0)) else { return false };
    let Ok(port) = door.local_addr().map(|at| at.port()) else { return false };
    if door.set_nonblocking(true).is_err() || !open(&format!("http://127.0.0.1:{port}/{word}")) {
        return false;
    }
    let until = Instant::now() + patience;
    while Instant::now() < until {
        let Ok((mut stream, _)) = door.accept() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut data = [0u8; 4096];
        let count = stream.read(&mut data).unwrap_or(0);
        let ours = String::from_utf8_lossy(&data[..count]).starts_with(&format!("GET /{word} "));
        let head = if ours { format!("302 Found\r\nLocation: {url}") } else { "404 Not Found".into() };
        let sent = write!(stream, "HTTP/1.1 {head}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n");
        if ours {
            return sent.is_ok();
        }
    }
    false
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let hex = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(hex.unwrap_or(if bytes[at] == b'+' { b' ' } else { bytes[at] }));
        at += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake { sent: Mutex<Vec<(String, String)>>, answer: Value }
    impl Net for Fake {
        fn get(&self, _: &str, _: &str) -> Result<Value, Fault> { unreachable!() }
        fn post(&self, url: &str, form: &[(&str, &str)]) -> Result<Value, Fault> {
            self.sent.lock().unwrap().push((url.into(), form.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")));
            Ok(self.answer.clone())
        }
    }
    fn visit(url: &str, query: &str) -> String {
        let back = decode(url.split("redirect_uri=").nth(1).unwrap().split('&').next().unwrap());
        let port: u16 = back.rsplit(':').next().unwrap().split('/').next().unwrap().parse().unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "GET /?{query} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut text = String::new();
        let _ = stream.read_to_string(&mut text);
        text
    }

    #[test]
    fn the_whole_sign_in_with_a_stranger_at_the_door() {
        let net = Fake { answer: json!({"access_token": "a", "refresh_token": "r", "expires_in": 3600, "scope": super::super::gmail::SCOPE}), ..Default::default() };
        let page = Mutex::new(String::new());
        let open = |url: &str| {
            *page.lock().unwrap() = url.to_string();
            let url = url.to_string();
            std::thread::spawn(move || {
                assert!(visit(&url, "code=evil&state=wrong").starts_with("HTTP/1.1 404"));
                let state = url.split("state=").nth(1).unwrap().to_string();
                assert!(visit(&url, &format!("state={state}&code=go%2Fod")).contains("is connected"));
            });
            Ok(())
        };
        let key = sign_in(&net, Service::Gmail, "me", &open, &|| false, 1000).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(key.access == "a" && key.refresh == "r" && key.expires == 4600);
        let (url, form) = net.sent.lock().unwrap()[0].clone();
        assert!(url == "https://oauth2.googleapis.com/token" && form.contains("code=go/od") && !form.contains("secret"));
        // The word sent at the end is the one whose checksum was in the first address.
        let verifier = form.split("code_verifier=").nth(1).unwrap().split('&').next().unwrap();
        assert!(page.lock().unwrap().contains(&URL_SAFE_NO_PAD.encode(keys::sha256(verifier.as_bytes()).unwrap())));
    }

    #[test]
    fn a_long_address_is_handed_over_once_and_not_to_a_stranger() {
        let long = format!("https://mail.google.com/mail/?body={}", "a".repeat(6000));
        let got = std::sync::Arc::new(Mutex::new(Vec::new()));
        let answers = got.clone();
        let open = move |short: &str| {
            assert!(short.len() < 100);
            let (short, answers) = (short.to_string(), answers.clone());
            std::thread::spawn(move || for path in ["wrong", short.rsplit('/').next().unwrap()] {
                let host = short.split('/').nth(2).unwrap();
                let mut stream = TcpStream::connect(host).unwrap();
                write!(stream, "GET /{path} HTTP/1.1\r\n\r\n").unwrap();
                let mut text = String::new();
                let _ = stream.read_to_string(&mut text);
                answers.lock().unwrap().push(text);
            });
            true
        };
        assert!(hand_over(&long, &open, Duration::from_secs(10)));
        std::thread::sleep(Duration::from_millis(200));
        let got = got.lock().unwrap();
        assert!(got[0].starts_with("HTTP/1.1 404") && got[1].contains(&format!("Location: {long}\r\n")));
        assert!(!hand_over(&long, &|_| true, Duration::from_millis(100)), "nobody came");
    }

    #[test]
    fn a_box_left_empty_and_a_stop_end_the_sign_in() {
        let net = Fake { answer: json!({"access_token": "a", "scope": "openid"}), ..Default::default() };
        let open = |url: &str| {
            let url = url.to_string();
            std::thread::spawn(move || visit(&url, &format!("state={}&code=x", url.split("state=").nth(1).unwrap())));
            Ok(())
        };
        assert!(matches!(sign_in(&net, Service::Gmail, "me", &open, &|| false, 0), Err(Fault::Other(text)) if text.contains("tick the box")));
        assert!(matches!(sign_in(&net, Service::Gmail, "me", &|_| Ok(()), &|| true, 0), Err(Fault::Other(text)) if text.is_empty()));
    }

    #[test]
    fn keys_are_renewed_in_time_and_keep_what_the_answer_leaves_out() {
        let net = Fake { answer: json!({"ok": true, "access_token": "new", "refresh_token": "r2", "expires_in": 43200}), ..Default::default() };
        let old = Key { access: "old".into(), refresh: "r1".into(), expires: 5000, account: "Acme".into(), user: "U1".into() };
        assert!(!fresh(&net, Service::Slack, "me", &old, 1000).unwrap_or_else(|_| panic!()).1);
        let (key, new) = fresh(&net, Service::Slack, "me", &old, 4950).unwrap_or_else(|_| panic!());
        assert!(new && key.access == "new" && key.refresh == "r2" && key.account == "Acme" && key.user == "U1");
        let gone = Fake { answer: json!({"ok": false, "error": "token_revoked"}), ..Default::default() };
        assert!(matches!(fresh(&gone, Service::Slack, "me", &old, 4950), Err(Fault::SignedOut)));
        // At sign-in Slack puts the person's key one step down.
        let first = json!({"ok": true, "team": {"name": "Acme"}, "authed_user": {"id": "U1", "access_token": "x", "refresh_token": "y", "expires_in": 10}});
        let key = super::key(Service::Slack, &first, &Key::default(), 0).unwrap_or_else(|_| panic!());
        assert!(key.access == "x" && key.account == "Acme" && key.user == "U1" && key.expires == 10);
    }
}

//! Unread mail of the main inbox, and the meetings of the last two weeks of mail.
use super::{decode_marks, encode, line, meeting, Batch, Fault, Item, Meeting, Net, Reply};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Local};
use serde_json::Value;
use std::collections::HashMap;

/// The smallest permission that shows the text of a mail, where the Join link is.
pub const SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const WAITING: &str = "is:unread in:inbox category:primary newer_than:14d";
const MEETINGS: &str = "newer_than:14d -in:sent {filename:ics zoom.us meet.google.com teams.microsoft.com teams.live.com webex.com}";

/// What Nubi keeps of a mail, in memory only.
#[derive(Clone)]
struct Mail {
    item: Item,
    found: Option<meeting::Found>,
    /// The id of a meeting this mail takes back.
    cancels: Option<String>,
}

#[derive(Default)]
pub struct Reader {
    known: HashMap<String, Mail>,
}

pub fn account(net: &dyn Net, token: &str) -> Result<String, Fault> {
    Ok(net.get(&format!("{API}/profile"), token)?["emailAddress"].as_str().unwrap_or("").into())
}

impl Reader {
    pub fn read(&mut self, net: &dyn Net, token: &str, account: &str) -> Result<Batch, Fault> {
        let ids = |query: &str, most: u32| -> Result<Vec<String>, Fault> {
            let list = net.get(&format!("{API}/messages?maxResults={most}&fields=messages/id&q={}", encode(query)), token)?;
            Ok(list["messages"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(Into::into)).collect())
        };
        let (waiting, meetings) = (ids(WAITING, 15)?, ids(MEETINGS, 25)?);
        self.known.retain(|id, _| waiting.contains(id) || meetings.contains(id));
        for id in waiting.iter().chain(&meetings) {
            // A mail never changes, so each is read once.
            if !self.known.contains_key(id) && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
                let mail = mail(net, token, account, &net.get(&format!("{API}/messages/{id}?format=full"), token)?)?;
                self.known.insert(id.clone(), mail);
            }
        }
        let items = waiting.iter().filter_map(|id| self.known.get(id)).map(|mail| mail.item.clone()).collect();
        // Oldest first: a changed invitation takes the place of the first one, a cancelled one goes.
        let mut mails: Vec<&Mail> = self.known.values().collect();
        mails.sort_by(|a, b| (a.item.at_ms, &a.item.id).cmp(&(b.item.at_ms, &b.item.id)));
        let mut found: Vec<Meeting> = Vec::new();
        for mail in mails {
            if let Some(uid) = &mail.cancels {
                found.retain(|meeting| meeting.id != format!("gmail:{uid}"));
            }
            let Some(new) = &mail.found else { continue };
            let id = format!("gmail:{}", if new.uid.is_empty() { &mail.item.id } else { &new.uid });
            // The same call named again in an answer is one meeting.
            found.retain(|old| old.id != id && !(old.start_ms == new.start.timestamp_millis() && old.join == new.join && !new.join.is_empty()));
            found.push(Meeting {
                id,
                source: "gmail".into(),
                title: if new.title.is_empty() { "Meeting".into() } else { line(&new.title, 80) },
                from: mail.item.from.clone(),
                start_ms: new.start.timestamp_millis(),
                end_ms: new.end.timestamp_millis(),
                join: new.join.clone(),
                open: mail.item.open.clone(),
            });
        }
        Ok(Batch { items, meetings: found })
    }
}

/// "Ann Lee" of "Ann Lee <ann@acme.com>".
fn sender(from: &str) -> String {
    let name = from.split('<').next().unwrap_or("").trim().trim_matches('"').trim();
    if name.is_empty() { from.trim_matches(['<', '>', ' ']).into() } else { name.into() }
}

/// "ann@acme.com" of "Ann Lee <ann@acme.com>". Empty when it is no address.
fn address(value: &str) -> String {
    let inside = value.rsplit_once('<').and_then(|(_, rest)| rest.split_once('>')).map_or(value, |(inside, _)| inside).trim();
    let good = inside.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.') && !host.contains('@') && !host.starts_with('.') && !host.ends_with('.'));
    if good && inside.bytes().all(|b| b.is_ascii_graphic() && !b"<>,;:\"()[]\\".contains(&b)) { inside.into() } else { String::new() }
}

/// "a@b.com, Ann <c@d.com>" as addresses, or the part that is none.
fn addresses(to: &str) -> Result<String, String> {
    let parts: Vec<&str> = to.split([',', ';']).map(str::trim).filter(|part| !part.is_empty()).collect();
    match parts.iter().find(|part| address(part).is_empty()) {
        Some(wrong) => Err(format!("\"{}\" is not a mail address", line(wrong, 40))),
        // Empty is fine: the person can add an address in Gmail.
        None => Ok(parts.into_iter().map(address).collect::<Vec<_>>().join(", ")),
    }
}

/// "Re: Invoice", once.
pub fn answer_subject(subject: &str) -> String {
    if subject.trim().get(..3).is_some_and(|start| start.eq_ignore_ascii_case("re:")) { subject.trim().into() } else { format!("Re: {}", subject.trim()) }
}

/// Gmail refuses an address of 12,000 signs and takes one of 7,000 (tried 2026-12-29).
const LONGEST: usize = 7000;

/// The page of Gmail where a mail is written, filled in. It needs no permission, and only the person can send it.
/// The flag: the text is too long for the address and is not in it.
pub fn compose(account: &str, to: &str, subject: &str, body: &str) -> Result<(String, bool), String> {
    let part = |name: &str, value: &str| if value.is_empty() { String::new() } else { format!("&{name}={}", encode(value)) };
    let page = format!("https://mail.google.com/mail/?view=cm&fs=1{}{}{}", part("authuser", account), part("to", &addresses(to)?), part("su", &line(subject, 250)));
    let whole = format!("{page}{}", part("body", &body.replace("\r\n", "\n").replace('\n', "\r\n")));
    Ok(if whole.len() <= LONGEST { (whole, false) } else { (page, true) })
}

#[derive(Default)]
struct Parts { plain: String, html: String, invite: String }

fn collect(net: &dyn Net, token: &str, id: &str, part: &Value, out: &mut Parts, depth: u8) -> Result<(), Fault> {
    let kind = part["mimeType"].as_str().unwrap_or("");
    let place = match kind {
        "text/plain" => &mut out.plain,
        "text/html" => &mut out.html,
        "text/calendar" | "application/ics" => &mut out.invite,
        _ => {
            for inner in part["parts"].as_array().into_iter().flatten().filter(|_| depth < 8) {
                collect(net, token, id, inner, out, depth + 1)?;
            }
            return Ok(());
        }
    };
    if !place.is_empty() {
        return Ok(());
    }
    let mut data = part["body"]["data"].as_str().map(str::to_string);
    // An invitation often comes as a file beside the mail. Other files are never fetched.
    if data.is_none() && kind != "text/plain" && kind != "text/html" && part["body"]["size"].as_u64().is_some_and(|size| size < 200_000) {
        if let Some(file) = part["body"]["attachmentId"].as_str() {
            data = net.get(&format!("{API}/messages/{id}/attachments/{}", encode(file)), token)?["data"].as_str().map(Into::into);
        }
    }
    let bytes = URL_SAFE_NO_PAD.decode(data.unwrap_or_default().trim_end_matches('=')).unwrap_or_default();
    *place = String::from_utf8_lossy(&bytes).into();
    Ok(())
}

/// The words of an HTML mail, without its marks, styles and scripts.
fn words(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        out.push(' ');
        let tag = &rest[at..];
        let name: String = tag[1..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        let end = if name == "style" || name == "script" { tag.to_ascii_lowercase().find(&format!("</{name}")).unwrap_or(tag.len()) } else { 0 };
        rest = tag[end..].find('>').map_or("", |close| &tag[end + close + 1..]);
    }
    out.push_str(rest);
    decode_marks(&out)
}

fn mail(net: &dyn Net, token: &str, account: &str, message: &Value) -> Result<Mail, Fault> {
    let id = message["id"].as_str().unwrap_or("");
    let header = |name: &str| {
        message["payload"]["headers"].as_array().into_iter().flatten()
            .find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
            .and_then(|h| h["value"].as_str()).unwrap_or("").to_string()
    };
    let at_ms: i64 = message["internalDate"].as_str().and_then(|ms| ms.parse().ok()).unwrap_or(0);
    let sent = DateTime::from_timestamp_millis(at_ms).unwrap_or_default().with_timezone(&Local);
    let mut parts = Parts::default();
    collect(net, token, id, &message["payload"], &mut parts, 0)?;
    let subject = header("Subject");
    let body = if parts.plain.trim().is_empty() { words(&parts.html) } else { parts.plain };
    let cancels = meeting::cancelled(&parts.invite);
    let found = match (cancels.is_some(), parts.invite.is_empty()) {
        (true, _) => None,
        (_, false) => meeting::in_invite(&parts.invite),
        _ => meeting::in_text(&subject, &body, sent),
    }
    .map(|mut found| {
        // The link can be in the button of the HTML only.
        if found.join.is_empty() {
            found.join = meeting::join_link(&body).or_else(|| meeting::join_link(&parts.html)).unwrap_or_default();
        }
        found
    });
    let thread = message["threadId"].as_str().filter(|t| t.bytes().all(|b| b.is_ascii_alphanumeric())).unwrap_or(id);
    let text = if subject.trim().is_empty() { decode_marks(message["snippet"].as_str().unwrap_or("")) } else { subject };
    Ok(Mail {
        item: Item {
            id: format!("gmail:{id}"),
            source: "gmail".into(),
            from: line(&sender(&header("From")), 60),
            text: line(&text, 160),
            at_ms,
            open: format!("https://mail.google.com/mail/?authuser={}#all/{thread}", encode(account)),
            reply: {
                let to = [header("Reply-To"), header("From")].iter().map(|value| address(value)).find(|to| !to.is_empty());
                to.map(|to| Reply { to, subject: header("Subject") })
            },
        },
        found,
        cancels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    struct Fake { unread: Value, meetings: Value, mails: HashMap<String, Value>, asked: Mutex<Vec<String>> }
    impl Net for Fake {
        fn get(&self, url: &str, _: &str) -> Result<Value, Fault> {
            self.asked.lock().unwrap().push(url.into());
            if url.contains("is%3Aunread") { return Ok(self.unread.clone()); }
            if url.contains("filename") { return Ok(self.meetings.clone()); }
            if url.contains("/attachments/") { return Ok(json!({"data": code(INVITE)})); }
            let id = url.split("/messages/").nth(1).unwrap().split('?').next().unwrap();
            Ok(self.mails[id].clone())
        }
        fn post(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, Fault> { unreachable!() }
    }
    const INVITE: &str = "BEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nUID:one\nDTSTART:20261229T103000Z\nDTEND:20261229T110000Z\nSUMMARY:Weekly sync\nLOCATION:https://zoom.us/j/1\nEND:VEVENT\nEND:VCALENDAR";
    fn code(text: &str) -> String { URL_SAFE_NO_PAD.encode(text) }
    fn sent(id: &str, at: i64, subject: &str, parts: Value) -> (String, Value) {
        (id.into(), json!({"id": id, "threadId": "t1", "internalDate": at.to_string(), "snippet": "snip",
            "payload": {"mimeType": "multipart/mixed", "headers": [{"name": "from", "value": "\"Ann Lee\" <ann@acme.com>"}, {"name": "Subject", "value": subject}], "parts": parts}}))
    }
    fn ids(list: &[&str]) -> Value { json!({"messages": list.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()}) }

    #[test]
    fn mails_wait_and_an_invitation_becomes_one_meeting_until_it_is_cancelled() {
        let file = json!([{"mimeType": "application/ics", "body": {"attachmentId": "f1", "size": 300}}]);
        let cancel = json!([{"mimeType": "text/calendar", "body": {"data": code(&INVITE.replace("REQUEST", "CANCEL"))}}]);
        let mut net = Fake {
            unread: ids(&["a"]), meetings: ids(&["b", "c"]),
            mails: [sent("a", 1, "Invoice  for\nMay", json!([{"mimeType": "text/plain", "body": {"data": code("hello")}}])), sent("b", 2, "Invitation: Weekly sync", file.clone()), sent("c", 3, "Re: Weekly sync", file), sent("d", 4, "Cancelled", cancel)].into(),
            asked: Default::default(),
        };
        let mut reader = Reader::default();
        let batch = reader.read(&net, "k", "me+x@acme.com").unwrap();
        assert_eq!(batch.items.len(), 1);
        assert_eq!((batch.items[0].from.as_str(), batch.items[0].text.as_str()), ("Ann Lee", "Invoice for May"));
        assert!(super::super::may_open(&batch.items[0].open) && batch.items[0].open.contains("me%2Bx%40acme.com"));
        assert_eq!(batch.meetings.len(), 1);
        assert_eq!((batch.meetings[0].title.as_str(), batch.meetings[0].join.as_str()), ("Weekly sync", "https://zoom.us/j/1"));
        // Known mails are not fetched again.
        net.asked.lock().unwrap().clear();
        net.meetings = ids(&["b", "c", "d"]);
        assert!(reader.read(&net, "k", "me").unwrap().meetings.is_empty());
        assert_eq!(net.asked.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_link_in_an_html_button_is_found_and_scripts_are_not_words() {
        let html = "<style>b{}</style><p>Call at 4pm</p><script>9am</script><a href=\"https://acme.zoom.us/j/7?a=1&amp;b=2\">Join</a>";
        assert_eq!(words(html).split_whitespace().collect::<Vec<_>>(), ["Call", "at", "4pm", "Join"]);
        let net = Fake { unread: ids(&["a"]), meetings: json!({}), mails: [sent("a", 1_798_000_000_000, "Plan", json!([{"mimeType": "text/html", "body": {"data": code(html)}}]))].into(), asked: Default::default() };
        let batch = Reader::default().read(&net, "k", "me").unwrap();
        assert_eq!(batch.meetings[0].join, "https://acme.zoom.us/j/7?a=1&b=2");
    }

    #[test]
    fn the_compose_page_is_filled_in_and_a_long_text_is_left_out() {
        let (url, cut) = compose("me@acme.com", "Ann <ann@acme.com>; bob@acme.com", "Hi & bye\n&bcc=evil@x.com", "Line 1\nGr\u{fc}\u{df}e #1").unwrap();
        assert_eq!(url, "https://mail.google.com/mail/?view=cm&fs=1&authuser=me%40acme.com&to=ann%40acme.com%2C%20bob%40acme.com&su=Hi%20%26%20bye%20%26bcc%3Devil%40x.com&body=Line%201%0D%0AGr%C3%BC%C3%9Fe%20%231");
        assert!(!cut && super::super::may_open(&url));
        let (url, cut) = compose("", "", "Plan", &"word ".repeat(2000)).unwrap();
        assert!(cut && url.ends_with("&su=Plan"));
        assert!(compose("", "ann", "x", "y").unwrap_err().contains("\"ann\""));
        assert_eq!((answer_subject("Plan"), answer_subject("RE: Plan")), ("Re: Plan".into(), "RE: Plan".into()));
    }
}

//! Unread direct messages. Nubi asks for the newest line of each chat, never for its history: that needs no wide
//! permission, and Slack lets an app outside its store read history only once a minute.
use super::{decode_marks, encode, line, meeting, Batch, Fault, Item, Meeting, Net};
use chrono::{DateTime, Local};
use serde_json::Value;
use std::collections::HashMap;

/// See the direct chats and the names of people.
pub const SCOPE: &str = "im:read,users:read";
const API: &str = "https://slack.com/api";
/// Slack allows about 50 a minute; Nubi reads once a minute.
const CHATS_PER_READ: usize = 25;
const RECENT: usize = 10;

#[derive(Default)]
struct Chat { user: String, latest: f64, asked: u64, item: Option<Item>, meeting: Option<Meeting> }

#[derive(Default)]
pub struct Reader { chats: HashMap<String, Chat>, names: HashMap<String, String>, round: u64 }

fn call(net: &dyn Net, token: &str, path: &str) -> Result<Value, Fault> {
    let body = net.get(&format!("{API}/{path}"), token)?;
    if body["ok"] == true {
        return Ok(body);
    }
    let error = body["error"].as_str().unwrap_or("no answer");
    Err(match error {
        "invalid_auth" | "token_revoked" | "token_expired" | "account_inactive" | "not_authed" => Fault::SignedOut,
        "ratelimited" => Fault::Wait(60),
        _ => Fault::Other(format!("Slack said: {error}")),
    })
}

/// Slack writes "<https://x|x>", "<@U1>" and "<!here>". The bare address and plain words are left.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, (inside, after))) = rest.split_once('<').and_then(|(before, rest)| Some((before, rest.split_once('>')?))) {
        out.push_str(before);
        let (target, label) = inside.split_once('|').unwrap_or((inside, ""));
        out.push_str(match target.chars().next() {
            Some('@') => "@someone",
            Some('!' | '#') => if label.is_empty() { target.trim_start_matches(['!', '#']) } else { label },
            _ => target,
        });
        rest = after;
    }
    out.push_str(rest);
    decode_marks(&out)
}

impl Reader {
    pub fn read(&mut self, net: &dyn Net, token: &str, me: &str) -> Result<Batch, Fault> {
        self.round += 1;
        let (mut cursor, mut open) = (String::new(), Vec::new());
        // At most 600 chats.
        for _ in 0..3 {
            let page = call(net, token, &format!("users.conversations?types=im&exclude_archived=true&limit=200&cursor={}", encode(&cursor)))?;
            for chat in page["channels"].as_array().into_iter().flatten() {
                if let (Some(id), Some(user)) = (chat["id"].as_str(), chat["user"].as_str()) {
                    open.push(id.to_string());
                    self.chats.entry(id.into()).or_insert_with(|| Chat { user: user.into(), ..Default::default() });
                }
            }
            cursor = page["response_metadata"]["next_cursor"].as_str().unwrap_or("").into();
            if cursor.is_empty() {
                break;
            }
        }
        self.chats.retain(|id, _| open.contains(id));
        // The chats with the newest messages each time, the others in turn.
        let mut order: Vec<String> = self.chats.keys().cloned().collect();
        order.sort_by(|a, b| self.chats[b].latest.total_cmp(&self.chats[a].latest).then_with(|| a.cmp(b)));
        let mut others = order.split_off(RECENT.min(order.len()));
        others.sort_by_key(|id| self.chats[id].asked);
        order.extend(others.into_iter().take(CHATS_PER_READ - RECENT));
        for id in order {
            let info = call(net, token, &format!("conversations.info?channel={}", encode(&id)))?;
            self.keep(net, token, me, &id, &info["channel"])?;
        }
        let mut items: Vec<Item> = self.chats.values().filter_map(|chat| chat.item.clone()).collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.at_ms));
        Ok(Batch { items, meetings: self.chats.values().filter_map(|chat| chat.meeting.clone()).collect() })
    }

    fn name(&mut self, net: &dyn Net, token: &str, user: &str) -> Result<String, Fault> {
        if let Some(name) = self.names.get(user) {
            return Ok(name.clone());
        }
        let info = call(net, token, &format!("users.info?user={}", encode(user)))?;
        let profile = &info["user"]["profile"];
        let name = [&profile["display_name"], &profile["real_name"], &info["user"]["name"]].into_iter().filter_map(Value::as_str).find(|name| !name.is_empty()).unwrap_or("Someone");
        self.names.insert(user.into(), line(name, 60));
        Ok(line(name, 60))
    }

    fn keep(&mut self, net: &dyn Net, token: &str, me: &str, id: &str, info: &Value) -> Result<(), Fault> {
        let latest = &info["latest"];
        let stamp = latest["ts"].as_str().unwrap_or("0");
        let time: f64 = stamp.parse().unwrap_or(0.);
        let count = info["unread_count_display"].as_u64().unwrap_or(0);
        let theirs = latest["user"].as_str() != Some(me);
        let user = self.chats[id].user.clone();
        let new = time > self.chats[id].latest;
        let from = if (count > 0 || new) && theirs { self.name(net, token, &user)? } else { String::new() };
        let round = self.round;
        let Some(chat) = self.chats.get_mut(id) else { return Ok(()) };
        chat.asked = round;
        let at_ms = (time * 1000.) as i64;
        let text = plain(latest["text"].as_str().unwrap_or(""));
        let open = format!("https://slack.com/app_redirect?channel={}", encode(id));
        chat.item = (count > 0 && theirs).then(|| Item {
            id: format!("slack:{id}:{stamp}"),
            source: "slack".into(),
            from: from.clone(),
            text: if text.trim().is_empty() { "Sent a file".into() } else { line(&text, 160) },
            at_ms,
            open: open.clone(),
            reply: None,
        });
        // A later "ok, thanks" does not take the meeting away.
        if new && theirs {
            let sent = DateTime::from_timestamp_millis(at_ms).unwrap_or_default().with_timezone(&Local);
            if let Some(found) = meeting::in_text("", &text, sent) {
                chat.meeting = Some(Meeting {
                    id: format!("slack:{id}:{stamp}"),
                    source: "slack".into(),
                    title: format!("Meeting with {from}"),
                    from,
                    start_ms: found.start.timestamp_millis(),
                    end_ms: found.end.timestamp_millis(),
                    join: found.join,
                    open,
                });
            }
        }
        chat.latest = chat.latest.max(time);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    struct Fake { count: usize, newest: Mutex<HashMap<String, Value>>, asked: Mutex<Vec<String>> }
    impl Net for Fake {
        fn get(&self, url: &str, _: &str) -> Result<Value, Fault> {
            self.asked.lock().unwrap().push(url.into());
            if url.contains("users.conversations") {
                return Ok(json!({"ok": true, "channels": (0..self.count).map(|n| json!({"id": format!("D{n}"), "user": format!("U{n}")})).collect::<Vec<_>>()}));
            }
            if url.contains("users.info") { return Ok(json!({"ok": true, "user": {"profile": {"display_name": "", "real_name": "Ann Lee"}}})); }
            let id = url.split("channel=").nth(1).unwrap();
            Ok(json!({"ok": true, "channel": self.newest.lock().unwrap().get(id).cloned().unwrap_or(json!({}))}))
        }
        fn post(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, Fault> { unreachable!() }
    }
    fn message(user: &str, ts: &str, text: &str, unread: u32) -> Value { json!({"unread_count_display": unread, "latest": {"user": user, "ts": ts, "text": text}}) }

    #[test]
    fn unread_messages_wait_and_a_meeting_stays_after_a_later_word() {
        let net = Fake { count: 2, newest: Default::default(), asked: Default::default() };
        let put = |id: &str, value| net.newest.lock().unwrap().insert(id.into(), value);
        put("D0", message("U0", "1798000000.0001", "call 4pm <https://zoom.us/j/1?a=1&amp;b=2|zoom>", 1));
        put("D1", message("ME", "1798000001.0001", "I wrote this", 0));
        let mut reader = Reader::default();
        let batch = reader.read(&net, "k", "ME").unwrap();
        assert_eq!(batch.items.len(), 1);
        assert_eq!((batch.items[0].from.as_str(), batch.items[0].text.as_str()), ("Ann Lee", "call 4pm https://zoom.us/j/1?a=1&b=2"));
        assert_eq!((batch.meetings[0].title.as_str(), batch.meetings[0].join.as_str()), ("Meeting with Ann Lee", "https://zoom.us/j/1?a=1&b=2"));
        assert!(super::super::may_open(&batch.items[0].open));
        put("D0", message("U0", "1798000009.0001", "thanks <@U5> &amp; bye", 0));
        let batch = reader.read(&net, "k", "ME").unwrap();
        assert!(batch.items.is_empty() && batch.meetings.len() == 1);
    }

    #[test]
    fn many_chats_are_read_in_turn_and_within_the_limit() {
        let net = Fake { count: 60, newest: Default::default(), asked: Default::default() };
        let mut reader = Reader::default();
        for _ in 0..4 {
            net.asked.lock().unwrap().clear();
            reader.read(&net, "k", "ME").unwrap();
            assert!(net.asked.lock().unwrap().len() <= CHATS_PER_READ + 1);
        }
        assert!(reader.chats.values().all(|chat| chat.asked > 0), "every chat had its turn");
    }
}

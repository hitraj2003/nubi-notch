use super::*;
use std::net::UdpSocket;
use std::sync::atomic::AtomicU32;

#[derive(Default)]
struct Desk {
    count: Arc<AtomicU32>,
    saved: Arc<Mutex<Option<Keep>>>,
    full: bool,
}
impl Pc for Desk {
    fn view(&self, _phone: &str) -> Value {
        json!({ "count": self.count.load(Ordering::SeqCst) })
    }
    fn slow(&self, action: &Value) -> bool {
        action["do"] == "wait"
    }
    fn gone(&self, _phone: &str) {
        self.count.store(99, Ordering::SeqCst);
    }
    fn act(&self, phone: &str, action: &Value) -> Result<Value, String> {
        match action["do"].as_str() {
            Some("who") => Ok(json!(phone)),
            Some("wait") => {
                std::thread::sleep(Duration::from_millis(1500));
                Ok(json!("waited"))
            }
            Some("add") => Ok(json!(self.count.fetch_add(1, Ordering::SeqCst) + 1)),
            _ => Err("Unknown action".into()),
        }
    }
    fn save(&self, keep: &Keep) -> Result<(), String> {
        if self.full {
            return Err("The disk is full".into());
        }
        *lock(&self.saved) = Some(keep.clone());
        Ok(())
    }
}

struct Caller {
    endpoint: Endpoint,
}
struct Line {
    _connection: Connection,
    send: SendStream,
    recv: RecvStream,
}
impl Caller {
    async fn new() -> Self {
        Self { endpoint: Endpoint::builder(presets::N0).relay_mode(RelayMode::Disabled).bind().await.unwrap() }
    }
    async fn call(&self, server: &Server, first: Value) -> (Line, Value) {
        let connection = self.endpoint.connect(server.addr(), ALPN).await.unwrap();
        let (send, recv) = connection.open_bi().await.unwrap();
        let mut line = Line { _connection: connection, send, recv };
        write(&mut line.send, &first).await.unwrap();
        let answer = line.next().await.unwrap();
        (line, answer)
    }
}
impl Line {
    async fn any(&mut self) -> Result<Value, Error> {
        tokio::time::timeout(Duration::from_secs(10), read(&mut self.recv, 1 << 20)).await?
    }
    /// Without the addresses: which ones there are depends on the PC that runs the test.
    async fn next(&mut self) -> Result<Value, Error> {
        loop {
            let message = self.any().await?;
            if message.get("near").is_none() {
                return Ok(message);
            }
        }
    }
}
fn code(text: &str) -> String {
    text.split(':').nth(2).unwrap().into()
}
async fn server(desk: Desk) -> Server {
    Server::start(Keep::new(), desk, false).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_pairs_once_sees_changes_and_acts() {
    let desk = Desk::default();
    let (count, saved) = (desk.count.clone(), desk.saved.clone());
    let server = server(desk).await;
    let phone = Caller::new().await;
    let secret = code(&server.new_code());
    assert!(!server.watched());
    let (mut line, answer) = phone.call(&server, json!({ "pair": secret, "name": "My\u{7} iPhone" })).await;
    assert_eq!(answer, json!({ "ok": true }));
    assert_eq!(lock(&saved).as_ref().unwrap().phones[0].name, "My iPhone");
    assert_eq!(line.next().await.unwrap(), json!({ "view": { "count": 0 } }));
    assert!(server.watched());
    count.store(7, Ordering::SeqCst);
    assert_eq!(line.next().await.unwrap(), json!({ "view": { "count": 7 } }));
    write(&mut line.send, &json!({ "id": 1, "do": "add" })).await.unwrap();
    assert_eq!(line.next().await.unwrap(), json!({ "id": 1, "ok": 8 }));
    assert_eq!(line.next().await.unwrap(), json!({ "view": { "count": 8 } }));
    write(&mut line.send, &json!({ "id": 2, "do": "format C:" })).await.unwrap();
    assert_eq!(line.next().await.unwrap(), json!({ "id": 2, "error": "Unknown action" }));
    // The same phone comes back without a code; another one cannot use the old code.
    assert_eq!(phone.call(&server, json!({ "hello": 1 })).await.1, json!({ "ok": true }));
    let other = Caller::new().await;
    assert_eq!(other.call(&server, json!({ "pair": secret })).await.1["error"], "This code has run out");
    assert_eq!(server.phones().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_and_removed_phones_stay_out() {
    let server = server(Desk::default()).await;
    let phone = Caller::new().await;
    assert!(phone.call(&server, json!({ "hello": 1 })).await.1["error"].is_string());
    let (mut line, _) = phone.call(&server, json!({ "pair": code(&server.new_code()) })).await;
    line.next().await.unwrap();
    server.remove(&server.phones()[0].id).unwrap();
    // An action sent right after is not done, and the line ends.
    _ = write(&mut line.send, &json!({ "id": 1, "do": "add" })).await;
    assert!(line.next().await.is_err());
    assert!(phone.call(&server, json!({ "hello": 1 })).await.1["error"].is_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn codes_run_out_and_cannot_be_guessed() {
    let server = server(Desk::default()).await;
    let phone = Caller::new().await;
    let secret = code(&server.new_code());
    for _ in 0..WRONG_CODES {
        assert_eq!(phone.call(&server, json!({ "pair": "AAAAAAAAAAAAAAAA" })).await.1["error"], "This code is wrong");
    }
    assert_eq!(phone.call(&server, json!({ "pair": secret })).await.1["error"], "This code has run out");
    let secret = code(&server.new_code());
    lock(&server.inner.code).as_mut().unwrap().until = Instant::now();
    assert_eq!(phone.call(&server, json!({ "pair": secret })).await.1["error"], "This code has run out");
    assert!(server.phones().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_could_not_be_stored_is_not_let_in() {
    let server = server(Desk { full: true, ..Desk::default() }).await;
    let phone = Caller::new().await;
    assert_eq!(phone.call(&server, json!({ "pair": code(&server.new_code()) })).await.1["error"], "The disk is full");
    assert!(server.phones().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_is_too_long_ends_the_line() {
    let server = server(Desk::default()).await;
    let phone = Caller::new().await;
    let (mut line, _) = phone.call(&server, json!({ "pair": code(&server.new_code()) })).await;
    line.next().await.unwrap();
    line.send.write_all(&(MAX_IN as u32 + 1).to_be_bytes()).await.unwrap();
    assert!(line.next().await.is_err());
}

fn port(server: &Server) -> u16 {
    server.endpoint.bound_sockets().iter().find(|addr| addr.is_ipv4()).unwrap().port()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_port_stays_and_a_taken_one_does_not_stop_nubi() {
    let desk = Desk::default();
    let saved = desk.saved.clone();
    let first = server(desk).await;
    let usual = port(&first);
    let keep = lock(&saved).clone().unwrap();
    first.close().await;
    drop(first);
    let again = Server::start(keep.clone(), Desk::default(), false).await.unwrap();
    assert_eq!(port(&again), usual);
    again.close().await;
    drop(again);
    // Windows can take a moment to give the port back.
    let mut other = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, usual));
    for _ in 0..50 {
        if other.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        other = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, usual));
    }
    let _other = other.unwrap();
    let desk = Desk::default();
    let saved = desk.saved.clone();
    let moved = Server::start(keep, desk, false).await.unwrap();
    assert_ne!(port(&moved), usual);
    assert!(lock(&saved).is_none(), "the usual port is not forgotten");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_alone_is_enough_without_the_internet() {
    let server = server(Desk::default()).await;
    let phone = Endpoint::builder(presets::N0).relay_mode(RelayMode::Disabled).clear_address_lookup().bind().await.unwrap();
    let addr = EndpointAddr::new(server.endpoint.id()).with_ip_addr((Ipv4Addr::LOCALHOST, port(&server)).into());
    let connection = tokio::time::timeout(Duration::from_secs(10), phone.connect(addr, ALPN)).await.unwrap().unwrap();
    let (send, recv) = connection.open_bi().await.unwrap();
    let mut line = Line { _connection: connection, send, recv };
    write(&mut line.send, &json!({ "pair": code(&server.new_code()) })).await.unwrap();
    assert_eq!(line.next().await.unwrap(), json!({ "ok": true }));
    line.next().await.unwrap();
    let seen = server.phones().remove(0);
    assert!(server.online(&seen.id) && seen.near && seen.seen_ms > 0, "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_private_addresses_are_told() {
    let server = server(Desk::default()).await;
    let addresses = near(&server.endpoint);
    assert!(addresses.len() <= NEAR_MAX);
    for text in &addresses {
        let SocketAddr::V4(addr) = text.parse().unwrap() else { panic!("{text}") };
        assert!(addr.ip().is_private() && addr.port() == port(&server), "{text}");
    }
    let whole = server.new_code();
    assert_eq!(whole.splitn(4, ':').nth(3).unwrap_or_default(), addresses.join(","));
    assert_eq!(server.code(), Some(whole.clone()));
    let phone = Caller::new().await;
    let (mut line, _) = phone.call(&server, json!({ "pair": code(&whole) })).await;
    if !addresses.is_empty() {
        assert_eq!(line.any().await.unwrap(), json!({ "near": addresses }));
    }
}

#[test]
fn a_list_from_before_still_opens() {
    let old = json!({ "secret": vec![7; 32], "phones": [{ "id": "a", "name": "My iPhone" }] });
    let keep: Keep = serde_json::from_value(old).unwrap();
    assert_eq!((keep.port, keep.phones[0].seen_ms), (0, 0));
}

#[test]
fn a_public_address_of_the_same_home_is_near() {
    let at = |text: &str| text.parse::<SocketAddr>().unwrap();
    let own = [at("[2001:db8:1:2::10]:5000"), at("203.0.113.7:5000")];
    for near in ["192.168.1.9:1", "127.0.0.1:1", "[fe80::1]:1", "[::ffff:10.0.0.4]:1", "[2001:db8:1:2:aaaa::9]:1"] {
        assert!(local(&at(near), &own), "{near}");
    }
    for far in ["203.0.113.7:1", "8.8.8.8:1", "[2001:db8:1:3::10]:1"] {
        assert!(!local(&at(far), &own), "{far}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_action_holds_nothing_up_and_the_pc_can_speak_first() {
    let desk = Desk::default();
    let count = desk.count.clone();
    let server = Arc::new(server(desk).await);
    let phone = Caller::new().await;
    let (mut line, _) = phone.call(&server, json!({ "pair": code(&server.new_code()) })).await;
    line.next().await.unwrap();
    write(&mut line.send, &json!({ "id": 1, "do": "wait" })).await.unwrap();
    write(&mut line.send, &json!({ "id": 2, "do": "who" })).await.unwrap();
    let id = phone.endpoint.id().to_string();
    assert_eq!(line.next().await.unwrap(), json!({ "id": 2, "ok": id }));
    let (speaker, to) = (server.clone(), id.clone());
    assert!(tokio::task::spawn_blocking(move || speaker.push(&to, json!({ "term": { "text": "hi" } }))).await.unwrap());
    assert_eq!(line.next().await.unwrap(), json!({ "term": { "text": "hi" } }));
    assert_eq!(line.next().await.unwrap(), json!({ "id": 1, "ok": "waited" }));
    // What was opened for this phone is closed with its last line, and nothing can be sent any more.
    line._connection.close(0u32.into(), b"");
    for _ in 0..50 {
        if count.load(Ordering::SeqCst) == 99 { break }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(count.load(Ordering::SeqCst), 99);
    assert!(!tokio::task::spawn_blocking(move || server.push(&id, json!({}))).await.unwrap());
}

#[test]
fn a_typed_code_leads_both_sides_to_the_same_key() {
    let key = meeting_key("ABCDEFGHJKLMNPQR");
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    assert_eq!(hex(&key.to_bytes()), "e3b83f5a68e2d9c38f265bcfa4aba013b6d62b5e509490489cdc49671e949d50");
    assert_eq!(key.public().to_string(), "1a2021c20affd073f92bfeec4190bc5cd17a7e353d6910f44c046716226042cb");
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_types_the_code_is_told_the_real_key_once() {
    let server = server(Desk::default()).await;
    let phone = Caller::new().await;
    let secret = code(&server.new_code());
    // Alone, without a server on the internet: the test gives the address that the phone would look up.
    let place = Endpoint::builder(presets::N0).secret_key(meeting_key(&secret)).alpns(vec![ALPN.to_vec()]).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let (inner, main, accept) = (server.inner.clone(), server.endpoint.clone(), place.clone());
    tokio::spawn(async move {
        while let Some(incoming) = accept.accept().await {
            _ = introduce(incoming, inner.clone(), main.clone()).await;
        }
    });
    let ask = async |code: &str| {
        let connection = phone.endpoint.connect(place.addr(), ALPN).await.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        write(&mut send, &json!({ "pair": code, "name": "Typed" })).await.unwrap();
        read(&mut recv, 4096).await.unwrap()
    };
    assert_eq!(ask("AAAAAAAAAAAAAAAA").await["error"], "This code is wrong");
    let answer = ask(&secret).await;
    assert_eq!((&answer["ok"], answer["pc"].as_str()), (&json!(true), Some(server.endpoint.id().to_string().as_str())));
    assert_eq!(answer["near"], json!(near(&server.endpoint)));
    assert_eq!(ask(&secret).await["error"], "This code has run out");
    // From now on it uses the real key, without a code.
    assert_eq!(phone.call(&server, json!({ "hello": 1 })).await.1, json!({ "ok": true }));
}

#[tokio::test(flavor = "multi_thread")]
async fn where_to_tell_a_phone_is_stored_and_goes_with_it() {
    let desk = Desk::default();
    let saved = desk.saved.clone();
    let server = server(desk).await;
    let phone = Caller::new().await;
    phone.call(&server, json!({ "pair": code(&server.new_code()) })).await;
    let id = server.phones()[0].id.clone();
    let push = Push { topic: "nubi-a".into(), kinds: vec!["needs".into()] };
    server.set_push(&id, Some(push.clone())).unwrap();
    assert_eq!(lock(&saved).as_ref().unwrap().phones[0].push, Some(push));
    assert!(server.set_push("someone", None).is_err());
    server.remove(&id).unwrap();
    assert!(lock(&saved).as_ref().unwrap().phones.is_empty());
}

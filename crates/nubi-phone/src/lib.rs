//! The connection between Nubi and a paired phone. It knows nothing about agents: `Pc` says what the phone sees and does.
//!
//! iroh finds the other side by its key, encrypts everything end to end and proves who is calling, so a recorded message
//! cannot be sent again. A phone gets in only when its key is in `Keep::phones`, or once with a fresh code.
//!
//! One stream per connection. A message is its length (4 bytes, big endian) and JSON.
//! Phone: `{"hello":1}` or `{"pair":CODE,"name":NAME}` first, then `{"id":N,"do":ACTION,...}`.
//! Who types the code instead of scanning it meets the PC at a key made from the code: `meet`.
//! PC: `{"ok":true}` or `{"error":WHY}` first, then `{"near":[ADDRESS]}` and `{"view":...}` on every change and `{"id":N,"ok":...}` or `{"id":N,"error":WHY}`.
//! All messages, for the phone apps too: `docs/phone-messages.md`.
use iroh::endpoint::{presets, Connection, Incoming, RecvStream, SendStream};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey, TransportAddr};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::mpsc;

pub const ALPN: &[u8] = b"nubi/phone/1";
/// What a phone may send at once.
const MAX_IN: usize = 256 * 1024;
pub const CODE_LIVES: Duration = Duration::from_secs(120);
const WRONG_CODES: u32 = 5;
/// Addresses a phone is told. More would only slow its search down.
const NEAR_MAX: usize = 6;
/// Slow actions of one phone at the same time.
const BESIDE: usize = 6;
const LOOK: Duration = Duration::from_millis(400);
/// Letters that are not mistaken for each other.
const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Phone {
    pub id: String,
    pub name: String,
    /// When its last line was open, in milliseconds since 1970. 0: never.
    #[serde(default)]
    pub seen_ms: u64,
    /// That line went over the same network, not over the internet.
    #[serde(default)]
    pub near: bool,
    /// Where it wants to be told when it is not connected. None: nowhere.
    #[serde(default)]
    pub push: Option<Push>,
}

/// Its topic at ntfy.sh, a secret, and what it wants to hear about.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Push {
    pub topic: String,
    pub kinds: Vec<String>,
}

/// What must be stored, encrypted: the key of this PC and the phones that may connect.
#[derive(Serialize, Deserialize, Clone)]
pub struct Keep {
    secret: [u8; 32],
    /// The same at every start, so that a phone finds this PC again without the internet. 0: none yet.
    #[serde(default)]
    port: u16,
    pub phones: Vec<Phone>,
}
impl Keep {
    pub fn new() -> Self {
        Self { secret: SecretKey::generate().to_bytes(), port: 0, phones: Vec::new() }
    }
}
impl Default for Keep {
    fn default() -> Self {
        Self::new()
    }
}

pub trait Pc: Send + Sync + 'static {
    /// Everything this phone shows. Called often: it must be quick.
    fn view(&self, phone: &str) -> Value;
    /// One action of a fixed list. It must refuse what it does not know.
    fn act(&self, phone: &str, action: &Value) -> Result<Value, String>;
    /// This action may take long: it runs beside the others and does not hold them up.
    fn slow(&self, _action: &Value) -> bool {
        false
    }
    /// The last line of this phone ended.
    fn gone(&self, _phone: &str) {}
    /// The list of phones changed: store it. An error stops the pairing.
    fn save(&self, keep: &Keep) -> Result<(), String>;
}

struct Code {
    text: String,
    until: Instant,
    wrong: u32,
}

struct Line {
    phone: String,
    number: u64,
    push: mpsc::Sender<Value>,
}

struct Inner {
    pc: Box<dyn Pc>,
    keep: Mutex<Keep>,
    code: Mutex<Option<Code>>,
    /// All open lines; one phone can have two for a moment.
    lines: Mutex<Vec<Line>>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

/// The addresses of this PC on its own networks. Never a public one.
fn near(endpoint: &Endpoint) -> Vec<String> {
    let addr = endpoint.addr();
    let mut all: Vec<_> = addr.ip_addrs().filter(|addr| matches!(addr, SocketAddr::V4(v4) if v4.ip().is_private())).map(ToString::to_string).collect();
    all.sort();
    all.truncate(NEAR_MAX);
    all
}

/// The line in use goes to an address on this network.
/// None while no way is chosen: just after the start, and when the phone is gone.
fn is_near(connection: &Connection, endpoint: &Endpoint) -> Option<bool> {
    let own: Vec<_> = endpoint.addr().ip_addrs().copied().collect();
    let paths = connection.paths();
    let way = paths.iter().find(|path| path.is_selected())?;
    Some(matches!(way.remote_addr(), TransportAddr::Ip(addr) if local(addr, &own)))
}
/// `own`: the addresses of this PC. With IPv6, devices of one home have public addresses that share their first half.
fn local(addr: &SocketAddr, own: &[SocketAddr]) -> bool {
    let half = |ip: &std::net::Ipv6Addr| ip.octets()[..8].to_vec();
    match addr {
        SocketAddr::V4(v4) => v4.ip().is_private() || v4.ip().is_loopback() || v4.ip().is_link_local(),
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => v4.is_private() || v4.is_loopback(),
            None => v6.ip().is_loopback() || v6.ip().is_unicast_link_local() || v6.ip().is_unique_local() || own.iter().any(|own| matches!(own, SocketAddr::V6(own) if half(own.ip()) == half(v6.ip()))),
        },
    }
}

pub struct Server {
    endpoint: Endpoint,
    inner: Arc<Inner>,
    anywhere: bool,
    runtime: tokio::runtime::Handle,
}

impl Server {
    /// `anywhere`: over the internet. Without it only this network, for tests.
    pub async fn start(mut keep: Keep, pc: impl Pc, anywhere: bool) -> Result<Self, Error> {
        let bind = async |port: u16| -> Result<Endpoint, Error> {
            let mut builder = Endpoint::builder(presets::N0).secret_key(SecretKey::from_bytes(&keep.secret)).alpns(vec![ALPN.to_vec()]);
            if !anywhere {
                builder = builder.relay_mode(RelayMode::Disabled);
            }
            Ok(builder.bind_addr((Ipv4Addr::UNSPECIFIED, port))?.bind().await?)
        };
        let endpoint = match bind(keep.port).await {
            // Another program has the port: a different one for this time, and the usual one again at the next start.
            Err(_) if keep.port != 0 => bind(0).await?,
            result => result?,
        };
        if keep.port == 0 {
            keep.port = endpoint.bound_sockets().iter().find(|addr| addr.is_ipv4()).map_or(0, |addr| addr.port());
            // Not stored: the next start gets a new port, and a phone finds that over the internet.
            _ = pc.save(&keep);
        }
        let inner = Arc::new(Inner { pc: Box::new(pc), keep: Mutex::new(keep), code: Mutex::new(None), lines: Mutex::default() });
        let (accept, shared) = (endpoint.clone(), inner.clone());
        tokio::spawn(async move {
            while let Some(incoming) = accept.accept().await {
                let (shared, endpoint) = (shared.clone(), accept.clone());
                // A call that fails concerns only its caller.
                tokio::spawn(async move { _ = serve(incoming, shared, endpoint).await });
            }
        });
        Ok(Self { endpoint, inner, anywhere, runtime: tokio::runtime::Handle::current() })
    }

    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// The text for the picture on the PC: works once, for two minutes, and replaces the one before.
    pub fn new_code(&self) -> String {
        let random = SecretKey::generate().to_bytes();
        let text: String = random[..16].iter().map(|byte| LETTERS[(byte % 32) as usize] as char).collect();
        *lock(&self.inner.code) = Some(Code { text: text.clone(), until: Instant::now() + CODE_LIVES, wrong: 0 });
        let (code, inner, main, anywhere) = (text.clone(), self.inner.clone(), self.endpoint.clone(), self.anywhere);
        // Without it the picture still works, so a failure is not shown.
        self.runtime.spawn(async move { _ = meet(code, inner, main, anywhere).await });
        self.whole(&text)
    }

    /// With the addresses of this PC, so that pairing works without the internet too. "nubi:KEY:CODE:ADDRESS,ADDRESS"
    fn whole(&self, code: &str) -> String {
        let addresses = near(&self.endpoint).join(",");
        format!("nubi:{}:{code}{}{addresses}", self.endpoint.id(), if addresses.is_empty() { "" } else { ":" })
    }

    /// The code that still works, as in `new_code`.
    pub fn code(&self) -> Option<String> {
        lock(&self.inner.code).as_ref().filter(|code| Instant::now() < code.until).map(|code| self.whole(&code.text))
    }

    pub fn no_code(&self) {
        *lock(&self.inner.code) = None;
    }

    pub fn phones(&self) -> Vec<Phone> {
        lock(&self.inner.keep).phones.clone()
    }

    /// Someone has the app open.
    pub fn watched(&self) -> bool {
        !lock(&self.inner.lines).is_empty()
    }

    /// This phone has the app open.
    pub fn online(&self, id: &str) -> bool {
        lock(&self.inner.lines).iter().any(|line| line.phone == id)
    }

    /// Sends something to a phone that it did not ask for, over its newest line. Waits while the line is full; false: it is gone.
    /// Never call it from async code or while holding a lock that `Pc` needs.
    pub fn push(&self, id: &str, message: Value) -> bool {
        let line = lock(&self.inner.lines).iter().rev().find(|line| line.phone == id).map(|line| line.push.clone());
        line.is_some_and(|line| line.blocking_send(message).is_ok())
    }

    pub fn set_push(&self, id: &str, push: Option<Push>) -> Result<(), String> {
        let mut keep = lock(&self.inner.keep);
        let mut next = keep.clone();
        next.phones.iter_mut().find(|phone| phone.id == id).ok_or("This phone is not connected to the PC")?.push = push;
        self.inner.pc.save(&next)?;
        *keep = next;
        Ok(())
    }

    /// Ends its connection too, within `LOOK`. It is out even when storing that fails; then the error says so.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut keep = lock(&self.inner.keep);
        keep.phones.retain(|phone| phone.id != id);
        // Stored under the lock: an older list written later would let the phone in again.
        self.inner.pc.save(&keep)
    }

    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

impl Inner {
    /// The code that works now is this one.
    fn waits_for(&self, code: &str) -> bool {
        lock(&self.code).as_ref().is_some_and(|open| open.text == code && Instant::now() < open.until)
    }

    fn known(&self, id: &str) -> bool {
        lock(&self.keep).phones.iter().any(|phone| phone.id == id)
    }

    /// `near`: None keeps what was known. `store`: also on disk, for the next start; a new way is always stored.
    fn seen(&self, id: &str, near: Option<bool>, store: bool) {
        let mut keep = lock(&self.keep);
        let Some(phone) = keep.phones.iter_mut().find(|phone| phone.id == id) else { return };
        let near = near.unwrap_or(phone.near);
        let changed = near != phone.near;
        (phone.seen_ms, phone.near) = (now_ms(), near);
        if store || changed {
            _ = self.pc.save(&keep);
        }
    }

    fn pair(&self, id: &str, code: &str, name: &str) -> Result<(), String> {
        {
            let mut slot = lock(&self.code);
            let Some(open) = slot.as_mut().filter(|open| Instant::now() < open.until) else {
                *slot = None;
                return Err("This code has run out".into());
            };
            // The time it takes does not tell how much of it was right.
            let same = open.text.len() == code.len() && open.text.bytes().zip(code.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0;
            if !same {
                open.wrong += 1;
                if open.wrong >= WRONG_CODES {
                    *slot = None;
                }
                return Err("This code is wrong".into());
            }
            *slot = None;
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
        let name = if name.trim().is_empty() { "Phone".into() } else { name.trim().to_string() };
        let mut keep = lock(&self.keep);
        let mut next = keep.clone();
        next.phones.retain(|phone| phone.id != id);
        next.phones.push(Phone { id: id.into(), name, seen_ms: now_ms(), near: false, push: None });
        self.pc.save(&next)?;
        *keep = next;
        Ok(())
    }
}

/// The key at which the PC waits for a typed code. The phone makes the same one, so it knows it talks to who shows the code.
fn meeting_key(code: &str) -> SecretKey {
    SecretKey::from_bytes(&Sha256::digest(format!("nubi/code/1:{code}")).into())
}

/// Waits at the key of the code until it is used, run out or replaced. Whoever comes with the code is told the real key.
async fn meet(code: String, inner: Arc<Inner>, main: Endpoint, anywhere: bool) -> Result<(), Error> {
    let mut builder = Endpoint::builder(presets::N0).secret_key(meeting_key(&code)).alpns(vec![ALPN.to_vec()]);
    if !anywhere {
        builder = builder.relay_mode(RelayMode::Disabled);
    }
    let endpoint = builder.bind().await?;
    let mut calls = tokio::task::JoinSet::new();
    let mut look = tokio::time::interval(LOOK);
    while inner.waits_for(&code) {
        tokio::select! {
            _ = look.tick() => {}
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { break };
                let (inner, main) = (inner.clone(), main.clone());
                calls.spawn(async move { _ = introduce(incoming, inner, main).await });
            }
        }
    }
    // The one that used the code still reads its answer.
    _ = tokio::time::timeout(Duration::from_secs(8), async { while calls.join_next().await.is_some() {} }).await;
    endpoint.close().await;
    Ok(())
}

async fn introduce(incoming: Incoming, inner: Arc<Inner>, main: Endpoint) -> Result<(), Error> {
    let (connection, mut send, _recv, first) = greet(incoming).await?;
    let answer = match first["pair"].as_str() {
        Some(code) => inner.pair(&connection.remote_id().to_string(), code, first["name"].as_str().unwrap_or_default()),
        None => Err("Type the code that the PC shows".into()),
    };
    write(&mut send, &match answer {
        Ok(()) => json!({ "ok": true, "pc": main.id().to_string(), "near": near(&main) }),
        Err(error) => json!({ "error": error }),
    }).await?;
    send.finish()?;
    _ = tokio::time::timeout(Duration::from_secs(5), connection.closed()).await;
    Ok(())
}

async fn greet(incoming: Incoming) -> Result<(Connection, SendStream, RecvStream, Value), Error> {
    let connection = tokio::time::timeout(Duration::from_secs(15), incoming).await??;
    tokio::time::timeout(Duration::from_secs(10), async {
        let (send, mut recv) = connection.accept_bi().await?;
        let first = read(&mut recv, 4096).await?;
        Ok::<_, Error>((connection.clone(), send, recv, first))
    })
    .await?
}

async fn serve(incoming: Incoming, inner: Arc<Inner>, endpoint: Endpoint) -> Result<(), Error> {
    let (connection, mut send, recv, first) = greet(incoming).await?;
    let id = connection.remote_id().to_string();
    let entry = match first["pair"].as_str() {
        Some(code) => inner.pair(&id, code, first["name"].as_str().unwrap_or_default()),
        None if inner.known(&id) => Ok(()),
        None => Err("This phone is not connected to the PC".into()),
    };
    if let Err(error) = entry {
        write(&mut send, &json!({ "error": error })).await?;
        send.finish()?;
        // Give the phone time to read why.
        _ = tokio::time::timeout(Duration::from_secs(5), connection.closed()).await;
        return Ok(());
    }
    write(&mut send, &json!({ "ok": true })).await?;
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let (push, pushed) = mpsc::channel(32);
    lock(&inner.lines).push(Line { phone: id.clone(), number, push });
    inner.seen(&id, is_near(&connection, &endpoint), true);
    let result = talk(&connection, &mut send, recv_all(recv), pushed, &inner, &id, &endpoint).await;
    let last = {
        let mut lines = lock(&inner.lines);
        lines.retain(|line| line.number != number);
        !lines.iter().any(|line| line.phone == id)
    };
    if last {
        let (inner, id) = (inner.clone(), id.clone());
        _ = tokio::task::spawn_blocking(move || inner.pc.gone(&id)).await;
    }
    inner.seen(&id, None, true);
    connection.close(0u32.into(), b"");
    result
}

/// Reads on its own, because a read that is given up halfway would lose bytes.
fn recv_all(mut recv: RecvStream) -> mpsc::Receiver<Value> {
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        while let Ok(message) = read(&mut recv, MAX_IN).await {
            if tx.send(message).await.is_err() {
                break;
            }
        }
    });
    rx
}

async fn talk(connection: &Connection, send: &mut SendStream, mut messages: mpsc::Receiver<Value>, mut pushed: mpsc::Receiver<Value>, inner: &Arc<Inner>, id: &str, endpoint: &Endpoint) -> Result<(), Error> {
    let (mut shown, mut told) = (Value::Null, Vec::new());
    let mut look = tokio::time::interval(LOOK);
    look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut beside = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = connection.closed() => return Ok(()),
            _ = look.tick() => {
                if !inner.known(id) {
                    return Ok(());
                }
                inner.seen(id, is_near(connection, endpoint), false);
                let addresses = near(endpoint);
                if addresses != told {
                    write(send, &json!({ "near": addresses })).await?;
                    told = addresses;
                }
                let view = inner.pc.view(id);
                if view != shown {
                    write(send, &json!({ "view": view })).await?;
                    shown = view;
                }
            }
            Some(message) = pushed.recv() => write(send, &message).await?,
            Some(answer) = beside.join_next() => write(send, &answer.unwrap_or(Value::Null)).await?,
            message = messages.recv() => {
                let Some(message) = message else { return Ok(()) };
                // It may have been removed since the last look.
                if !inner.known(id) {
                    return Ok(());
                }
                if !inner.pc.slow(&message) {
                    write(send, &act(inner.clone(), id.into(), message).await).await?;
                } else if beside.len() < BESIDE {
                    beside.spawn(act(inner.clone(), id.into(), message));
                } else {
                    write(send, &json!({ "id": message["id"], "error": "The PC is still busy. Try again in a moment." })).await?;
                }
            }
        }
    }
}

async fn act(inner: Arc<Inner>, phone: String, message: Value) -> Value {
    let number = message["id"].clone();
    let answer = tokio::task::spawn_blocking(move || inner.pc.act(&phone, &message)).await.unwrap_or_else(|_| Err("Nubi could not do this".into()));
    match answer {
        Ok(value) => json!({ "id": number, "ok": value }),
        Err(error) => json!({ "id": number, "error": error }),
    }
}

async fn read(recv: &mut RecvStream, limit: usize) -> Result<Value, Error> {
    let mut size = [0; 4];
    recv.read_exact(&mut size).await?;
    let size = u32::from_be_bytes(size) as usize;
    if size > limit {
        return Err("message too long".into());
    }
    let mut bytes = vec![0; size];
    recv.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn write(send: &mut SendStream, value: &Value) -> Result<(), Error> {
    let bytes = serde_json::to_vec(value)?;
    send.write_all(&u32::try_from(bytes.len())?.to_be_bytes()).await?;
    send.write_all(&bytes).await?;
    Ok(())
}

#[cfg(test)]
mod tests;

//! What is synced and where it lies on this PC. A fixed list of what is allowed; everything else does not exist for Nubi.
//! A file is known by its name on all PCs: `rules/claude/CLAUDE.md`, `memory/claude/<project>/notes.md`, `skills/agents/<skill>/SKILL.md`.
use crate::{seal::{digest, hex}, Fault};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ};

pub const MAX_FILE: u64 = 1 << 20;
pub const MAX_FILES: usize = 5_000;
pub const MAX_TOTAL: u64 = 50 << 20;
/// Parts of a name. Deeper folders are not looked into.
const MAX_PARTS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Rules, Memory, Skills }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Program { Claude, Codex, Agents }

/// All that is synced: the kind, whose folder, and the file or folder in it.
const ALLOW: [(Kind, Program, &str); 6] = [
    (Kind::Rules, Program::Claude, "CLAUDE.md"),
    (Kind::Rules, Program::Codex, "AGENTS.md"),
    // In it: a folder for each project, and in that one `memory`.
    (Kind::Memory, Program::Claude, "projects"),
    (Kind::Skills, Program::Claude, "skills"),
    (Kind::Skills, Program::Codex, "skills"),
    (Kind::Skills, Program::Agents, "skills"),
];

/// Types of file a skill may consist of. Memory is `.md` only.
const TYPES: &str = " md txt json yaml yml toml csv xml html css svg js mjs cjs ts tsx jsx py ps1 sh bat rs go rb lua sql tmpl template png jpg jpeg gif webp ico pdf ttf otf woff woff2 ";
/// Never, also inside a skill. Names that begin with a dot (`.credentials.json`, `.env`) are never read either.
const NEVER: [&str; 11] = ["auth.json", "credentials.json", "settings.json", "settings.local.json", "config.toml", "token.json", "tokens.json", "secrets.json", "node_modules", "__pycache__", "venv"];

impl Kind {
    pub fn id(self) -> &'static str {
        match self { Self::Rules => "rules", Self::Memory => "memory", Self::Skills => "skills" }
    }
    pub fn of(name: &str) -> Option<Self> {
        let first = name.split('/').next()?;
        [Self::Rules, Self::Memory, Self::Skills].into_iter().find(|kind| kind.id() == first)
    }
}

struct Home {
    name: String,
    program: Program,
    /// The real folder.
    root: PathBuf,
}

/// The folders of the programs on this PC, given by the caller. Tests give folders of their own.
pub struct Places {
    homes: Vec<Home>,
    /// Folders the person works in. Claude's memory belongs to one of them.
    projects: Vec<PathBuf>,
}

/// Project id to the name Claude gives its folder on this PC.
pub type Folders = BTreeMap<String, String>;

pub struct Found {
    pub name: String,
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub hash: String,
    pub changed_ms: i64,
    /// The file has a second name on this disk (hard link). It is read, but writing would tear the two apart.
    pub twin: bool,
}

#[derive(Default)]
pub struct Scan {
    /// By `key`.
    pub files: BTreeMap<String, Found>,
    /// Files that are there but not used, and why. They are neither sent nor overwritten, and do not count as deleted.
    /// Without a reason: the same file as another one, so there is nothing to say.
    pub held: BTreeMap<String, &'static str>,
    /// Links that lead out of the allowed places. Not followed.
    pub outside: Vec<PathBuf>,
    /// Half-written files of an earlier run.
    pub leftovers: Vec<PathBuf>,
    /// Names of folders that could not be read.
    blind: Vec<String>,
    twins: BTreeSet<(u32, u64)>,
    total: u64,
}

/// Windows does not tell `Skill.md` from `SKILL.md`, so neither do we.
pub fn key(name: &str) -> String {
    name.to_lowercase()
}

pub fn content_hash(bytes: &[u8]) -> String {
    hex::text(&Sha256::digest(bytes))
}

/// A part of a name that Windows takes as it is, and that cannot lead anywhere else.
fn plain(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || (stem.chars().count() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")));
    !part.is_empty() && part.len() <= 120 && !device && !part.starts_with('.') && !part.ends_with(['.', ' '])
        && !part.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
}

fn allowed(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    let (Some(kind), Some(last)) = (Kind::of(name), parts.last()) else { return false };
    let ending = last.rsplit_once('.').map(|(_, ending)| ending.to_lowercase());
    let safe = parts.len() <= MAX_PARTS && parts.iter().all(|part| plain(part) && !NEVER.contains(&part.to_lowercase().as_str()));
    safe && match kind {
        Kind::Rules => parts.len() == 3,
        Kind::Memory => parts.len() >= 4 && ending.as_deref() == Some("md"),
        // A file without an ending is a licence or a script, no database.
        Kind::Skills => parts.len() >= 4 && ending.is_none_or(|ending| !ending.contains(' ') && TYPES.contains(&format!(" {ending} "))),
    }
}

fn is_link(path: &Path) -> bool {
    // True for junctions too.
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

impl Places {
    /// `claude`: one folder for each account, with a name that is the same on all PCs; the first is the main one.
    /// `agents`: the folder with the skills both programs share. A folder that does not exist is left out, now and for writing.
    pub fn new(claude: &[(&str, PathBuf)], codex: Option<PathBuf>, agents: Option<PathBuf>, projects: Vec<PathBuf>) -> Self {
        let mut homes: Vec<Home> = Vec::new();
        let claude = claude.iter().map(|(name, root)| (key(name), Program::Claude, root.clone()));
        let others = [("codex", Program::Codex, codex), ("agents", Program::Agents, agents)];
        for (name, program, root) in claude.chain(others.into_iter().filter_map(|(name, program, root)| Some((name.to_string(), program, root?)))) {
            let Ok(root) = root.canonicalize() else { continue };
            // A second account may be a link to the first one.
            if root.is_dir() && plain(&name) && !homes.iter().any(|home| home.name == name || (home.root == root && home.program == program)) {
                homes.push(Home { name, program, root });
            }
        }
        Self { homes, projects }
    }

    /// Where a file belongs here. Nothing: not allowed, no such place on this PC, or a link is in the way.
    pub fn place(&self, name: &str, folders: &Folders) -> Option<PathBuf> {
        if !allowed(name) {
            return None;
        }
        let mut parts = name.split('/').skip(1);
        let home = parts.next().and_then(|name| self.homes.iter().find(|home| home.name == name))?;
        let (kind, _, spot) = ALLOW.into_iter().find(|(kind, program, _)| Some(*kind) == Kind::of(name) && *program == home.program)?;
        let mut below: Vec<&str> = vec![spot];
        match kind {
            Kind::Rules if parts.next()? != spot => return None,
            Kind::Memory => below.extend([folders.get(parts.next()?)?.as_str(), "memory"]),
            Kind::Rules | Kind::Skills => {}
        }
        below.extend(parts);
        let mut path = home.root.clone();
        for (at, part) in below.iter().enumerate() {
            path.push(part);
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                // Folders on the way, a file at the end, and never a link.
                Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() == (at + 1 < below.len()) => {}
                _ => return None,
            }
        }
        Some(path)
    }

    fn inside(&self, real: &Path) -> bool {
        self.homes.iter().any(|home| {
            let first = real.strip_prefix(&home.root).ok().and_then(|rest| rest.components().next()).map(|part| key(&part.as_os_str().to_string_lossy()));
            first.is_some_and(|first| ALLOW.iter().any(|(_, program, spot)| *program == home.program && key(spot) == first))
        })
    }

    /// A link is never followed. When it leads to an allowed place, the file is read there.
    fn note_link(&self, link: &Path, scan: &mut Scan) {
        if !link.canonicalize().is_ok_and(|real| self.inside(&real)) {
            scan.outside.push(link.into());
        }
    }

    pub fn scan(&self, folders: &Folders) -> Result<Scan, Fault> {
        let mut scan = Scan::default();
        for home in &self.homes {
            if !home.root.is_dir() {
                // The whole folder is away, for example with its drive. Its files are not deleted.
                scan.blind.extend([Kind::Rules, Kind::Memory, Kind::Skills].map(|kind| format!("{}/{}/", kind.id(), home.name)));
                continue;
            }
            // Beside the rules; the folders below are walked anyway.
            let beside = fs::read_dir(&home.root).into_iter().flatten().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(TEMP));
            scan.leftovers.extend(beside.map(|entry| entry.path()));
            for (kind, _, spot) in ALLOW.into_iter().filter(|(_, program, _)| *program == home.program) {
                let (path, name) = (home.root.join(spot), format!("{}/{}", kind.id(), home.name));
                if is_link(&path) {
                    self.note_link(&path, &mut scan);
                    continue;
                }
                match kind {
                    Kind::Rules if path.is_file() => file(&path, format!("{name}/{spot}"), &mut scan),
                    Kind::Rules => {}
                    Kind::Skills => self.walk(&path, &name, &mut scan),
                    Kind::Memory => for (project, folder) in folders {
                        let (project_folder, name) = (path.join(folder), format!("{name}/{project}"));
                        let memory = project_folder.join("memory");
                        let link = [project_folder, memory.clone()].into_iter().find(|path| is_link(path));
                        match link {
                            Some(link) => self.note_link(&link, &mut scan),
                            None => self.walk(&memory, &name, &mut scan),
                        }
                    },
                }
            }
        }
        if scan.files.len() > MAX_FILES || scan.total > MAX_TOTAL {
            return Err(Fault::Other(format!("There are more than {MAX_FILES} files or {} MB to sync. Nubi sends nothing.", MAX_TOTAL >> 20)));
        }
        Ok(scan)
    }

    fn walk(&self, folder: &Path, name: &str, scan: &mut Scan) {
        let list = match fs::read_dir(folder) {
            Ok(list) => list.collect::<Result<Vec<_>, _>>(),
            Err(error) if error.kind() == ErrorKind::NotFound => return,
            Err(error) => Err(error),
        };
        // A folder that cannot be read has not lost its files.
        let Ok(mut list) = list else { return scan.blind.push(key(name) + "/") };
        list.sort_by_key(|entry| entry.file_name());
        for entry in list {
            let (path, part) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
            let below = format!("{name}/{part}");
            if part.starts_with(TEMP) {
                scan.leftovers.push(path);
            } else if !plain(&part) || NEVER.contains(&key(&part).as_str()) || below.split('/').count() > MAX_PARTS || scan.total > MAX_TOTAL {
                continue;
            } else if is_link(&path) {
                self.note_link(&path, scan);
            } else if path.is_dir() {
                self.walk(&path, &below, scan);
            } else if allowed(&below) {
                file(&path, below, scan);
            }
        }
    }

    /// Folders of Claude's projects that have a memory of their own.
    pub fn memories(&self) -> BTreeSet<String> {
        let mut all = BTreeSet::new();
        for home in self.homes.iter().filter(|home| home.program == Program::Claude) {
            let projects = home.root.join("projects");
            for entry in fs::read_dir(&projects).ok().filter(|_| !is_link(&projects)).into_iter().flatten().flatten() {
                let memory = entry.path().join("memory");
                let any = !is_link(&entry.path()) && !is_link(&memory) && fs::read_dir(&memory).is_ok_and(|mut files| files.next().is_some());
                if any {
                    all.insert(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        all
    }

    /// The known projects: Claude's folder name, what the person calls it, and its address in Git.
    pub fn projects(&self) -> Vec<(String, String, Option<String>)> {
        self.projects.iter().map(|path| (claude_folder(path), path.file_name().unwrap_or_default().to_string_lossy().into_owned(), git_address(path))).collect()
    }
}

impl Scan {
    /// The file is there, or may be there, but this round leaves it alone.
    pub fn holds(&self, key: &str) -> bool {
        self.held.contains_key(key) || self.blind.iter().any(|folder| key.starts_with(folder))
    }
}

fn file(path: &Path, name: String, scan: &mut Scan) {
    let mut read = || -> io::Result<Result<Found, &'static str>> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        if meta.len() > MAX_FILE {
            return Ok(Err("larger than 1 MB"));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let (names, id) = links(&file)?;
        if names > 1 && !scan.twins.insert(id) {
            return Ok(Err(""));
        }
        let changed_ms = meta.modified()?.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as i64);
        Ok(Ok(Found { hash: content_hash(&bytes), path: path.into(), name: name.clone(), bytes, changed_ms, twin: names > 1 }))
    };
    match read() {
        Ok(Ok(found)) => {
            scan.total += found.bytes.len() as u64;
            scan.files.insert(key(&name), found);
        }
        Ok(Err(why)) => { scan.held.insert(key(&name), why); }
        Err(_) => { scan.held.insert(key(&name), "in use by another program"); }
    }
}

/// How many names the file has on this disk, and what the disk knows it by.
fn links(file: &File) -> io::Result<(u32, (u32, u64))> {
    // SAFETY: plain numbers, for which zero is valid. Windows fills them; the handle is open as long as `file`.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((info.nNumberOfLinks, (info.dwVolumeSerialNumber, u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow))))
}

/// Begins with a dot, so it is never read as a file of the person.
const TEMP: &str = ".nubi-sync-";

/// Writes a file completely or not at all, and only while it is still the one that was read (`old`). False: it changed meanwhile.
/// `keep` gets the old content first. No `new`: the file goes.
pub fn put(path: &Path, old: Option<&str>, new: Option<&[u8]>, keep: &dyn Fn(&[u8]) -> io::Result<()>) -> io::Result<bool> {
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    let temp = folder.join(format!("{TEMP}{}.tmp", hex::text(&crate::seal::random::<8>().map_err(|_| ErrorKind::Other)?)));
    if let Some(new) = new {
        fs::create_dir_all(folder)?;
        let mut file = File::create_new(&temp)?;
        file.write_all(new).and_then(|()| file.sync_all()).inspect_err(|_| { let _ = fs::remove_file(&temp); })?;
    }
    cut("temp written")?;
    let done = swap(path, old, new.map(|_| temp.as_path()), keep);
    if new.is_some() && !matches!(done, Ok(true)) {
        let _ = fs::remove_file(&temp);
    }
    done
}

fn swap(path: &Path, old: Option<&str>, temp: Option<&Path>, keep: &dyn Fn(&[u8]) -> io::Result<()>) -> io::Result<bool> {
    // While this is open nobody else can write into the file.
    let held = match OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).open(path) {
        Ok(mut file) => {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Some((file, bytes))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if held.as_ref().map(|(_, bytes)| content_hash(bytes)).as_deref() != old {
        return Ok(false);
    }
    if let Some((_, bytes)) = &held {
        keep(bytes)?;
    }
    match temp {
        Some(temp) => fs::rename(temp, path)?,
        None if held.is_some() => fs::remove_file(path)?,
        None => {}
    }
    Ok(true)
}

#[cfg(not(test))]
pub(crate) fn cut(_: &str) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
thread_local!(pub(crate) static CUT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) });

/// Tests end the program at any of these places, one after the other.
#[cfg(test)]
pub(crate) fn cut(at: &str) -> io::Result<()> {
    match CUT.get() {
        Some(0) => Err(io::Error::other(format!("cut off: {at}"))),
        left => {
            CUT.set(left.map(|left| left - 1));
            Ok(())
        }
    }
}

// ---- Projects

/// Claude names the folder of a project after its path: everything but letters and digits becomes `-`.
pub fn claude_folder(project: &Path) -> String {
    project.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

pub fn project_id(address: &str) -> String {
    hex::text(&digest("project", &[address.as_bytes()])[..8])
}

/// `github.com/person/shop`, and `//part` for a folder inside it. The same on every PC.
fn git_address(project: &Path) -> Option<String> {
    let root = project.ancestors().find(|folder| folder.join(".git").exists())?;
    let mut git = root.join(".git");
    if git.is_file() {
        // A worktree: the file names a folder in the main one, and that folder names the main one.
        git = root.join(fs::read_to_string(&git).ok()?.strip_prefix("gitdir:")?.trim());
        if let Ok(common) = fs::read_to_string(git.join("commondir")) {
            git = git.join(common.trim());
        }
    }
    let address = remote_address(&fs::read_to_string(git.join("config")).ok()?)?;
    let below = project.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/").to_lowercase();
    Some(if below.is_empty() { address } else { format!("{address}//{below}") })
}

fn remote_address(config: &str) -> Option<String> {
    let mut remote = false;
    let url = config.lines().map(str::trim).find_map(|line| {
        if line.starts_with('[') {
            remote = line == "[remote \"origin\"]";
        }
        line.strip_prefix("url").filter(|_| remote)?.trim_start().strip_prefix('=')
    })?.trim().replace('\\', "/");
    let rest = match url.split_once("://") {
        Some((scheme, rest)) if ["https", "http", "ssh", "git"].contains(&scheme) => rest.to_string(),
        Some(_) => return None,
        // `git@github.com:person/shop.git`; a drive letter is a folder on this PC.
        None => {
            let (host, path) = url.split_once(':').filter(|(host, _)| host.len() > 1 && !host.contains('/'))?;
            format!("{host}/{path}")
        }
    };
    let (host, path) = rest.split_once('/')?;
    // Without a name or password in front, and without a port.
    let host = host.rsplit('@').next()?.split(':').next()?;
    let path = path.trim_matches('/').trim_end_matches(".git");
    (!host.is_empty() && !path.is_empty()).then(|| format!("{host}/{path}").to_lowercase())
}

// ---- Things that look like a password or a key

#[derive(Debug, PartialEq)]
pub struct Finding {
    pub line: usize,
    pub what: &'static str,
    /// Stands for the thing itself, so that a yes counts for this one only.
    pub mark: String,
}

/// How keys of well-known services begin, and how long they are at least.
const KEYS: [(&str, usize); 22] = [
    ("sk-", 20), ("sk_live_", 20), ("rk_live_", 20), ("ghp_", 20), ("gho_", 20), ("ghu_", 20), ("ghs_", 20), ("ghr_", 20), ("github_pat_", 20), ("glpat-", 20), ("xoxb-", 20),
    ("xoxp-", 20), ("xoxa-", 20), ("xoxe", 20), ("xapp-", 20), ("AKIA", 20), ("ASIA", 20), ("AIza", 30), ("ya29.", 20), ("npm_", 30), ("hf_", 30), ("figd_", 20),
];
const NAMES: [&str; 12] = ["password", "passwd", "passwort", "kennwort", "secret", "api_key", "api-key", "apikey", "token", "access_key", "private_key", "access-key"];
/// What may stand around a name or a value.
const QUOTES: [char; 5] = ['"', '\'', '`', '*', ' '];

pub fn secrets(bytes: &[u8]) -> Vec<Finding> {
    let text = String::from_utf8_lossy(bytes);
    let binary = bytes.contains(&0);
    let mut all = Vec::new();
    for (at, line) in text.lines().enumerate() {
        let mut found = |what, thing: &str| all.push(Finding { line: at + 1, what, mark: hex::text(&digest("secret", &[thing.as_bytes()])) });
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
            found("a private key", &text);
        }
        for word in line.split(|c: char| !c.is_ascii_alphanumeric() && !"-_.".contains(c)) {
            let digits = word.chars().any(|c| c.is_ascii_digit());
            let mixed = digits && word.chars().any(|c| c.is_ascii_uppercase()) && word.chars().any(|c| c.is_ascii_lowercase());
            let ticket = word.starts_with("eyJ") && word.matches('.').count() == 2;
            if (digits && KEYS.iter().any(|(start, length)| word.starts_with(start) && word.len() >= *length)) || (ticket && word.len() >= 40) {
                found("a key", word);
            } else if !binary && mixed && (40..=200).contains(&word.len()) && word.chars().all(|c| c.is_ascii_alphanumeric()) && !line.contains(";base64,") {
                found("a long random word", word);
            }
        }
        if let Some((_, rest)) = line.split_once("://") {
            let host = rest.split(['/', ' ', '"', '\'']).next().unwrap_or("");
            let word = host.rsplit_once('@').and_then(|(who, _)| who.split_once(':')).map_or("", |(_, word)| word);
            if !word.is_empty() && !word.starts_with(['$', '<', '{']) {
                found("a password in an address", word);
            }
        }
        // Only when both have the same length do places in one fit the other.
        let small = line.to_lowercase();
        for name in NAMES.iter().filter(|_| !binary && small.len() == line.len()) {
            let Some(rest) = small.find(name).and_then(|at| line.get(at + name.len()..)) else { continue };
            let Some(value) = rest.trim_start_matches(QUOTES).strip_prefix([':', '=']) else { continue };
            let value = value.trim_start_matches(QUOTES).split([' ', '"', '\'', '`', ',', ';']).next().unwrap_or("");
            // Not a placeholder and not a word: it has letters and digits.
            if value.chars().count() >= 8 && value.chars().any(|c| c.is_ascii_digit()) && value.chars().any(char::is_alphabetic) && !value.contains(['$', '<', '{', '(', '/']) {
                found("a password", value);
                break;
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_list_is_allowed() {
        for name in ["rules/claude/CLAUDE.md", "memory/claude/p1/MEMORY.md", "skills/agents/review/SKILL.md", "skills/claude/a/scripts/run.py", "skills/claude/a/LICENSE"] {
            assert!(allowed(name), "{name}");
        }
        for name in [
            "rules/claude/sub/CLAUDE.md", "memory/claude/p1/chat.jsonl", "memory/claude/x.md", "skills/claude/SKILL.md", "skills/claude/a/auth.json", "skills/claude/a/Settings.json",
            "skills/claude/a/.env", "skills/claude/a/data.db", "skills/claude/../a/x.md", "skills/claude/a/..", "skills/claude/a//x.md", "skills/claude/a\\b/x.md", "skills/claude/C:/x.md",
            "skills/claude/a/x.md:stream", "skills/claude/a/nul.md", "skills/claude/a/COM1.txt", "skills/claude/a /x.md", "skills/claude/a./x.md", "other/claude/a/x.md", "", "skills",
            "skills/claude/a/node_modules/b/x.js", "/skills/claude/a/x.md",
        ] {
            assert!(!allowed(name), "{name}");
        }
    }

    #[test]
    fn a_project_has_one_address_on_all_pcs() {
        let of = |url: &str| remote_address(&format!("[core]\n\turl = wrong\n[remote \"origin\"]\n\turl = {url}\n[branch \"main\"]\n\turl = wrong"));
        for url in ["https://github.com/Me/Shop.git", "git@github.com:me/shop.git", "ssh://git@github.com:22/me/shop", "https://me:ghp_123@github.com/me/shop/"] {
            assert_eq!(of(url).as_deref(), Some("github.com/me/shop"), "{url}");
        }
        for url in ["C:\\repos\\shop", "C:/repos/shop", "/srv/shop", "file:///srv/shop", "../shop"] {
            assert_eq!(of(url), None, "{url}");
        }
        assert_eq!(claude_folder(Path::new(r"C:\Fig\my shop_2")), "C--Fig-my-shop-2");
    }

    #[test]
    fn passwords_and_keys_are_noticed_but_not_every_word() {
        let what = |text: &str| secrets(text.as_bytes()).into_iter().map(|it| it.what).next();
        for text in [
            "use ghp_abcdefghij1234567890abcdefghij", "KEY=sk-ant-api03-abcdefgh12345678", "-----BEGIN OPENSSH PRIVATE KEY-----", "Password: hunter2hunter2", "\"api_key\": \"abc123def456\"",
            "postgres://me:geheim@db.example.com/x", "aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dF3gH5jK7mN9", "AKIAABCDEFGHIJKLMNO1",
        ] {
            assert!(what(text).is_some(), "{text}");
        }
        for text in [
            "Never write a password into a file.", "token: ask the person", "password = $PASSWORD1", "The secret: be short", "color token: surface-sunken", "see https://github.com/me/shop",
            "commit 0123456789abcdef0123456789abcdef01234567", "mail me@example.com: tomorrow", "task-based and risk-free",
        ] {
            assert_eq!(what(text), None, "{text}");
        }
        let (one, two) = (secrets(b"password: abcdefg1"), secrets(b"x\npassword: abcdefg1"));
        assert!(one[0].mark == two[0].mark && two[0].line == 2);
    }
}

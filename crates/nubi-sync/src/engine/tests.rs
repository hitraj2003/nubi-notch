//! Pretend PCs in temp folders and a pretend GitHub in memory. Nothing here reads or writes the person's real folders.
use super::*;
use crate::pcs::Step;
use crate::places::CUT;
use crate::store::Pretend;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct World {
    dir: PathBuf,
    hub: Pretend,
    now: Clock,
}

/// The time all pretend PCs share. Files get it too.
#[derive(Clone)]
struct Clock(Arc<AtomicI64>);

impl Clock {
    fn get(&self) -> i64 {
        self.0.load(Ordering::Relaxed)
    }
    fn set(&self, now: i64) {
        self.0.store(now, Ordering::Relaxed);
    }
}

struct Machine {
    home: PathBuf,
    now: Clock,
    engine: Engine,
}

fn world() -> World {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("nubi-sync-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    World { dir, hub: Pretend::default(), now: Clock(Arc::new(AtomicI64::new(now))) }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// One Claude account, Codex, the shared skills, and every folder in `work` as a project.
fn places(home: &Path) -> Places {
    let projects = fs::read_dir(home.join("work")).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    Places::new(&[("claude", home.join(".claude")), ("claude-work", home.join(".claude-work"))], Some(home.join(".codex")), Some(home.join(".agents")), projects)
}

impl World {
    fn home(&self, name: &str) -> PathBuf {
        let home = self.dir.join(name);
        for folder in [".claude", ".codex", ".agents", "work"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        home
    }
    fn hub(&self) -> Box<dyn Remote> {
        Box::new(self.hub.clone())
    }
    /// Later, by more than the quiet time.
    fn later(&self) -> i64 {
        self.now.set(self.now.get() + 40_000);
        self.now.get()
    }
    fn first(&self, name: &str) -> (Machine, String) {
        let home = self.home(name);
        let (engine, code) = Engine::create(&home.join("nubi"), name, places(&home), self.hub(), self.now.get()).unwrap();
        (Machine { home, engine, now: self.now.clone() }, code.to_string())
    }
    fn asking(&self, name: &str) -> Machine {
        let home = self.home(name);
        let engine = Engine::join(&home.join("nubi"), name, places(&home), self.hub(), self.now.get()).unwrap();
        Machine { home, engine, now: self.now.clone() }
    }
    /// Joins as a person would do it: compares the codes and says yes on both.
    fn join(&self, old: &mut Machine, name: &str) -> Machine {
        let mut new = self.asking(name);
        old.look(self).unwrap();
        new.look(self).unwrap();
        old.look(self).unwrap();
        let (there, here) = (old.engine.view().joins, new.engine.view().joins);
        assert_eq!((there.len(), &there[0].code, there[0].name.as_str()), (1, &here[0].code, name));
        old.engine.answer(&there[0].id, true, self.later()).unwrap();
        new.engine.answer(&here[0].id, true, self.later()).unwrap();
        new
    }
    fn pair(&self) -> (Machine, Machine) {
        let (mut a, _) = self.first("a");
        let b = self.join(&mut a, "b");
        (a, b)
    }
    /// Everybody looks until nothing moves any more.
    fn settle(&self, pcs: &mut [&mut Machine]) {
        for _ in 0..3 {
            for pc in pcs.iter_mut() {
                pc.look(self).unwrap();
            }
        }
    }
}

impl Machine {
    fn look(&mut self, world: &World) -> Result<(), Fault> {
        self.engine.check_now();
        self.engine.round(world.later())
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        fs::File::options().write(true).open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_millis(self.now.get() as u64)).unwrap();
    }
    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.home.join(path)).ok()
    }
    fn delete(&self, path: &str) {
        fs::remove_file(self.home.join(path)).unwrap();
    }
    fn clashes(&self) -> Vec<Clash> {
        self.engine.view().clashes
    }
    /// The program ends and starts again.
    fn restart(&mut self, world: &World) {
        self.engine = Engine::open(&self.home.join("nubi"), places(&self.home), world.hub()).unwrap().unwrap();
    }
    /// All copies of overwritten files.
    fn copies(&self) -> Vec<String> {
        fn all(folder: &Path, texts: &mut Vec<String>) {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                if entry.path().is_dir() { all(&entry.path(), texts) } else { texts.push(fs::read_to_string(entry.path()).unwrap()) }
            }
        }
        let mut texts = Vec::new();
        all(&self.home.join("nubi/backup"), &mut texts);
        texts
    }
}

const RULES: &str = ".claude/CLAUDE.md";
const TEXT: &str = "one\ntwo\nthree\nfour\nfive\n";

/// A link to a folder that needs no admin rights.
fn junction(link: &Path, to: &Path) {
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    let [link, to] = [link, to].map(|path| path.to_string_lossy().replace('/', "\\"));
    let done = std::process::Command::new("cmd").args(["/c", "mklink", "/J", &link, &to]).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).unwrap().file_type().is_symlink()
}

// ---- Changes

#[test]
fn files_reach_the_other_pc_after_the_quiet_time() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    a.write(".codex/AGENTS.md", "agents\n");
    a.write(".agents/skills/review/SKILL.md", "review\n");
    a.write(".agents/skills/review/scripts/run.py", "print(1)\n");
    let before = world.hub.commits();
    let now = world.now.get() + 5_000;
    a.engine.round(now).unwrap();
    a.engine.round(now + 20_000).unwrap();
    assert_eq!(world.hub.commits(), before, "nobody waits less than 30 seconds");
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!(b.read(RULES).as_deref(), Some(TEXT));
    assert_eq!(b.read(".codex/AGENTS.md").as_deref(), Some("agents\n"));
    assert_eq!(b.read(".agents/skills/review/scripts/run.py").as_deref(), Some("print(1)\n"));
    // Nothing changed, nothing is written. Also after a restart.
    let commits = world.hub.commits();
    b.restart(&world);
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!(world.hub.commits(), commits);
    // A deleted file is a change too, and the empty skill goes with it.
    fs::remove_dir_all(b.home.join(".agents/skills/review")).unwrap();
    world.settle(&mut [&mut b, &mut a]);
    assert!(!a.home.join(".agents/skills/review").exists() && a.home.join(".agents/skills").exists());
    assert!(a.copies().contains(&"review\n".to_string()));
}

#[test]
fn changes_made_offline_come_together() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    world.settle(&mut [&mut a, &mut b]);
    world.hub.set_offline(true);
    a.write(RULES, &TEXT.replace("one", "ONE"));
    a.write(".agents/skills/a/SKILL.md", "from a\n");
    b.write(RULES, &TEXT.replace("five", "FIVE\nsix"));
    b.write(".agents/skills/b/SKILL.md", "from b\n");
    assert_eq!((a.look(&world), b.look(&world)), (Err(Fault::Offline), Err(Fault::Offline)));
    assert_eq!(a.engine.view().state, "offline");
    world.hub.set_offline(false);
    world.settle(&mut [&mut a, &mut b]);
    for pc in [&a, &b] {
        assert_eq!(pc.read(RULES).as_deref(), Some("ONE\ntwo\nthree\nfour\nFIVE\nsix\n"));
        assert_eq!((pc.read(".agents/skills/a/SKILL.md").is_some(), pc.read(".agents/skills/b/SKILL.md").is_some()), (true, true));
        assert!(pc.clashes().is_empty() && pc.engine.view().state == "ok");
    }
}

#[test]
fn the_same_line_waits_for_the_person() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    world.settle(&mut [&mut a, &mut b]);
    let (mine, yours) = (TEXT.replace("two", "from a"), TEXT.replace("two", "from b"));
    let clash = |a: &mut Machine, b: &mut Machine| {
        a.write(RULES, &mine);
        b.write(RULES, &yours);
        world.settle(&mut [a, b]);
        // Each keeps its own, and both show the same two versions.
        assert_eq!((a.read(RULES), b.read(RULES)), (Some(mine.clone()), Some(yours.clone())));
        let (here, there) = (a.clashes(), b.clashes());
        assert_eq!((&here, here.len(), here[0].name.as_str()), (&there, 1, "CLAUDE.md"));
        assert_eq!(here[0].versions.iter().map(|v| (v.pc.as_str(), v.text.as_str())).collect::<Vec<_>>(), [("a", mine.as_str()), ("b", yours.as_str())]);
        here[0].id.clone()
    };
    // One of them.
    let id = clash(&mut a, &mut b);
    a.engine.choose(&id, Some(1), world.later()).unwrap();
    assert_eq!(a.read(RULES), Some(yours.clone()));
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!((a.read(RULES), b.read(RULES)), (Some(yours.clone()), Some(yours.clone())));
    assert!(a.clashes().is_empty() && b.clashes().is_empty() && a.copies().contains(&mine));
    assert!(b.engine.choose(&id, Some(0), world.later()).is_err(), "settled already");
    // Both.
    a.write(RULES, TEXT);
    world.settle(&mut [&mut a, &mut b]);
    let id = clash(&mut a, &mut b);
    b.engine.choose(&id, None, world.later()).unwrap();
    world.settle(&mut [&mut a, &mut b]);
    let both = TEXT.replace("two", "from a\nfrom b");
    assert_eq!((a.read(RULES), b.read(RULES)), (Some(both.clone()), Some(both)));
}

#[test]
fn a_clash_goes_on_while_people_go_on_writing() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, "x\n");
    world.settle(&mut [&mut a, &mut b]);
    a.write(RULES, "from a\n");
    b.write(RULES, "from b\n");
    world.settle(&mut [&mut a, &mut b]);
    let old = a.clashes()[0].id.clone();
    b.write(RULES, "from b, better\n");
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!(a.clashes()[0].versions.iter().map(|v| v.text.as_str()).collect::<Vec<_>>(), ["from a\n", "from b, better\n"]);
    // The person must not choose a text that is no longer the one on the screen.
    assert!(a.engine.choose(&old, Some(1), world.later()).is_err());
    // Settled by hand: both have the same text now.
    b.write(RULES, "from a\n");
    world.settle(&mut [&mut b, &mut a]);
    assert!(a.clashes().is_empty() && b.clashes().is_empty());
}

#[test]
fn deleted_here_and_changed_there_asks() {
    let world = world();
    let (mut a, mut b) = world.pair();
    let note = ".agents/skills/s/SKILL.md";
    for a_deletes in [true, false] {
        a.write(note, TEXT);
        world.settle(&mut [&mut a, &mut b]);
        let (gone, kept) = if a_deletes { (&mut a, &mut b) } else { (&mut b, &mut a) };
        gone.delete(note);
        kept.write(note, "changed\n");
        world.settle(&mut [&mut a, &mut b]);
        let clash = a.clashes().remove(0);
        assert_eq!(clash.versions.iter().filter(|version| version.deleted).count(), 1);
        assert_eq!(clash, b.clashes().remove(0));
        assert_eq!([a.read(note).is_some(), b.read(note).is_some()], [!a_deletes, a_deletes]);
        // Once the text wins, once the deletion.
        let index = clash.versions.iter().position(|version| version.deleted != a_deletes).unwrap();
        b.engine.choose(&clash.id, Some(index), world.later()).unwrap();
        world.settle(&mut [&mut a, &mut b]);
        let end = a_deletes.then(|| "changed\n".to_string());
        assert_eq!((a.read(note), b.read(note)), (end.clone(), end));
    }
}

#[test]
fn two_pcs_that_write_at_the_same_time_lose_nothing() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    world.settle(&mut [&mut a, &mut b]);
    a.write(RULES, &TEXT.replace("one", "ONE"));
    b.write(RULES, &TEXT.replace("five", "FIVE"));
    let now = world.later();
    b.engine.check_now();
    let (sender, receiver) = std::sync::mpsc::channel();
    // B is about to write; in that moment A is faster.
    world.hub.before_next_commit(move || {
        a.engine.check_now();
        a.engine.round(now).unwrap();
        sender.send(a).unwrap();
    });
    b.engine.round(now).unwrap();
    let mut a = receiver.recv().unwrap();
    world.settle(&mut [&mut a, &mut b]);
    let end = TEXT.replace("one", "ONE").replace("five", "FIVE");
    assert_eq!((a.read(RULES), b.read(RULES)), (Some(end.clone()), Some(end)));
}

#[test]
fn a_file_that_changes_while_nubi_works_is_not_overwritten() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    world.settle(&mut [&mut a, &mut b]);
    a.write(RULES, &TEXT.replace("one", "ONE"));
    a.look(&world).unwrap();
    b.write(RULES, &TEXT.replace("five", "FIVE"));
    let (path, newer) = (b.home.join(RULES), TEXT.replace("five", "FIVE\nsix"));
    let text = newer.clone();
    // Between reading and writing the person saves again.
    world.hub.before_next_commit(move || fs::write(path, text).unwrap());
    b.look(&world).unwrap();
    assert_eq!(b.read(RULES), Some(newer));
    world.settle(&mut [&mut b, &mut a]);
    let end = TEXT.replace("one", "ONE").replace("five", "FIVE\nsix");
    assert_eq!((a.read(RULES), b.read(RULES)), (Some(end.clone()), Some(end)));
}

/// Ends the program at every place where it writes or sends, and starts it again. Each place has a world of its own.
#[test]
fn a_cut_at_any_point_leaves_the_old_file_or_the_new_one() {
    let finished: Vec<bool> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..16).map(|cut| scope.spawn(move || cut_at(cut))).collect();
        all.into_iter().map(|one| one.join().unwrap()).collect()
    });
    let cuts = finished.iter().filter(|finished| !**finished).count();
    assert!(cuts > 10 && cuts < finished.len() && finished[cuts..].iter().all(|finished| *finished), "{finished:?}");
}

/// True: the round was over before it came to this place.
fn cut_at(cut: u32) -> bool {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    a.write(".agents/skills/old/SKILL.md", "old\n");
    world.settle(&mut [&mut a, &mut b]);
    a.write(RULES, &TEXT.replace("one", "ONE"));
    a.write(".agents/skills/new/SKILL.md", "new\n");
    a.delete(".agents/skills/old/SKILL.md");
    // The second look finds the deleted file still gone.
    a.look(&world).unwrap();
    a.look(&world).unwrap();
    let (mine, end) = (TEXT.replace("two", "TWO"), TEXT.replace("one", "ONE").replace("two", "TWO"));
    b.write(RULES, &mine);
    b.write(".agents/skills/b/SKILL.md", "from b\n");
    CUT.set(Some(cut));
    let finished = b.look(&world).is_ok();
    let left = CUT.replace(None);
    assert!(finished || left == Some(0), "cut {cut}: another fault");
    assert!([Some(&mine), Some(&end)].contains(&b.read(RULES).as_ref()), "cut {cut}");
    assert!([None, Some("new\n")].contains(&b.read(".agents/skills/new/SKILL.md").as_deref()), "cut {cut}");
    assert!([None, Some("old\n")].contains(&b.read(".agents/skills/old/SKILL.md").as_deref()), "cut {cut}");
    b.restart(&world);
    world.settle(&mut [&mut b, &mut a]);
    for pc in [&a, &b] {
        assert!(pc.clashes().is_empty(), "cut {cut}");
        assert_eq!(pc.read(RULES).as_ref(), Some(&end), "cut {cut}");
        assert_eq!(pc.read(".agents/skills/new/SKILL.md").as_deref(), Some("new\n"), "cut {cut}");
        assert_eq!(pc.read(".agents/skills/b/SKILL.md").as_deref(), Some("from b\n"), "cut {cut}");
        assert_eq!(pc.read(".agents/skills/old/SKILL.md"), None, "cut {cut}");
    }
    let half = fs::read_dir(b.home.join(".claude")).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(".nubi")).count();
    assert_eq!(half, 0, "cut {cut}: half a file is left");
    finished
}

#[test]
fn a_lost_answer_does_no_harm() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    world.settle(&mut [&mut a, &mut b]);
    // Neighbouring lines: without the note about what was sent this would look like a clash afterwards.
    a.write(RULES, &TEXT.replace("one", "ONE"));
    a.look(&world).unwrap();
    b.write(RULES, &TEXT.replace("two", "TWO"));
    world.hub.lose_next_reply();
    assert_eq!(b.look(&world), Err(Fault::Offline));
    b.restart(&world);
    world.settle(&mut [&mut b, &mut a]);
    let end = TEXT.replace("one", "ONE").replace("two", "TWO");
    assert_eq!((a.read(RULES), b.read(RULES), b.clashes().len()), (Some(end.clone()), Some(end), 0));
}

#[test]
fn many_deleted_files_ask_first() {
    let world = world();
    let (mut a, mut b) = world.pair();
    let name = |n: usize| format!(".agents/skills/s{n}/SKILL.md");
    for n in 0..=MAX_DELETES {
        a.write(&name(n), &format!("skill {n}\n"));
    }
    world.settle(&mut [&mut a, &mut b]);
    let empty = |pc: &Machine| (0..=MAX_DELETES).filter(|n| pc.read(&name(*n)).is_some()).count();
    for yes in [false, true] {
        fs::remove_dir_all(a.home.join(".agents/skills")).unwrap();
        world.settle(&mut [&mut a, &mut b]);
        assert!(matches!(&a.engine.asks()[0], Ask::Deletes { names } if names.len() == MAX_DELETES + 1));
        assert_eq!((empty(&a), empty(&b)), (0, MAX_DELETES + 1));
        a.engine.delete(yes).unwrap();
        world.settle(&mut [&mut a, &mut b]);
        let left = if yes { 0 } else { MAX_DELETES + 1 };
        assert_eq!((empty(&a), empty(&b), a.engine.asks().len()), (left, left, 0));
    }
}

#[test]
fn copies_are_kept_for_thirty_days() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, "old\n");
    world.settle(&mut [&mut a, &mut b]);
    a.write(RULES, "new\n");
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!((b.read(RULES).as_deref(), b.copies()), (Some("new\n"), vec!["old\n".to_string()]));
    world.now.set(world.now.get() + KEEP_MS - 3_600_000);
    b.look(&world).unwrap();
    assert_eq!(b.copies().len(), 1);
    world.now.set(world.now.get() + 3_600_000);
    b.look(&world).unwrap();
    assert!(b.copies().is_empty());
}

// ---- Somebody else writes into the repository

#[test]
fn a_wrong_signature_is_refused_and_no_file_changes() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    a.write(".codex/AGENTS.md", "agents\n");
    world.settle(&mut [&mut a, &mut b]);
    a.write(RULES, "new\n");
    a.write(".codex/AGENTS.md", "new agents\n");
    a.look(&world).unwrap();
    let good = world.hub.commits();
    let state = world.hub.read(STATE).unwrap();
    let family = a.engine.local.family.clone();
    let blobs: Vec<String> = world.hub.paths().into_iter().filter(|path| path.starts_with("files/")).collect();
    let mut damaged = state.clone();
    *damaged.last_mut().unwrap() ^= 1;
    let stranger = Keys::random().unwrap().sign("state", &family, seal::unchecked(&state).unwrap());
    // Signed by a PC of the person, but as something else.
    let other_use = a.engine.local.keys.sign("pcs", &family, seal::unchecked(&state).unwrap());
    let swapped = vec![(blobs[0].clone(), world.hub.read(&blobs[1])), (blobs[1].clone(), world.hub.read(&blobs[0]))];
    let evil = Keys::random().unwrap();
    let repo = a.engine.repo.clone().unwrap();
    let trust = a.engine.local.trust.clone().unwrap();
    let with_evil = repo.roster.with(&trust, evil.public(), "evil", &Secret::random().unwrap()).unwrap();
    for change in [
        vec![(STATE.to_string(), Some(damaged))],
        vec![(STATE.to_string(), Some(stranger))],
        vec![(STATE.to_string(), Some(other_use))],
        vec![(STATE.to_string(), Some(Vec::new()))],
        swapped,
        vec![(blobs[0].clone(), None)],
        vec![with_evil.signed(&evil)],
    ] {
        world.hub.force(&change);
        assert!(matches!(b.look(&world), Err(Fault::Refused(_))), "{:?}", change[0].0);
        assert_eq!((b.read(RULES).as_deref(), b.read(".codex/AGENTS.md").as_deref()), (Some(TEXT), Some("agents\n")));
        assert!(b.engine.trouble().is_some());
        world.hub.go_back_to(good);
    }
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!((b.read(RULES).as_deref(), b.read(".codex/AGENTS.md").as_deref()), (Some("new\n"), Some("new agents\n")));
}

#[test]
fn an_older_state_is_refused() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, "old\n");
    world.settle(&mut [&mut a, &mut b]);
    let old = world.hub.commits();
    a.write(RULES, "new\n");
    world.settle(&mut [&mut a, &mut b]);
    let new = world.hub.commits();
    world.hub.go_back_to(old);
    // Also after a restart: what was seen is remembered on the disk.
    b.restart(&world);
    for pc in [&mut a, &mut b] {
        assert!(matches!(pc.look(&world), Err(Fault::Refused(_))));
        assert_eq!(pc.read(RULES).as_deref(), Some("new\n"));
    }
    world.hub.go_back_to(new);
    world.hub.force(&[(STATE.into(), None)]);
    assert!(matches!(b.look(&world), Err(Fault::Refused(_))));
    world.hub.go_back_to(new);
    world.hub.force(&[(pcs::path(2), None)]);
    assert!(matches!(b.look(&world), Err(Fault::Refused(_))), "a shorter list of PCs");
    world.hub.go_back_to(new);
    b.look(&world).unwrap();
}

#[test]
fn two_histories_are_noticed() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, TEXT);
    world.settle(&mut [&mut a, &mut b]);
    let fork = world.hub.commits();
    a.write(RULES, "from a\n");
    a.look(&world).unwrap();
    // B is shown a repository without the change of A, and writes on top of that.
    world.hub.go_back_to(fork);
    b.write(".codex/AGENTS.md", "from b\n");
    b.look(&world).unwrap();
    assert!(matches!(a.look(&world), Err(Fault::Refused(_))), "the own change is missing");
}

#[test]
fn a_removed_pc_is_out() {
    let world = world();
    let (mut a, mut b) = world.pair();
    let mut c = world.join(&mut a, "c");
    a.write(RULES, "before\n");
    world.settle(&mut [&mut a, &mut b, &mut c]);
    let (old_key, old_trust) = (b.engine.local.key.clone().unwrap(), b.engine.local.trust.clone().unwrap());
    let (b_keys, old_repo) = (b.engine.local.keys.clone(), b.engine.repo.clone().unwrap());
    let b_id = b_keys.public().id();
    assert!(a.engine.remove(&a.engine.local.id(), world.later()).is_err());
    a.engine.remove(&b_id, world.later()).unwrap();
    a.write(RULES, "after\n");
    a.look(&world).unwrap();
    // B keeps its files and gets nothing new.
    b.write(".codex/AGENTS.md", "from b\n");
    assert_eq!(b.look(&world), Err(Fault::Removed));
    assert_eq!((b.read(RULES).as_deref(), b.engine.local.key.is_none()), (Some("before\n"), true));
    // The rest goes on, C with the new key.
    world.settle(&mut [&mut c, &mut a]);
    assert_eq!((c.read(RULES).as_deref(), c.read(".codex/AGENTS.md")), (Some("after\n"), None));
    assert_eq!(c.engine.view().pcs.iter().map(|pc| (pc.name.as_str(), pc.this)).collect::<Vec<_>>(), [("a", false), ("c", true)]);
    // With everything B had: nothing in the repository opens, and nothing it writes counts.
    let family = old_repo.roster.family.clone();
    for path in world.hub.paths().iter().filter(|path| path.starts_with("files/")) {
        let id = path.strip_prefix("files/").unwrap();
        assert!(seal::open(&old_key.derive("file", &[]), &about_file(&family, id), &world.hub.read(path).unwrap()).is_err());
    }
    assert!(a.engine.repo.as_ref().unwrap().roster.key(&b_keys).is_err());
    let good = world.hub.commits();
    let state = b_keys.sign("state", &family, seal::unchecked(&world.hub.read(STATE).unwrap()).unwrap());
    let newest = a.engine.repo.clone().unwrap();
    let back = newest.roster.with(a.engine.local.trust.as_ref().unwrap(), Keys::random().unwrap().public(), "b again", &old_key).unwrap();
    let other_past = old_repo.roster.with(&old_trust, Keys::random().unwrap().public(), "b again", &old_key).unwrap();
    for change in [vec![(STATE.to_string(), Some(state))], vec![back.signed(&b_keys)], vec![other_past.signed(&b_keys)]] {
        world.hub.force(&change);
        for pc in [&mut a, &mut c] {
            assert!(matches!(pc.look(&world), Err(Fault::Refused(_))), "{}", change[0].0);
        }
        world.hub.go_back_to(good);
    }
}

// ---- Links, accounts, secrets, projects

#[test]
fn links_stay_links_and_lead_nowhere_else() {
    let world = world();
    let (mut a, mut b) = world.pair();
    // The usual case: the skill lies in one place, and Claude has a link to it.
    a.write(".agents/skills/review/SKILL.md", "review\n");
    let link = a.home.join(".claude/skills/review");
    junction(&link, &a.home.join(".agents/skills/review"));
    // A link that leads out of the allowed places.
    a.write("private/diary/SKILL.md", "my diary\n");
    junction(&a.home.join(".claude/skills/diary"), &a.home.join("private/diary"));
    // On B a link stands where a file of A would go.
    a.write(".claude/skills/tool/SKILL.md", "from a\n");
    b.write("elsewhere/SKILL.md", "not yours\n");
    junction(&b.home.join(".claude/skills/tool"), &b.home.join("elsewhere"));
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!(a.engine.repo.as_ref().unwrap().state.files.keys().collect::<Vec<_>>(), ["skills/agents/review/skill.md", "skills/claude/tool/skill.md"]);
    assert_eq!(b.read(".agents/skills/review/SKILL.md").as_deref(), Some("review\n"));
    assert!(!b.home.join(".claude/skills/review").exists() && !b.home.join(".claude/skills/diary").exists());
    assert_eq!(b.read("elsewhere/SKILL.md").as_deref(), Some("not yours\n"));
    assert!(a.engine.asks().iter().any(|ask| matches!(ask, Ask::Left { name, .. } if name.ends_with("diary"))));
    assert!(!a.engine.asks().iter().any(|ask| matches!(ask, Ask::Left { name, .. } if name.ends_with("review"))));
    // A change from B arrives in the real file; the link is still a link.
    b.write(".agents/skills/review/SKILL.md", "better\n");
    world.settle(&mut [&mut b, &mut a]);
    assert!(is_link(&link));
    assert_eq!(a.read(".claude/skills/review/SKILL.md").as_deref(), Some("better\n"));
    // A moves a skill and leaves a link there. That is no deletion.
    b.write(".claude/skills/tidy/SKILL.md", "tidy\n");
    world.settle(&mut [&mut b, &mut a]);
    fs::create_dir_all(a.home.join(".agents/skills")).unwrap();
    fs::rename(a.home.join(".claude/skills/tidy"), a.home.join(".agents/skills/tidy")).unwrap();
    junction(&a.home.join(".claude/skills/tidy"), &a.home.join(".agents/skills/tidy"));
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!((b.read(".claude/skills/tidy/SKILL.md").as_deref(), b.read(".agents/skills/tidy/SKILL.md").as_deref()), (Some("tidy\n"), Some("tidy\n")));
}

#[test]
fn a_file_with_two_names_is_read_once_and_not_torn_apart() {
    let world = world();
    let (mut a, mut b) = world.pair();
    b.write(RULES, "same\n");
    fs::create_dir_all(b.home.join(".claude-work")).unwrap();
    fs::hard_link(b.home.join(RULES), b.home.join(".claude-work/CLAUDE.md")).unwrap();
    b.restart(&world);
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!((a.read(RULES).as_deref(), a.engine.view().rules), (Some("same\n"), 1));
    a.write(RULES, "new\n");
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!((b.read(RULES).as_deref(), b.read(".claude-work/CLAUDE.md").as_deref()), (Some("same\n"), Some("same\n")));
    assert!(b.engine.asks().iter().any(|ask| matches!(ask, Ask::Left { why, .. } if why.contains("hard link"))));
}

#[test]
fn a_second_claude_account_keeps_its_own_files() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, "private\n");
    a.write(".claude-work/CLAUDE.md", "work\n");
    a.write(".claude/skills/s/SKILL.md", "once\n");
    // Its skills are a link to those of the first account.
    junction(&a.home.join(".claude-work/skills"), &a.home.join(".claude/skills"));
    a.restart(&world);
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!((a.engine.view().rules, a.engine.view().skills), (2, 1));
    // B has no such account: nothing is written, and nothing counts as deleted.
    assert_eq!((b.read(RULES).as_deref(), b.home.join(".claude-work").exists()), (Some("private\n"), false));
    b.write(RULES, "private, better\n");
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!((a.read(".claude-work/CLAUDE.md").as_deref(), a.read(RULES).as_deref()), (Some("work\n"), Some("private, better\n")));
    // The whole folder of the account is away for a while: nothing in it counts as deleted, and it is not made new.
    fs::rename(a.home.join(".claude-work"), a.home.join("away")).unwrap();
    world.settle(&mut [&mut a, &mut b]);
    assert!(!a.home.join(".claude-work").exists() && a.engine.view().rules == 2);
    fs::rename(a.home.join("away"), a.home.join(".claude-work")).unwrap();
    // As soon as B has one, its file comes.
    fs::create_dir_all(b.home.join(".claude-work")).unwrap();
    b.restart(&world);
    world.settle(&mut [&mut b]);
    assert_eq!(b.read(".claude-work/CLAUDE.md").as_deref(), Some("work\n"));
    let rows = b.engine.files(Kind::Rules).unwrap();
    assert_eq!(rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(), ["CLAUDE.md (claude-work)", "CLAUDE.md"]);
}

#[test]
fn secrets_stay_out() {
    let world = world();
    let (mut a, mut b) = world.pair();
    let never = [
        ".claude/.credentials.json", ".claude/settings.json", ".claude/history.jsonl", ".claude/TODO.md", ".claude/projects/C--x/chat.jsonl", ".codex/auth.json", ".codex/config.toml",
        ".codex/sessions/1.jsonl", ".agents/skills/s/.env", ".agents/skills/s/auth.json", ".agents/skills/s/cache.db", ".agents/skills/s/node_modules/x/index.js",
    ];
    for path in never {
        a.write(path, "never-to-be-seen");
    }
    a.write(".agents/skills/s/SKILL.md", "readable-words\n");
    let token = "ghp_abcdefghijklmnop1234567890";
    a.write(RULES, &format!("hello\nuse {token}\n"));
    world.settle(&mut [&mut a, &mut b]);
    let Some(Ask::Secret { id, name, line: 2, .. }) = a.engine.asks().first().cloned() else { panic!("{:?}", a.engine.asks()) };
    assert_eq!((name.as_str(), b.read(RULES)), ("CLAUDE.md", None));
    assert_eq!(b.read(".agents/skills/s/SKILL.md").as_deref(), Some("readable-words\n"));
    assert!(never.iter().all(|path| b.read(path).is_none()));
    let ask = serde_json::to_string(a.engine.asks()).unwrap();
    assert!(!ask.contains(token), "the question does not repeat the key");
    a.engine.allow(&id).unwrap();
    world.settle(&mut [&mut a, &mut b]);
    assert!(b.read(RULES).unwrap().contains(token));
    // The yes was for this key only.
    a.write(RULES, &format!("hello\nuse {token}\npassword: abcdefgh1\n"));
    world.settle(&mut [&mut a, &mut b]);
    assert!(matches!(a.engine.asks(), [Ask::Secret { line: 3, .. }]));
    assert!(!b.read(RULES).unwrap().contains("abcdefgh1"));
    // B is not asked about what is in the repository already.
    b.write(RULES, &format!("hello from b\nuse {token}\n"));
    world.settle(&mut [&mut b]);
    assert!(b.engine.asks().is_empty());
    // Two things in one file are two questions; the file goes after both.
    let two = ".agents/skills/two/SKILL.md";
    a.write(RULES, "hello\n");
    a.write(two, "password: abcdefgh2\ntoken: abcdefgh3\n");
    world.settle(&mut [&mut a, &mut b]);
    for left in [2, 1] {
        let ids: Vec<String> = a.engine.asks().iter().filter_map(|ask| if let Ask::Secret { id, .. } = ask { Some(id.clone()) } else { None }).collect();
        assert_eq!((ids.len(), b.read(two)), (left, None));
        a.engine.allow(&ids[0]).unwrap();
        world.settle(&mut [&mut a, &mut b]);
    }
    assert!(b.read(two).is_some());
    // GitHub sees none of it: no text, no name of a file, a folder or a PC.
    let words: [&[u8]; 6] = [b"never-to-be-seen", b"readable-words", token.as_bytes(), b"SKILL", b"CLAUDE", b"skills/"];
    for file in world.hub.everything() {
        assert!(words.iter().all(|word| !file.windows(word.len()).any(|part| part == *word)));
    }
    assert!(world.hub.paths().iter().all(|path| path == STATE || path.starts_with("pcs/") || path.starts_with("files/")));
}

#[test]
fn a_project_is_found_by_its_git_address_or_picked() {
    let world = world();
    let (mut a, mut b) = world.pair();
    let project = |pc: &Machine, name: &str, address: Option<&str>| {
        let folder = pc.home.join("work").join(name);
        fs::create_dir_all(&folder).unwrap();
        if let Some(address) = address {
            pc.write(&format!("work/{name}/.git/config"), &format!("[remote \"origin\"]\n\turl = {address}\n"));
        }
        let claude = places::claude_folder(&folder);
        (folder, format!(".claude/projects/{claude}/memory/notes.md"))
    };
    let (_, shop_a) = project(&a, "shop", Some("https://github.com/me/shop.git"));
    let (_, plan_a) = project(&a, "plan", None);
    let (_, shop_b) = project(&b, "my-shop", Some("git@github.com:Me/Shop.git"));
    let (plan_folder, plan_b) = project(&b, "holiday", None);
    a.write(&shop_a, "shop\n");
    a.write(&plan_a, "plan\n");
    b.write(&plan_b, "beach\n");
    a.restart(&world);
    b.restart(&world);
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!((b.read(&shop_b).as_deref(), b.read(&plan_b).as_deref()), (Some("shop\n"), Some("beach\n")));
    let [Ask::Project { id, name }] = b.engine.asks() else { panic!("{:?}", b.engine.asks()) };
    assert_eq!(name, "plan");
    let id = id.clone();
    b.engine.pick(&id, Some(&plan_folder)).unwrap();
    world.settle(&mut [&mut b, &mut a]);
    // Both had notes with this name: the person chooses.
    let clash = b.clashes().remove(0);
    b.engine.choose(&clash.id, None, world.later()).unwrap();
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!((a.read(&plan_a), b.read(&plan_b)), (Some("plan\nbeach\n".into()), Some("plan\nbeach\n".into())));
    assert_eq!((b.engine.asks().len(), b.engine.view().projects, b.engine.view().notes), (0, 2, 2));
    // Left out: the files stay on both sides, and nothing goes back and forth.
    b.engine.pick(&id, None).unwrap();
    a.write(&plan_a, "new\n");
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!((a.read(&plan_a).as_deref(), b.read(&plan_b).as_deref()), (Some("new\n"), Some("plan\nbeach\n")));
    // The project moves on B: its notes come to the new place, and are not deleted on A.
    fs::remove_dir_all(b.home.join("work/my-shop")).unwrap();
    let (_, shop_moved) = project(&b, "shop-2", Some("https://github.com/me/shop"));
    b.restart(&world);
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!((a.read(&shop_a).as_deref(), b.read(&shop_moved).as_deref()), (Some("shop\n"), Some("shop\n")));
}

// ---- Joining and recovery

#[test]
fn nobody_gets_in_without_a_yes_on_both_sides() {
    let world = world();
    let (mut a, _) = world.first("a");
    a.write(RULES, "mine\n");
    a.look(&world).unwrap();
    let mut b = world.asking("b");
    b.write(".codex/AGENTS.md", "of b\n");
    for _ in 0..2 {
        a.look(&world).unwrap();
        b.look(&world).unwrap();
    }
    let join = a.engine.view().joins.remove(0);
    assert!(join.code.len() == 14 && join.code.split(' ').all(|part| part.len() == 4), "{}", join.code);
    assert_eq!((b.engine.view().state, b.read(RULES)), ("working", None));
    // Yes on the old PC alone: the new one takes nothing yet.
    a.engine.answer(&join.id, true, world.later()).unwrap();
    world.settle(&mut [&mut a, &mut b]);
    assert_eq!((b.read(RULES), a.read(".codex/AGENTS.md")), (None, None));
    b.restart(&world);
    b.engine.answer(&join.id, true, world.later()).unwrap();
    world.settle(&mut [&mut b, &mut a]);
    assert_eq!((b.read(RULES).as_deref(), a.read(".codex/AGENTS.md").as_deref()), (Some("mine\n"), Some("of b\n")));
    assert!(!world.hub.paths().iter().any(|path| path.starts_with("join/")));
    // No on the old PC: the new one hears it and is not set up.
    let mut c = world.asking("c");
    a.look(&world).unwrap();
    c.look(&world).unwrap();
    a.look(&world).unwrap();
    a.engine.answer(&a.engine.view().joins[0].id.clone(), false, world.later()).unwrap();
    assert!(c.look(&world).is_err());
    assert!(Engine::open(&c.home.join("nubi"), places(&c.home), world.hub()).unwrap().is_none());
    // Nobody answers for an hour.
    let mut d = world.asking("d");
    a.look(&world).unwrap();
    world.now.set(world.now.get() + 3_700_000);
    assert!(d.look(&world).is_err());
    a.look(&world).unwrap();
    a.look(&world).unwrap();
    assert!(!world.hub.paths().iter().any(|path| path.starts_with("join/")) && a.engine.view().joins.is_empty());
}

/// Somebody who can write to the repository stands between the two PCs and shows each of them his own keys.
#[test]
fn an_attacker_in_the_middle_gets_another_code() {
    let world = world();
    let (mut a, _) = world.first("a");
    a.write(RULES, "mine\n");
    a.look(&world).unwrap();
    let mut b = world.asking("b");
    let b_id = b.engine.local.id();
    let ask = world.hub.read(&Step::Ask.path(&b_id)).unwrap();
    // To A he is the new PC.
    let evil = Keys::random().unwrap();
    let evil_id = evil.public().id();
    let mut evil_join = Joining::new(&evil, "b", world.now.get()).unwrap();
    world.hub.force(&[(Step::Ask.path(&b_id), None), (Step::Ask.path(&evil_id), Some(evil_join.ask.clone()))]);
    a.look(&world).unwrap();
    assert!(evil_join.take(&world.hub.read(&Step::Offer.path(&evil_id)).unwrap()));
    // To B he is the old PC, with a list of PCs of his own making.
    let list = Roster::first(&evil, "a", &Secret::random().unwrap(), &seal::Recovery::random().unwrap()).unwrap();
    let (_, record) = list.signed(&evil);
    let trust = Trust { n: 7, hash: hash_of(record.as_ref().unwrap()) };
    let offer = pcs::offer(&ask, &evil, &list, &trust, &BTreeMap::new(), world.now.get()).unwrap();
    world.hub.force(&[(Step::Ask.path(&b_id), Some(ask.clone())), (Step::Offer.path(&b_id), Some(offer)), (pcs::path(7), record)]);
    b.look(&world).unwrap();
    assert!(world.hub.read(&Step::Reveal.path(&b_id)).is_some());
    let first = world.hub.read(&pcs::path(1)).unwrap();
    world.hub.force(&[(Step::Reveal.path(&evil_id), Some(evil_join.reveal(&first, "b").unwrap()))]);
    a.look(&world).unwrap();
    let (on_a, on_b) = (a.engine.view().joins, b.engine.view().joins);
    assert_eq!((on_a.len(), on_a[0].name.as_str(), on_b.len()), (1, "b", 1));
    assert_ne!(on_a[0].code, on_b[0].code, "the person sees that something is wrong");
    // B took one offer. A second one is not looked at, however good its code would be.
    let second = pcs::offer(&ask, &evil, &list, &trust, &BTreeMap::new(), world.now.get()).unwrap();
    assert!(world.hub.read(&Step::Offer.path(&b_id)).is_none(), "A threw the forged offer away");
    world.hub.force(&[(Step::Ask.path(&b_id), Some(ask)), (Step::Offer.path(&b_id), Some(second))]);
    b.restart(&world);
    b.look(&world).unwrap();
    assert_eq!(b.engine.view().joins, on_b);
    // The person says no on both.
    a.engine.answer(&evil_id, false, world.later()).unwrap();
    b.engine.answer(&b_id, false, world.later()).unwrap();
    assert_eq!((a.engine.view().pcs.len(), b.read(RULES)), (1, None));
}

#[test]
fn a_join_that_was_tampered_with_is_not_shown() {
    let world = world();
    let (mut a, _) = world.first("a");
    let evil = Keys::random().unwrap();
    let id = evil.public().id();
    let mut join = Joining::new(&evil, "guest", world.now.get()).unwrap();
    world.hub.force(&[(Step::Ask.path(&id), Some(join.ask.clone()))]);
    a.look(&world).unwrap();
    join.take(&world.hub.read(&Step::Offer.path(&id)).unwrap());
    let record = world.hub.read(&pcs::path(1)).unwrap();
    let good = join.reveal(&record, "guest").unwrap();
    // Another number or another name than promised. This is what trying out codes at home would need.
    let mut other: serde_json::Value = serde_json::from_slice(&good).unwrap();
    other["nonce"] = hex::text(&[7; 32]).into();
    for reveal in [serde_json::to_vec(&other).unwrap(), join.reveal(&record, "Nubi").unwrap(), b"{}".to_vec()] {
        world.hub.force(&[(Step::Reveal.path(&id), Some(reveal))]);
        a.look(&world).unwrap();
        assert!(a.engine.view().joins.is_empty());
    }
    world.hub.force(&[(Step::Reveal.path(&id), Some(good))]);
    a.look(&world).unwrap();
    let shown = a.engine.view().joins.remove(0);
    // Another promise after the offer: A does not go on with it, and gives a new number for the new one.
    let old = world.hub.read(&Step::Offer.path(&id));
    let again = Joining::new(&evil, "guest", world.now.get()).unwrap();
    world.hub.force(&[(Step::Ask.path(&id), Some(again.ask.clone()))]);
    assert!(a.engine.answer(&shown.id, true, world.later()).is_err(), "not the code the person saw");
    a.look(&world).unwrap();
    a.look(&world).unwrap();
    assert_ne!(world.hub.read(&Step::Offer.path(&id)), old);
    assert_eq!((a.engine.view().joins.len(), a.engine.view().pcs.len()), (0, 1));
    // An offer that no PC of the person signed.
    let roster = &a.engine.repo.as_ref().unwrap().roster;
    let forged = pcs::offer(&again.ask, &evil, roster, a.engine.local.trust.as_ref().unwrap(), &BTreeMap::new(), world.now.get()).unwrap();
    assert!(pcs::offered(&again.ask, &forged, roster).is_none());
}

#[test]
fn the_recovery_code_opens_the_own_repository_only() {
    let world = world();
    let (mut a, code) = world.first("a");
    a.write(RULES, "mine\n");
    world.settle(&mut [&mut a]);
    // Also after the person's key was changed.
    let b = world.join(&mut a, "b");
    a.engine.remove(&b.engine.local.id(), world.later()).unwrap();
    let recover = |hub: &Pretend, name: &str, code: &str| {
        let home = world.home(name);
        Engine::recover(&home.join("nubi"), name, places(&home), Box::new(hub.clone()), code).map(|engine| Machine { home, engine, now: world.now.clone() })
    };
    let mut c = recover(&world.hub, "c", &code.to_lowercase().replace(' ', "-")).unwrap_or_else(|fault| panic!("{fault}"));
    c.look(&world).unwrap();
    assert_eq!(c.read(RULES).as_deref(), Some("mine\n"));
    c.write(RULES, "mine, better\n");
    world.settle(&mut [&mut c, &mut a]);
    assert_eq!((a.read(RULES).as_deref(), a.engine.view().pcs.len()), (Some("mine, better\n"), 2));
    // A typing mistake, another code, and another repository.
    let mut wrong: Vec<char> = code.chars().collect();
    wrong[0] = if wrong[0] == 'A' { 'B' } else { 'A' };
    let wrong: String = wrong.into_iter().collect();
    for code in [wrong.as_str(), "hello", &seal::Recovery::random().unwrap().text()] {
        assert!(matches!(recover(&world.hub, "d", code), Err(Fault::Other(_))));
    }
    let other = Pretend::default();
    let home = world.home("thief");
    Engine::create(&home.join("nubi"), "thief", places(&home), Box::new(other.clone()), world.now.get()).unwrap();
    // The imitation even carries the true proof; it is for another first record.
    other.force(&[(pcs::SPARE.into(), world.hub.read(pcs::SPARE))]);
    assert!(recover(&other, "e", &code).is_err());
    assert!(Engine::create(&home.join("nubi2"), "x", places(&home), world.hub(), world.now.get()).is_err(), "in use already");
}

// ---- What the phone gets

#[test]
fn the_phone_gets_the_agreed_shape() {
    let world = world();
    let (mut a, mut b) = world.pair();
    a.write(RULES, "x\n");
    a.write(".agents/skills/s/SKILL.md", "s\n");
    world.settle(&mut [&mut a, &mut b]);
    let row = a.engine.files(Kind::Rules).unwrap().remove(0);
    assert_eq!(serde_json::to_value(&row).unwrap(), serde_json::json!({ "id": row.id, "name": "CLAUDE.md", "changed_ms": row.changed_ms }));
    let (text, version) = a.engine.file(&row.id).unwrap();
    a.engine.save_file(&row.id, "from the phone\n", &version, world.later()).unwrap();
    assert!(a.engine.save_file(&row.id, "too late\n", &version, world.later()).is_err());
    assert_eq!((text.as_str(), a.read(RULES).as_deref(), a.copies()), ("x\n", Some("from the phone\n"), vec!["x\n".to_string()]));
    b.write(RULES, "at the pc\n");
    world.settle(&mut [&mut a, &mut b]);
    let view = serde_json::to_value(a.engine.view()).unwrap();
    let (pcs, clash) = (&view["pcs"], &view["clashes"][0]);
    assert_eq!(view, serde_json::json!({
        "state": "ok", "changed_ms": view["changed_ms"].as_i64().unwrap(), "rules": 1, "notes": 0, "projects": 0, "skills": 1, "joins": [],
        "pcs": [
            { "id": pcs[0]["id"], "name": "a", "state": "ok", "seen_ms": pcs[0]["seen_ms"].as_i64().unwrap(), "this": true },
            { "id": pcs[1]["id"], "name": "b", "state": "ok", "seen_ms": pcs[1]["seen_ms"].as_i64().unwrap(), "this": false },
        ],
        "clashes": [{ "id": clash["id"].as_str().unwrap(), "name": "CLAUDE.md", "versions": [
            { "pc": "a", "changed_ms": clash["versions"][0]["changed_ms"].as_i64().unwrap(), "text": "from the phone\n", "deleted": false },
            { "pc": "b", "changed_ms": clash["versions"][1]["changed_ms"].as_i64().unwrap(), "text": "at the pc\n", "deleted": false },
        ] }],
    }));
}

#[test]
fn nothing_of_the_keys_is_readable_on_the_disk() {
    let world = world();
    let (a, code) = world.first("a");
    let file = fs::read(a.home.join("nubi/sync.bin")).unwrap();
    let key = hex::text(a.engine.local.key.as_ref().unwrap().bytes());
    for word in [key.as_bytes(), b"family", code.as_bytes()] {
        assert!(!file.windows(word.len()).any(|part| part == word));
    }
}

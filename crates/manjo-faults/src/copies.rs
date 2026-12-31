//! Interrupts backups, restores, and imports (RFC-0008 §2, §4, §7): what is not complete
//! must never pass for complete, and another attempt must succeed. An import has to go on
//! where it was.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use manjo_engine::{Code, Database, Depth, Error, FileInfo, Manifest, Options, Parameters, Value};
use manjo_graph::layout::Key;
use manjo_graph::store::{Read as _, Store as _};
use manjo_store_redb::Redb;

use crate::Dice;
use crate::full::fill_up;
use crate::kill::{copy_folder, patiently};
use crate::lazyfs::Disk;

const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {"Service": {"properties": {
      "name": {"kind": "string", "unique": true},
      "size": {"kind": "int", "index": true}}},
    "Mark": {}},
  "relationshipTypes": {
    "CALLS": {"endpoints": [{"from": "Service", "to": "Service"}],
      "properties": {"note": {"kind": "string"}}}}}"#;
const NODES: usize = 3000;
/// Edges for each node.
const EDGES: usize = 4;
/// Objects in one commit. The engine allows 10,000.
const BATCH: usize = 1000;

/// A stored key and its value.
type Entry = (Vec<u8>, Vec<u8>);

/// What is interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// Making a backup, while another thread writes.
    Backup,
    /// Restoring one.
    Restore,
    /// Importing an export.
    Import,
}

impl FromStr for What {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        match name {
            "backup" => Ok(Self::Backup),
            "restore" => Ok(Self::Restore),
            "import" => Ok(Self::Import),
            _ => Err(format!("`{name}` is not backup, restore, or import")),
        }
    }
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Backup => "backup",
            Self::Restore => "restore",
            Self::Import => "import",
        })
    }
}

/// A run of interruptions.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The `crash` program, which is run again as each child.
    pub program: PathBuf,
    /// What to interrupt.
    pub what: What,
    /// How often.
    pub kills: u32,
    /// How many children at once.
    pub jobs: u32,
    /// Decides roughly when each kill comes.
    pub seed: u64,
    /// The LazyFS program, to cut the power of the disk with the copy instead.
    pub lazyfs: Option<PathBuf>,
    /// An empty folder, or none.
    pub folder: PathBuf,
}

/// How far the attempts had come, and how often.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report(pub BTreeMap<&'static str, u32>);

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (how_far, times) in &self.0 {
            write!(f, "\n{times:7}  {how_far}")?;
        }
        Ok(())
    }
}

/// Nothing of the copy was there yet.
pub const NOTHING: &str = "nothing";
/// It was not complete.
pub const PART: &str = "a part";
/// An import had made some commits, and another one went on from there.
pub const CONTINUED: &str = "a part with data, which another attempt went on with";
/// It was complete, and nobody had said so.
pub const UNSAID: &str = "complete, and not yet reported";
/// It was complete.
pub const DONE: &str = "complete, and reported";

fn text(error: impl fmt::Display) -> String {
    error.to_string()
}

fn make(folder: &Path) -> Result<Database, String> {
    let db = Database::open(folder).map_err(text)?;
    db.push(SCHEMA, false).map_err(text)?;
    let mut nodes = Vec::new();
    for start in (0..NODES).step_by(BATCH) {
        let made = db.write_tx(|tx| {
            let mut made = Vec::new();
            for n in start..start + BATCH {
                let name = Value::String(format!("service {n}"));
                let size = Value::Int((n % 100) as i64);
                made.push(tx.add_node("Service", vec![("name", name), ("size", size)])?);
            }
            Ok(made)
        });
        nodes.extend(made.map_err(text)?);
    }
    for start in (0..NODES * EDGES).step_by(BATCH) {
        let made = db.write_tx(|tx| {
            for n in start..start + BATCH {
                let (from, to) = (nodes[n % NODES], nodes[n * 7 % NODES]);
                let note = Value::String(format!("this is what {n} says about it"));
                tx.add_edge("CALLS", from, to, vec![("note", note)])?;
            }
            Ok(())
        });
        made.map_err(text)?;
    }
    Ok(db)
}

/// What a child does. It ends only by being killed.
///
/// # Errors
///
/// When it does not get that far.
pub fn child(what: What, from: &Path, to: &Path) -> Result<(), String> {
    let say = |word: &str| {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{word}").and_then(|()| out.flush());
    };
    match what {
        What::Backup => {
            let db = Database::open(from).map_err(text)?;
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    loop {
                        let mark = "write\n  add m: Mark\nend";
                        db.write(mark, &Parameters::new()).expect("a write");
                    }
                });
                say("ready");
                let made = db.backup(to);
                match made {
                    Ok(_) => say("done"),
                    Err(error) => {
                        eprintln!("{error}");
                        std::process::exit(3);
                    }
                }
            });
        }
        What::Restore => {
            say("ready");
            Database::restore(from, to).map_err(text)?;
            say("done");
        }
        What::Import => {
            say("ready");
            Database::import(from, to).map_err(text)?;
            say("done");
        }
    }
    loop {
        std::thread::park();
    }
}

/// Everything stored but the ID of the timeline, which is new in each copy.
fn entries(db: &Database) -> Result<Vec<Entry>, String> {
    let read = db.store().read().map_err(text)?;
    let timeline = Key::Meta("timeline_id".to_owned()).encode();
    let mut entries = Vec::new();
    for entry in read.range(&[], None).map_err(text)? {
        let (key, value) = entry.map_err(text)?;
        if key.as_ref() != timeline {
            entries.push((key.as_ref().to_vec(), value.as_ref().to_vec()));
        }
    }
    Ok(entries)
}

/// What all copies are held against.
struct Scene {
    /// A database, closed.
    source: PathBuf,
    /// A backup of it.
    backup: PathBuf,
    /// What a restore of that must hold.
    restored: Vec<Entry>,
    /// An export of it.
    export: PathBuf,
    /// The files of any export of the same data.
    files: BTreeMap<String, FileInfo>,
    /// How long an attempt takes when nobody interrupts it.
    takes: Duration,
}

/// Interrupts attempts until there were enough.
///
/// # Errors
///
/// What was wrong after one, with the place of its files.
pub fn run(settings: &Settings) -> Result<Report, String> {
    let (source, backup) = (
        settings.folder.join("source"),
        settings.folder.join("whole"),
    );
    std::fs::create_dir_all(&settings.folder).map_err(text)?;
    let db = make(&source)?;
    db.backup(&backup).map_err(text)?;
    let export = settings.folder.join("export");
    let files = db.export(&export).map_err(text)?.files;
    drop(db);
    let copy = settings.folder.join("copy");
    Database::restore(&backup, &copy).map_err(text)?;
    let mut scene = Scene {
        restored: entries(&Database::open(&copy).map_err(text)?)?,
        source,
        backup,
        export,
        files,
        takes: Duration::ZERO,
    };
    scene.takes = time(settings, &scene)?;
    let report = Mutex::new(Report::default());
    let started = AtomicU32::new(0);
    let broken = Mutex::new(None);
    std::thread::scope(|scope| {
        for job in 0..settings.jobs {
            let (scene, report, started, broken) = (&scene, &report, &started, &broken);
            scope.spawn(move || {
                if let Err(error) = work(settings, scene, job, started, report) {
                    // The others stop too.
                    started.fetch_add(settings.kills, Ordering::SeqCst);
                    broken.lock().unwrap().get_or_insert(error);
                }
            });
        }
    });
    match broken.into_inner().unwrap() {
        Some(error) => Err(error),
        None => Ok(report.into_inner().unwrap()),
    }
}

/// How long the whole takes, with as many at once as later.
fn time(settings: &Settings, scene: &Scene) -> Result<Duration, String> {
    let longest = Mutex::new(Ok(Duration::ZERO));
    std::thread::scope(|scope| {
        for job in 0..settings.jobs {
            let longest = &longest;
            scope.spawn(move || {
                let place = settings.folder.join(format!("time-{job}"));
                let took = prepare(settings, scene, &place).and_then(|from| {
                    let to = place.join("to");
                    let life = live(settings, &from, &to, None, None)?;
                    std::fs::remove_dir_all(&place).map_err(text)?;
                    Ok(life.took)
                });
                let mut longest = longest.lock().unwrap();
                *longest = match (took, longest.clone()) {
                    (Ok(took), Ok(longest)) => Ok(longest.max(took)),
                    (Err(error), _) | (_, Err(error)) => Err(error),
                };
            });
        }
    });
    longest.into_inner().unwrap()
}

/// What a job copies from: a database of its own, or the one backup.
fn prepare(settings: &Settings, scene: &Scene, place: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(place).map_err(text)?;
    match settings.what {
        What::Backup => {}
        What::Restore => return Ok(scene.backup.clone()),
        What::Import => return Ok(scene.export.clone()),
    }
    let from = place.join("db");
    copy_folder(&scene.source, &from).map_err(text)?;
    Ok(from)
}

struct Life {
    /// It said that it was done.
    done: bool,
    took: Duration,
}

/// Runs a child until it is done, or kills it after some time.
fn live(
    settings: &Settings,
    from: &Path,
    to: &Path,
    disk: Option<&Disk>,
    until: Option<Duration>,
) -> Result<Life, String> {
    let mut mounted = disk.map(Disk::mount).transpose().map_err(text)?;
    let mut command = Command::new(&settings.program);
    command
        .arg("copy")
        .arg(settings.what.to_string())
        .args([from, to])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(text)?;
    let mut lines = BufReader::new(child.stdout.take().expect("it is piped"));
    let mut line = String::new();
    lines.read_line(&mut line).map_err(text)?;
    let ready = line == "ready\n";
    let began = Instant::now();
    match until {
        Some(until) => std::thread::sleep(until),
        None => drop(lines.read_line(&mut line).map_err(text)?),
    }
    let took = began.elapsed();
    let ended = child.try_wait().map_err(text)?;
    if let Some(mounted) = &mut mounted {
        mounted.cut().map_err(text)?;
    }
    child.kill().map_err(text)?;
    child.wait().map_err(text)?;
    lines.read_to_string(&mut line).map_err(text)?;
    if ended.is_some() || !ready {
        let mut said = String::new();
        let mut errors = child.stderr.take().expect("it is piped");
        errors.read_to_string(&mut said).map_err(text)?;
        return Err(format!("the child ended by itself: {said}"));
    }
    Ok(Life {
        done: line.ends_with("done\n"),
        took,
    })
}

fn work(
    settings: &Settings,
    scene: &Scene,
    job: u32,
    started: &AtomicU32,
    report: &Mutex<Report>,
) -> Result<(), String> {
    let mut dice = Dice::new(settings.seed, u64::from(job));
    let place = settings.folder.join(format!("job-{job}"));
    let from = prepare(settings, scene, &place)?;
    let disk = settings.lazyfs.as_ref();
    let disk = disk.map(|program| Disk::new(program, &place.join("disk")));
    let disk = disk.transpose().map_err(text)?;
    // A little longer than it takes, so that some are done.
    let span = u64::try_from(scene.takes.as_micros()).unwrap_or(u64::MAX) * 5 / 4 + 1000;
    while started.fetch_add(1, Ordering::SeqCst) < settings.kills {
        let (seen, under) = match &disk {
            Some(disk) => (disk.seen.join("to"), disk.under.join("to")),
            None => (place.join("to"), place.join("to")),
        };
        let until = Duration::from_micros(dice.roll(span));
        let life = live(settings, &from, &seen, disk.as_ref(), Some(until))?;
        let evidence = place.join("killed");
        if under.exists() {
            copy_folder(&under, &evidence).map_err(text)?;
        }
        let kept = |problem| format!("{problem}\nkept in {}", evidence.display());
        let found = match settings.what {
            What::Backup => after_backup(&from, &under, life.done),
            What::Restore => after_restore(scene, &under, life.done),
            What::Import => after_import(scene, &under, &evidence, life.done),
        };
        let found = found.map_err(kept)?;
        *report.lock().unwrap().0.entry(found).or_default() += 1;
        std::fs::remove_dir_all(&under).map_err(text)?;
    }
    if settings.what == What::Backup {
        // It has gone through all of this.
        sound(&Database::open(&from).map_err(text)?)?;
    }
    Ok(())
}

fn sound(db: &Database) -> Result<(), String> {
    let report = db.inspect(Depth::Full).map_err(text)?;
    match report.problems.first() {
        None => Ok(()),
        Some(problem) => Err(format!("the database is not sound: {problem}")),
    }
}

/// How far it had come. `complete` is what the files claim.
fn how_far(to: &Path, complete: bool, done: bool) -> Result<&'static str, String> {
    match (complete, done) {
        (true, true) => Ok(DONE),
        (true, false) => Ok(UNSAID),
        (false, true) => Err("it was reported and is not complete".to_owned()),
        (false, false) => {
            let some = std::fs::read_dir(to).is_ok_and(|mut there| there.next().is_some());
            Ok(if some { PART } else { NOTHING })
        }
    }
}

/// Opens it once the system has released the locks of the child.
fn opened(folder: &Path) -> Result<Database, String> {
    let db = Mutex::new(None);
    patiently(|| {
        *db.lock().unwrap() = Some(Database::open(folder).map_err(text)?);
        Ok(crate::workload::State::default())
    })?;
    Ok(db.into_inner().unwrap().expect("it was opened"))
}

fn after_backup(from: &Path, to: &Path, done: bool) -> Result<&'static str, String> {
    let complete = to.join("manifest.json").exists();
    let far = how_far(to, complete, done)?;
    let db = opened(from)?;
    if complete {
        Database::verify(to, Depth::Full).map_err(|error| format!("complete, but {error}"))?;
        return Ok(far);
    }
    for depth in [Depth::Quick, Depth::Full] {
        if Database::verify(to, depth).is_ok() {
            return Err("a part passes for a backup".to_owned());
        }
    }
    let again = db.backup(to);
    again.map_err(|error| format!("another attempt: {error}"))?;
    Database::verify(to, Depth::Quick).map_err(|error| format!("the second: {error}"))?;
    Ok(far)
}

fn after_restore(scene: &Scene, to: &Path, done: bool) -> Result<&'static str, String> {
    let complete = to.join("data.redb").exists();
    let far = how_far(to, complete, done)?;
    if !complete {
        if to.join("restoring.redb").exists() && Database::open(to).is_ok() {
            return Err("a part can be opened".to_owned());
        }
        again(|| Database::restore(&scene.backup, to))?;
    }
    let db = opened(to)?;
    sound(&db)?;
    match entries(&db)? == scene.restored {
        true => Ok(far),
        false => Err("it holds something else than the backup".to_owned()),
    }
}

/// Another attempt, once the system has released the locks of the child.
fn again(attempt: impl Fn() -> manjo_engine::Result<Manifest>) -> Result<(), String> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match attempt() {
            Err(error) if is_taken(&error) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            done => {
                let done = done.map(drop);
                return done.map_err(|error| format!("another attempt: {error}"));
            }
        }
    }
}

fn timeline(db: &Database) -> Result<Vec<u8>, String> {
    let read = db.store().read().map_err(text)?;
    let key = Key::Meta("timeline_id".to_owned()).encode();
    let value = read.get(&key).map_err(text)?;
    Ok(value.ok_or("it has no timeline")?.as_ref().to_vec())
}

fn after_import(
    scene: &Scene,
    to: &Path,
    evidence: &Path,
    done: bool,
) -> Result<&'static str, String> {
    let complete = to.join("data.redb").exists();
    let mut far = how_far(to, complete, done)?;
    let mut begun = None;
    if !complete {
        if to.join("importing.redb").exists() {
            if Database::open(to).is_ok() {
                return Err("a part can be opened".to_owned());
            }
            // Of the copy, because opening it repairs it. The schema is a commit too.
            let store = Redb::open(evidence.join("importing.redb")).map_err(text)?;
            let part = Database::on(store, Options::default()).map_err(text)?;
            let commits = part.snapshot().and_then(|read| read.commit_seq());
            if commits.map_err(text)? > 1 {
                begun = Some(timeline(&part)?);
                far = CONTINUED;
            }
        }
        again(|| Database::import(&scene.export, to))?;
    }
    let db = opened(to)?;
    sound(&db)?;
    // It began a new history when it was made, and so once.
    if begun.is_some_and(|begun| timeline(&db).as_ref() != Ok(&begun)) {
        return Err("it began again and did not go on".to_owned());
    }
    let check = to.join("again");
    let files = db.export(&check).map_err(text)?.files;
    match files == scene.files {
        true => Ok(far),
        false => Err("it gives another export".to_owned()),
    }
}

fn is_taken(error: &Error) -> bool {
    error.message.contains("another program has") || error.message.contains("already open")
}

/// Makes backups, and restores them, on a small disk that has no room for them.
///
/// # Errors
///
/// What went wrong.
pub fn fill(folder: &Path, rounds: u64) -> Result<(), String> {
    let filler = folder.join("filler");
    let db = make(&folder.join("db"))?;
    let whole = folder.join("whole");
    db.backup(&whole).map_err(text)?;
    let export = folder.join("export");
    db.export(&export).map_err(text)?;
    let before = entries(&db)?;
    let mut dice = Dice::new(1, 0);
    for round in 0..rounds {
        fill_up(&filler)?;
        // Room for a part of it. An export is the smallest, with 1.6 MB, and the filler
        // may have left something too.
        let left = 64 * 1024 + dice.roll(300 * 1024);
        let file = std::fs::File::options().write(true).open(&filler);
        let file = file.map_err(text)?;
        let size = file.metadata().map_err(text)?.len();
        file.set_len(size.saturating_sub(left)).map_err(text)?;
        file.sync_all().map_err(text)?;
        // Linux keeps the space of a removed file as long as it is open.
        drop(file);
        let to = folder.join(format!("to-{round}"));
        let made = match round % 4 {
            0 => db.backup(&to),
            1 => Database::restore(&whole, &to),
            2 => db.export(&to),
            _ => Database::import(&export, &to),
        };
        match made {
            Err(error) if error.code == Code::StorageFull => {}
            other => return Err(format!("round {round}, with {left} bytes: {other:?}")),
        }
        for name in [
            "manifest.json",
            "entries.bin",
            "data.jsonl",
            "data.redb",
            "restoring.redb",
        ] {
            if to.join(name).exists() {
                return Err(format!("round {round}: {name} was left"));
            }
        }
        if entries(&db)? != before {
            return Err(format!("round {round}: the database has changed"));
        }
        std::fs::remove_file(&filler).map_err(text)?;
        if round % 4 == 3 {
            // What it had done was kept, and it goes on.
            Database::import(&export, &to).map_err(text)?;
            sound(&Database::open(&to).map_err(text)?)?;
        }
        std::fs::remove_dir_all(&to).map_err(text)?;
    }
    // With room again, all goes on.
    db.write("write\n  add m: Mark\nend", &Parameters::new())
        .map_err(text)?;
    sound(&db)?;
    let last = folder.join("last");
    db.backup(&last).map_err(text)?;
    Database::verify(&last, Depth::Quick).map_err(text)?;
    Ok(())
}

//! Flips one bit in copies of a store, and sees who notices.
//!
//! Neither store promises to: redb checks its checksums only when it repairs a
//! file, and LMDB has none. So this measures what the graph layer must do itself.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use manjo_core::Catalog;
use manjo_graph::Graph;
use manjo_graph::layout::{Direction, PropertyKey};
use manjo_graph::store::{Read, Store};

use crate::kill::{copy_folder, start};
use crate::workload::State;
use crate::{Candidate, Dice, graph, open_lmdb, open_redb};

/// Commits in the store that is damaged.
const COMMITS: u64 = 60;
/// A child that takes longer hangs.
const PATIENCE: Duration = Duration::from_secs(20);

/// What a run is about.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The `crash` program, which is run again as each child.
    pub program: PathBuf,
    /// The store to test.
    pub candidate: Candidate,
    /// How many copies are damaged.
    pub flips: u32,
    /// How many children at once.
    pub jobs: u32,
    /// Decides what is written and which bits flip.
    pub seed: u64,
    /// Whether the program that wrote the store was killed, so that opening it
    /// repairs it.
    pub killed: bool,
    /// Asks redb to check all its checksums first.
    pub verify: bool,
    /// Where the stores go.
    pub folder: PathBuf,
}

/// How often each thing happened.
#[derive(Clone, Debug, Default)]
pub struct Report(pub BTreeMap<String, u32>);

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (outcome, times) in &self.0 {
            write!(f, "\n  {times:5}  {outcome}")?;
        }
        Ok(())
    }
}

fn data(candidate: Candidate) -> &'static str {
    match candidate {
        Candidate::Redb => "data.redb",
        Candidate::Lmdb => "data.mdb",
    }
}

/// Damages copies of one store.
///
/// # Errors
///
/// When the harness itself cannot work.
pub fn run(settings: &Settings) -> Result<Report, String> {
    let text = |error: std::io::Error| error.to_string();
    let whole = settings.folder.join("whole");
    let child = |folder: &Path, end: &str| {
        let mut child = Command::new(&settings.program);
        child.args(["flipped", &settings.candidate.to_string()]);
        child.arg(folder).arg(settings.seed.to_string()).arg(end);
        child.stdin(Stdio::null());
        child.stdout(Stdio::piped()).stderr(Stdio::null());
        start(&mut child).map_err(text)
    };
    let end = if settings.killed { "die" } else { "make" };
    child(&whole, end)?.wait().map_err(text)?;
    let look = if settings.verify { "verify" } else { "look" };

    let bytes = std::fs::read(whole.join(data(settings.candidate))).map_err(text)?;
    let next = AtomicU32::new(0);
    let report = Mutex::new(Report::default());
    let one = |number: u32| -> Result<String, String> {
        let copy = settings.folder.join(format!("copy-{number}"));
        copy_folder(&whole, &copy).map_err(text)?;
        let mut bytes = bytes.clone();
        // The first copy stays whole: the harness must find nothing wrong with it.
        if number > 0 {
            let mut dice = Dice::new(settings.seed, u64::from(number));
            // Empty space says nothing, so a byte with something in it is hit.
            let at = loop {
                let at = dice.roll(bytes.len() as u64) as usize;
                if bytes[at] != 0 {
                    break at;
                }
            };
            bytes[at] ^= 1 << dice.roll(8);
        }
        std::fs::write(copy.join(data(settings.candidate)), bytes).map_err(text)?;
        let mut child = child(&copy, look)?;
        let until = Instant::now() + PATIENCE;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(text)? {
                break Some(status);
            }
            if Instant::now() > until {
                child.kill().map_err(text)?;
                child.wait().map_err(text)?;
                break None;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        let said = child.wait_with_output().map_err(text)?.stdout;
        std::fs::remove_dir_all(&copy).map_err(text)?;
        Ok(match status {
            None => "the program hangs".to_owned(),
            Some(status) if status.success() => String::from_utf8_lossy(&said).trim().to_owned(),
            Some(status) if status.code() == Some(101) => "the library panics".to_owned(),
            Some(status) => format!("the program dies: {status}"),
        })
    };
    let first = one(0)?;
    if first != HARMLESS {
        return Err(format!("a whole copy gives: {first}"));
    }
    let broken = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..settings.jobs {
            scope.spawn(|| {
                loop {
                    let number = next.fetch_add(1, Ordering::SeqCst) + 1;
                    if number > settings.flips {
                        return;
                    }
                    match one(number) {
                        Ok(said) => *report.lock().unwrap().0.entry(said).or_default() += 1,
                        Err(error) => *broken.lock().unwrap() = Some(error),
                    }
                }
            });
        }
    });
    match broken.into_inner().unwrap() {
        Some(error) => Err(error),
        None => Ok(report.into_inner().unwrap()),
    }
}

const HARMLESS: &str = "nothing changed that is in use";

/// What a child does: makes the store, or looks at a damaged one.
///
/// # Errors
///
/// When the store cannot be made.
pub fn child(candidate: Candidate, folder: &Path, seed: u64, what: &str) -> Result<(), String> {
    if matches!(what, "make" | "die") {
        let text = |error: manjo_graph::store::Error| error.to_string();
        return match candidate {
            Candidate::Redb => make(open_redb(folder).map_err(text)?, seed, what == "die"),
            Candidate::Lmdb => make(open_lmdb(folder).map_err(text)?, seed, what == "die"),
        };
    }
    if what == "verify" && candidate == Candidate::Redb {
        let whole = redb::Database::open(folder.join(data(candidate)))
            .map_err(|_| ())
            .and_then(|mut database| database.check_integrity().map_err(|_| ()));
        if whole != Ok(true) {
            println!("the store notices, when it is asked to check itself");
            return Ok(());
        }
    }
    let said = match candidate {
        Candidate::Redb => open_redb(folder).map(|store| look(store, seed)),
        Candidate::Lmdb => open_lmdb(folder).map(|store| look(store, seed)),
    };
    println!("{}", said.unwrap_or("the store notices, on opening"));
    Ok(())
}

fn make<S: Store>(store: S, seed: u64, die: bool) -> Result<(), String> {
    let graph = graph::open(store)?;
    for n in 1..=COMMITS {
        graph::commit(&graph, seed, n)?;
    }
    if die {
        std::process::abort();
    }
    Ok(())
}

fn look<S: Store>(store: S, seed: u64) -> &'static str {
    let mut state = State::default();
    state
        .advance_graph(seed, COMMITS)
        .expect("the commits can be made in memory");
    let Ok(read) = store.read() else {
        return "the store notices, on reading";
    };
    match raw(&read) {
        None => return "the store notices, on reading",
        Some(found) if found == state.entries => return HARMLESS,
        Some(found) => {
            let mut older = State::default();
            let made = older.advance_graph(seed, COMMITS - 1);
            if made.is_ok() && found == older.entries {
                return "the last commit is gone, and all before it is whole";
            }
        }
    }
    drop(read);
    let Ok(graph) = graph::open(store) else {
        return "the graph layer notices, on opening";
    };
    match walk(&graph, &graph::catalog()) {
        Err(_) => "the graph layer notices, on reading",
        Ok(()) if graph::sound(&graph).is_err() => {
            "something is missing or extra; only `check` notices"
        }
        Ok(()) => "nobody notices",
    }
}

fn raw(read: &impl Read) -> Option<BTreeMap<Vec<u8>, Vec<u8>>> {
    let entries = read.range(&[], None).ok()?;
    let entries =
        entries.map(|entry| entry.map(|(k, v)| (k.as_ref().to_vec(), v.as_ref().to_vec())));
    entries.collect::<Result<_, _>>().ok()
}

/// Reads all there is, the way it is read in use: the graph, the indexes, the log,
/// and the receipts.
fn walk<S: Store>(graph: &Graph<S>, catalog: &Catalog) -> manjo_graph::Result<()> {
    let read = graph.read()?;
    for node in read.nodes()? {
        let (id, record) = node?;
        let node_type = catalog.node_types().find(|(_, t)| t.id == record.type_id);
        for property in node_type.iter().flat_map(|(_, t)| t.properties.values()) {
            let value = record.properties.get(&PropertyKey::Declared(property.id));
            if let Some(value) = value.filter(|_| property.indexed) {
                read.find(property.id, value)?;
            }
        }
        for (_, edge_type) in catalog.relationship_types() {
            for direction in Direction::BOTH {
                for neighbor in read.neighbors(id, direction, edge_type.id)? {
                    neighbor?;
                }
            }
        }
    }
    for edge in read.edges()? {
        edge?;
    }
    for (_, node_type) in catalog.node_types() {
        for member in read.members(node_type.id)? {
            member?;
        }
    }
    for number in 1..=read.commit_seq()? {
        if let Some(entry) = read.log(number)? {
            read.receipt(&entry.request)?;
        }
    }
    Ok(())
}

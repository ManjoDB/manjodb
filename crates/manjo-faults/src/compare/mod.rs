//! Histories that the engine and `manjo-ref` must agree on (I11).
//!
//! A history is a schema and a list of steps, kept as JSON: whatever fails can be
//! saved, run again, and made smaller. Both sides start empty. After each step they
//! must have given the same answer and hold the same objects.
//!
//! | `do` | What happens |
//! | --- | --- |
//! | `write` | A document under request number `id`. The same number again is a retry |
//! | `cut` | The same, and the power fails in the middle. Then the client asks again |
//! | `dry` | A dry run |
//! | `read` | The first page of a query. `next` gets the one after it, whatever happened since |
//! | `path` | `reach` or `shortest_path` |
//! | `find` | `find_nodes` |
//! | `migrate` | A migration file with these steps |
//! | `push` | Another schema document |
//! | `lookup` | The client asks what became of a request, and so fences one that did not happen |
//! | `time` | Both clocks are set, ahead or back |
//! | `reopen` | The database is closed and opened |
//! | `backup` | Both sides keep a copy, in place of the last one |
//! | `move` | The engine is exported, and goes on with an import of that |
//! | `restore` | Both go back to that copy. The client keeps its cursors |
//!
//! Both share the front end, the values, and the catalog. A mistake in those stays
//! hidden here, and only the corpus can show it.

mod generate;
mod shrink;

use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use manjo_core::{Catalog, CatalogError, Change, migration_checksum, migration_file};
use manjo_core::{value_from_json, value_to_json};
use manjo_engine::{Clock, Database, Error, Lookup, Options, Parameters, Receipt, Snapshot, Value};
use manjo_ref::Limits;
use serde_json::{Map, Value as Json, json};

use crate::power::Life;

pub use shrink::shrink;

/// The first thing on which the two sides differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    /// The number of the step, from 0.
    pub step: usize,
    /// What differs: `answer`, `data`, `check`, or `panic`, and at which kind of step.
    pub what: String,
    /// Both sides.
    pub detail: String,
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let detail: String = self.detail.chars().take(3000).collect();
        write!(f, "step {}: {}\n{detail}", self.step, self.what)
    }
}

/// How often each answer was given, by kind of step.
pub type Tally = BTreeMap<String, u64>;

type Answer<T = ()> = Result<T, (&'static str, String)>;

/// Both databases on their way through a history.
struct Pair {
    life: Life,
    db: Option<Database>,
    reference: manjo_ref::Database,
    /// The next number for a migration file. A push is one for the reference only.
    numbers: [u64; 2],
    /// Where each query goes on: with the engine, and with the reference.
    cursors: BTreeMap<u64, (Json, [String; 2])>,
    /// Every receipt that the client has, by request ID.
    receipts: BTreeMap<String, Receipt>,
    /// What the clock of the engine says.
    clock: Arc<AtomicI64>,
    saved: Option<Saved>,
    restores: u64,
    /// For backups. It is there once it is needed.
    folder: PathBuf,
}

/// What a restore goes back to. The backup itself is in the folder.
struct Saved {
    reference: manjo_ref::Database,
    numbers: [u64; 2],
    receipts: BTreeMap<String, Receipt>,
    commit_seq: u64,
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A folder of its own for each pair.
fn new_folder() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (process, n) = (std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst));
    std::env::temp_dir().join(format!("manjo-compare-{process}-{n}"))
}

/// When a history begins, in milliseconds since 1970.
const START: i64 = 1_790_000_000_000;

fn options(clock: &Arc<AtomicI64>) -> Options {
    let now = Arc::clone(clock);
    Options {
        clock: Clock::new(move || now.load(Ordering::SeqCst)),
        // A slow machine must not decide what is refused.
        writer_wait: Duration::from_secs(600),
        write_time: Duration::from_secs(600),
        read_time: Duration::from_secs(600),
        ..Options::default()
    }
}

/// The request ID of a step: its number `id`, and the time when it was `made`.
fn request_id(step: &Json) -> String {
    let n = step["id"].as_u64().expect("a request number");
    let made = step["made"].as_i64().expect("the time of a request");
    let (high, low) = (made >> 16, made & 0xffff);
    format!("{high:08x}-{low:04x}-7cc3-9d1e-{n:012x}")
}

fn parameters(step: &Json) -> Parameters {
    let given = step["params"].as_object().into_iter().flatten();
    let given = given.map(|(name, value)| {
        let value = value_from_json(value).expect("the history holds wire values");
        (name.clone(), Some(value))
    });
    given.collect()
}

fn text<'j>(step: &'j Json, key: &str) -> &'j str {
    step[key].as_str().expect("the step has this text")
}

/// The objects as `manjo-ref` dumps its own, without the counters.
fn dump(read: &Snapshot) -> Result<String, Error> {
    let properties = |properties: &BTreeMap<String, Value>| -> Map<String, Json> {
        let all = properties.iter();
        all.map(|(name, value)| (name.clone(), value_to_json(value)))
            .collect()
    };
    let (mut nodes, mut edges) = (BTreeMap::new(), BTreeMap::new());
    for (name, _) in read.catalog().node_types() {
        for id in read.nodes(name)? {
            let id = id?;
            let node = read.node(id)?.expect("it is a member of its type");
            let line = json!({"node": id.to_string(), "type": node.node_type,
                              "properties": properties(&node.properties)});
            nodes.insert(id, line);
        }
    }
    for (name, _) in read.catalog().relationship_types() {
        for id in read.edges(name)? {
            let id = id?;
            let edge = read.edge(id)?.expect("it was just listed");
            let line = json!({"edge": id.to_string(), "type": edge.relationship_type,
                              "from": edge.from.to_string(), "to": edge.to.to_string(),
                              "properties": properties(&edge.properties)});
            edges.insert(id, line);
        }
    }
    let lines = nodes.values().chain(edges.values());
    Ok(lines.map(|line| format!("{line}\n")).collect())
}

fn dump_ref(reference: &manjo_ref::Database) -> String {
    let all = reference.dump();
    all.split_once('\n')
        .map_or(String::new(), |(_, objects)| objects.to_owned())
}

/// What a client sees of an error: the code, and the place in the document.
fn seen_error(error: &Error) -> Json {
    let span = error.span.unwrap_or_default();
    json!([error.code.code(), error.code.name(), span.start, span.end])
}
fn seen_diagnostic(found: &manjo_mql::Diagnostic) -> Json {
    json!([
        found.code.code(),
        found.code.name(),
        found.span.start,
        found.span.end
    ])
}
/// An error without a place in a document.
fn seen_path_error(error: &manjo_ref::PathError) -> Json {
    json!([error.code, error.name, 0, 0])
}
/// The engine has made a commit for the schema, so its numbers are ahead.
fn without_commit(mut receipt: Json) -> Json {
    receipt
        .as_object_mut()
        .map(|receipt| receipt.remove("commit_seq"));
    receipt
}
/// A page without what may differ: the cursor, and how much was looked at.
fn seen_page(page: &Json) -> Json {
    json!([
        page["rows"],
        page["columns"],
        page["page"]["has_more"],
        page["page"]["continuation"]
    ])
}
fn seen_schema_error(code: &str, step: Option<usize>, count: usize, ids: &[String]) -> Json {
    json!([code, step, count, ids])
}

fn agree(ours: &Json, theirs: &Json) -> Answer {
    match ours == theirs {
        true => Ok(()),
        false => Err((
            "answer",
            format!("the engine: {ours}\nthe reference: {theirs}"),
        )),
    }
}

/// The kind of a step, for the tally. A write of lists is one of its own.
fn kind(step: &Json) -> String {
    let kind = text(step, "do");
    match (kind, step.get("lists")) {
        ("write", Some(_)) => "sync".to_owned(),
        (_, Some(_)) => format!("sync_{kind}"),
        (_, None) => kind.to_owned(),
    }
}

/// The name of an answer, for the tally.
fn name(answer: &Json) -> String {
    let code = answer.as_array().and_then(|parts| parts.get(1)?.as_str());
    code.unwrap_or("done").to_owned()
}

impl Pair {
    fn new(schema: &Json) -> Result<Self, String> {
        let document = schema.to_string();
        let catalog = Catalog::from_schema_document(&document);
        let catalog = catalog.map_err(|error| error.to_string())?;
        let header = r#"{"next_node_id": 1, "next_edge_id": 1}"#;
        let reference = manjo_ref::Database::load(catalog, [7; 16], header);
        let mut reference = reference.map_err(|error| error.to_string())?;
        let clock = Arc::new(AtomicI64::new(START));
        let life = Life::new();
        let db = life
            .open(options(&clock))
            .map_err(|error| error.to_string())?;
        db.push(&document, false)
            .map_err(|error| error.to_string())?;
        reference.set_time(START.unsigned_abs());
        reference.note_request(START.unsigned_abs());
        Ok(Self {
            life,
            db: Some(db),
            clock,
            reference,
            numbers: [1, 1],
            cursors: BTreeMap::new(),
            receipts: BTreeMap::new(),
            saved: None,
            restores: 0,
            folder: new_folder(),
        })
    }

    fn db(&self) -> &Database {
        self.db.as_ref().expect("it is open between steps")
    }

    /// Opens the database on what is on its disk now.
    fn open(&mut self) -> Answer {
        let opened = self.life.open(options(&self.clock));
        self.db = Some(opened.map_err(|error| ("answer", format!("it does not open: {error}")))?);
        self.sound()
    }

    fn sound(&self) -> Answer {
        let problems = self.db().check();
        let problems = problems.map_err(|error| ("check", error.to_string()))?;
        match problems.first() {
            None => Ok(()),
            Some(first) => Err(("check", format!("{} problems: {first}", problems.len()))),
        }
    }

    /// Does one step on both sides. Returns the answer they agreed on.
    fn step(&mut self, step: &Json) -> Answer<Json> {
        let mut before = self.commit_seq()?;
        let objects = dump_ref(&self.reference);
        let kind = text(step, "do");
        let answer = match kind {
            "write" => self.write(step)?,
            "cut" => self.cut(step)?,
            "dry" => self.dry(step)?,
            "read" => self.read(step["key"].as_u64(), step, &step["mql"], None)?,
            "next" => self.next(step)?,
            "path" => self.path(step)?,
            "find" => self.find(step)?,
            "lookup" => self.lookup(step)?,
            "time" => {
                let to = step["to"].as_i64().expect("a time");
                self.clock.store(to, Ordering::SeqCst);
                self.reference.set_time(to.unsigned_abs());
                json!([])
            }
            "migrate" => self.migrate(step)?,
            "push" => self.push(step)?,
            "reopen" => {
                self.db = None;
                self.life.close();
                self.open()?;
                json!([])
            }
            "backup" => self.backup()?,
            "move" => {
                before = self.moved()?;
                json!([])
            }
            "restore" => match self.restore()? {
                Some(commit_seq) => {
                    before = commit_seq;
                    json!([])
                }
                None => json!(["", "nothing_saved"]),
            },
            other => panic!("no step `{other}`"),
        };

        if ["migrate", "push"].contains(&kind) && answer == json!(true) {
            // Its receipt has an ID that the engine made up.
            let floor = self.reference.receipt_floor().unwrap_or(0);
            let now = self.clock.load(Ordering::SeqCst).unsigned_abs();
            self.reference.note_request(now.max(floor + 1));
        }
        self.pruned()?;

        let failed = |error: Error| ("data", error.to_string());
        let read = self.db().snapshot().map_err(failed)?;
        let (ours, theirs) = (dump(&read).map_err(failed)?, dump_ref(&self.reference));
        if ours != theirs {
            return Err((
                "data",
                format!("the engine:\n{ours}\nthe reference:\n{theirs}"),
            ));
        }
        if read.catalog_epoch() != self.reference.epoch() {
            let epochs = [read.catalog_epoch(), self.reference.epoch()];
            return Err(("data", format!("epochs {epochs:?}")));
        }
        let changed = match kind {
            "migrate" | "push" => answer == json!(true),
            "restore" | "move" => false,
            _ => theirs != objects,
        };
        let after = self.commit_seq()?;
        if after != before + u64::from(changed) {
            return Err((
                "data",
                format!("commit {before} became {after}, changed: {changed}"),
            ));
        }
        Ok(answer)
    }

    fn backup(&mut self) -> Answer<Json> {
        let failed = |error: Error| ("answer", error.to_string());
        let folder = self.folder.join("backup");
        let _ = std::fs::remove_dir_all(&folder);
        let manifest = self.db().backup(&folder).map_err(failed)?;
        let nodes: u64 = manifest.nodes.values().sum();
        let edges: u64 = manifest.edges.values().sum();
        let ours = json!([nodes, edges, manifest.catalog_epoch]);
        let objects = dump_ref(&self.reference);
        let count = |sort: &str| objects.lines().filter(|line| line.contains(sort)).count();
        // Each line has the ID of its object under one of these, and JSON escapes quotes.
        let theirs = json!([
            count("\"node\":\""),
            count("\"edge\":\""),
            self.reference.epoch()
        ]);
        agree(&ours, &theirs)?;
        self.saved = Some(Saved {
            reference: self.reference.clone(),
            numbers: self.numbers,
            receipts: self.receipts.clone(),
            commit_seq: self.commit_seq()?,
        });
        Ok(json!([]))
    }

    /// Returns the last commit of the import, which has other numbers.
    fn moved(&mut self) -> Answer<u64> {
        let failed = |error: Error| ("answer", error.to_string());
        let io = |error: std::io::Error| ("answer", error.to_string());
        let (from, to) = (self.folder.join("export"), self.folder.join("imported"));
        self.db().export(&from).map_err(failed)?;
        // The two were written apart, and must write the same.
        let data = std::fs::read_to_string(from.join("data.jsonl")).map_err(io)?;
        if data != self.reference.dump() {
            let theirs = self.reference.dump();
            return Err((
                "data",
                format!("exported:\n{data}\nthe reference:\n{theirs}"),
            ));
        }
        Database::import(&from, &to).map_err(failed)?;
        let file = std::fs::read(to.join("data.redb")).map_err(io)?;
        for folder in [from, to] {
            std::fs::remove_dir_all(folder).map_err(io)?;
        }
        self.restores += 1;
        self.reference.forget_requests(self.restores);
        self.receipts.clear();
        self.db = None;
        self.life.replace(file);
        self.open()?;
        self.commit_seq()
    }

    /// Returns the last commit in the backup, if there is one.
    fn restore(&mut self) -> Answer<Option<u64>> {
        let Some(saved) = &self.saved else {
            return Ok(None);
        };
        let to = self.folder.join("restored");
        let made = Database::restore(self.folder.join("backup"), &to);
        made.map_err(|error| ("answer", error.to_string()))?;
        let file = std::fs::read(to.join("data.redb"));
        let file = file.map_err(|error| ("answer", error.to_string()))?;
        let _ = std::fs::remove_dir_all(&to);
        self.restores += 1;
        self.reference = saved.reference.clone();
        self.reference.begin_new_history(self.restores);
        let now = self.clock.load(Ordering::SeqCst);
        self.reference.set_time(now.unsigned_abs());
        self.numbers = saved.numbers;
        self.receipts = saved.receipts.clone();
        let commit_seq = saved.commit_seq;
        self.db = None;
        self.life.replace(file);
        self.open()?;
        Ok(Some(commit_seq))
    }

    fn commit_seq(&self) -> Answer<u64> {
        let seq = self.db().snapshot().and_then(|read| read.commit_seq());
        seq.map_err(|error| ("data", error.to_string()))
    }

    /// The engine decides when old receipts go, and the reference how far that may go.
    fn pruned(&mut self) -> Answer {
        let read = self.db().snapshot().and_then(|read| read.receipt_floor());
        let ours = read.map_err(|error| ("data", error.to_string()))?;
        if ours > self.reference.receipt_floor().unwrap_or(0) {
            self.reference.prune(usize::MAX);
        }
        match self.reference.receipt_floor().unwrap_or(0) {
            theirs if theirs == ours => Ok(()),
            theirs => Err(("data", format!("requests until {ours} go, not {theirs}"))),
        }
    }

    fn lookup(&mut self, step: &Json) -> Answer<Json> {
        let id = request_id(step);
        let ours = match self.db().lookup(&id, Duration::from_secs(600)) {
            Lookup::Committed(receipt) => {
                if self
                    .receipts
                    .get(&id)
                    .is_some_and(|known| *known != *receipt)
                {
                    return Err(("answer", format!("another receipt: {receipt:?}")));
                }
                json!([without_commit(receipt.to_json()), "committed"])
            }
            Lookup::NotCommitted => json!(["", "not_committed"]),
            Lookup::Pending => json!(["", "pending"]),
            Lookup::Unknown(_) => json!(["", "unknown"]),
        };
        let theirs = match self.reference.lookup(&id) {
            manjo_ref::Lookup::Committed(receipt) => {
                json!([without_commit(receipt.to_json()), "committed"])
            }
            manjo_ref::Lookup::NotCommitted => json!(["", "not_committed"]),
            manjo_ref::Lookup::Unknown => json!(["", "unknown"]),
        };
        agree(&ours, &theirs)?;
        Ok(json!(["", ours[1]]))
    }

    fn write(&mut self, step: &Json) -> Answer<Json> {
        let id = request_id(step);
        let ours = self.send(&id, step);
        self.written(&id, step, ours)
    }

    /// Gives a write to the engine: a document, or lists.
    fn send(&self, id: &str, step: &Json) -> Result<Receipt, Error> {
        match step.get("lists") {
            Some(lists) => self.db().sync(id, lists),
            None => {
                let (mql, given) = (text(step, "mql"), parameters(step));
                self.db().write_once(id, mql, &given)
            }
        }
    }

    /// Lets the reference do a write that the engine has done.
    fn written(&mut self, id: &str, step: &Json, ours: Result<Receipt, Error>) -> Answer<Json> {
        let limits = Limits::default();
        let theirs = match step.get("lists") {
            Some(lists) => {
                let theirs = self.reference.sync(id, lists, limits);
                theirs.map_err(|error| seen_path_error(&error))
            }
            None => {
                let (mql, given) = (text(step, "mql"), parameters(step));
                let theirs = self.reference.write(id, mql, &given, limits);
                theirs.map_err(|error| seen_diagnostic(&error))
            }
        };
        let theirs = theirs.map(|receipt| without_commit(receipt.to_json()));
        let theirs = theirs.unwrap_or_else(|error| error);
        match ours {
            Ok(receipt) => {
                let seen = without_commit(receipt.to_json());
                agree(&seen, &theirs)?;
                self.receipts.insert(id.to_owned(), receipt);
                Ok(json!({}))
            }
            Err(error) => {
                let seen = seen_error(&error);
                agree(&seen, &theirs)?;
                Ok(seen)
            }
        }
    }

    fn cut(&mut self, step: &Json) -> Answer<Json> {
        let id = &request_id(step);
        let start = self.life.events();
        let reported = self.send(id, step);
        let number = |key: &str| step[key].as_u64().expect("a number");
        // The client hears of it only if the power outlasts the write.
        let end = self.life.events();
        let at = start + (end - start) * number("at") as usize / 1000;
        self.db = None;
        self.life.cut(at, number("seed"));
        self.open()?;
        let kept = self.db().receipt(id);
        let kept = kept.map_err(|error| ("answer", error.to_string()))?;
        // The number can have been used before, and then this is the old receipt.
        let is_new = !self.receipts.contains_key(id);
        if let Some(receipt) = kept.as_ref().filter(|_| is_new) {
            self.written(id, step, Ok(receipt.clone()))?;
        }
        if at == end && reported.is_ok() && kept.is_none() {
            return Err(("answer", "a write that was reported is lost".to_owned()));
        }
        // It cannot know, and asks again.
        let ours = self.send(id, step);
        self.written(id, step, ours)
    }

    fn dry(&mut self, step: &Json) -> Answer<Json> {
        let limits = Limits::default();
        let (theirs, ours) = match step.get("lists") {
            Some(lists) => {
                let theirs = self.reference.dry_run_sync(lists, limits);
                let theirs = theirs.map_err(|error| seen_path_error(&error));
                (theirs, self.db().dry_run_sync(lists))
            }
            None => {
                let (mql, given) = (text(step, "mql"), parameters(step));
                let theirs = self.reference.dry_run(mql, &given, limits);
                let theirs = theirs.map_err(|error| seen_diagnostic(&error));
                (theirs, self.db().dry_run(mql, &given))
            }
        };
        let theirs = theirs.map(|receipt| receipt.to_json());
        let theirs = theirs.unwrap_or_else(|error| error);
        match ours {
            Ok(receipt) => agree(&receipt.to_json(), &theirs).map(|()| json!({})),
            Err(error) => {
                let ours = seen_error(&error);
                agree(&ours, &theirs)?;
                Ok(ours)
            }
        }
    }

    fn read(
        &mut self,
        key: Option<u64>,
        step: &Json,
        mql: &Json,
        after: Option<[String; 2]>,
    ) -> Answer<Json> {
        let mql = mql.as_str().expect("a document");
        let take = step["take"].as_u64().unwrap_or(100);
        let mql = match after {
            None => format!("{mql}\ntake {take}"),
            Some(_) => format!("{mql}\ntake {take} after $cursor"),
        };
        let with = |side: usize| {
            let mut given = parameters(step);
            if let Some(after) = &after {
                let cursor = Value::String(after[side].clone());
                given.insert("cursor".to_owned(), Some(cursor));
            }
            given
        };
        let theirs = self.reference.read(&mql, &with(1), Limits::default());
        let ours = self.db().query(&mql, &with(0));
        let seen = match &ours {
            Ok(page) => seen_page(&page.to_json()),
            Err(error) => seen_error(error),
        };
        let expected = match &theirs {
            Ok(page) => seen_page(&page.to_json()),
            Err(error) => seen_diagnostic(error),
        };
        agree(&seen, &expected)?;
        if after.is_none() {
            self.count(&mql, &with(0))?;
        }
        let (Ok(ours), Ok(theirs)) = (ours, theirs) else {
            return Ok(seen);
        };
        match (key, ours.cursor, theirs.cursor) {
            (Some(key), Some(ours), Some(theirs)) => {
                self.cursors.insert(key, (step.clone(), [ours, theirs]));
            }
            (Some(key), None, None) => drop(self.cursors.remove(&key)),
            (_, ours, theirs) if ours.is_some() != theirs.is_some() => {
                return Err(("answer", "only one side gives a cursor".to_owned()));
            }
            _ => {}
        }
        Ok(if ours.rows.is_empty() {
            json!([])
        } else {
            json!({})
        })
    }

    /// How many rows a query has in all.
    fn count(&self, mql: &str, given: &Parameters) -> Answer {
        let ours = match self.db().count(mql, given) {
            Ok(body) => body["count"].clone(),
            Err(error) => seen_error(&error),
        };
        let theirs = match self.reference.count(mql, given, Limits::default()) {
            Ok(count) => json!(count),
            Err(error) => seen_diagnostic(&error),
        };
        agree(&ours, &theirs)
    }

    fn next(&mut self, step: &Json) -> Answer<Json> {
        let key = step["key"].as_u64().expect("the key of a query");
        // The query had one page, or making the history smaller took it away.
        let Some((first, cursors)) = self.cursors.get(&key).cloned() else {
            return Ok(json!(["", "nothing_left"]));
        };
        self.read(Some(key), &first, &first["mql"], Some(cursors))
    }

    fn path(&mut self, step: &Json) -> Answer<Json> {
        let request = &step["request"];
        let limits = Limits::default();
        let (ours, theirs) = match text(step, "op") {
            "reach" => (
                self.db().reach(request),
                self.reference.reach(request, limits),
            ),
            _ => (
                self.db().shortest_path(request),
                self.reference.shortest_path(request, limits),
            ),
        };
        // The numbers of commits differ, and how much was looked at may.
        let seen = |mut body: Json| {
            body.as_object_mut().map(|body| body.remove("meta"));
            body
        };
        let theirs = theirs.map_or_else(|error| json!([error.code, error.name]), seen);
        let ours = match ours {
            Ok(body) => seen(body),
            Err(error) => json!([error.code.code(), error.code.name()]),
        };
        // `true` promises that no path of any length exists, and the two can differ in
        // whether they know it (RFC-0011 §2). So the promise is checked, and not compared.
        let (mut ours, mut theirs) = (ours, theirs);
        if text(step, "op") != "reach" && ours["path"].is_null() && ours.is_object() {
            let promised = ours["complete"] == true;
            for body in [&mut ours, &mut theirs] {
                body.as_object_mut().map(|body| body.remove("complete"));
            }
            let mut longest = request.clone();
            longest["max_depth"] = json!(32);
            let any = self.reference.shortest_path(&longest, Limits::default());
            if promised && any.is_ok_and(|body| body["outcome"] == "found") {
                let message = format!("{request} has a longer path, and the engine ruled it out");
                return Err(("answer", message));
            }
        }
        agree(&ours, &theirs)?;
        // For the tally: whether anything was found.
        let found = ours["results"]
            .as_array()
            .is_some_and(|results| !results.is_empty());
        Ok(match ours.is_array() {
            true => ours,
            false if found || ours["outcome"] == "found" => {
                match request.to_string().contains(r#""where":"#) {
                    true => json!(["", "done_under_conditions"]),
                    false => json!({}),
                }
            }
            false => json!(["", "no_path"]),
        })
    }

    fn find(&mut self, step: &Json) -> Answer<Json> {
        let request = &step["request"];
        // The numbers of commits differ, and the rest must not.
        let seen = |mut body: Json| {
            body["meta"]
                .as_object_mut()
                .map(|meta| meta.remove("commit_seq"));
            body
        };
        let theirs = self.reference.find_nodes(request, Limits::default());
        let theirs = theirs.map_or_else(|error| json!([error.code, error.name]), seen);
        let ours = match self.db().find_nodes(request) {
            Ok(body) => seen(body),
            Err(error) => json!([error.code.code(), error.code.name()]),
        };
        agree(&ours, &theirs)?;
        Ok(match ours.is_array() {
            true => ours,
            false if ours["total"] == 0 => json!(["", "nothing_found"]),
            false => json!({}),
        })
    }

    fn migrate(&mut self, step: &Json) -> Answer<Json> {
        let files = self.numbers.map(|number| {
            let mut file = json!({
                "format": 1, "number": number, "name": "m",
                "expected_epoch": self.reference.epoch(), "steps": step["steps"]
            });
            file["checksum"] = json!(migration_checksum(&file));
            file.to_string()
        });
        let ours = self.db().migrate(&files[0]);
        let theirs = self.reference.migrate(&files[1], Limits::default());
        self.migrated(ours, theirs, true)
    }

    fn migrated(
        &mut self,
        ours: Result<bool, Error>,
        theirs: Result<bool, CatalogError>,
        is_file: bool,
    ) -> Answer<Json> {
        // The steps of a push are not the caller's, so its errors name none.
        let at = |step: Option<usize>| step.filter(|_| is_file);
        let expected = match &theirs {
            Ok(applied) => json!(applied),
            Err(e) => seen_schema_error(e.code.name(), at(e.step), e.count, &e.ids),
        };
        let seen = match &ours {
            Ok(applied) => json!(applied),
            Err(e) => seen_schema_error(e.code.name(), at(e.step), e.count, &e.ids),
        };
        agree(&seen, &expected)?;
        if theirs == Ok(true) {
            self.numbers[0] += u64::from(is_file);
            self.numbers[1] += 1;
        }
        Ok(match theirs {
            Ok(applied) => json!(applied),
            Err(error) => json!(["", error.code.name()]),
        })
    }

    fn push(&mut self, step: &Json) -> Answer<Json> {
        let document = step["schema"].to_string();
        let accept = step["accept"] == true;
        let ours = self.db().push(&document, accept);
        let desired = Catalog::from_schema_document(&document).expect("the history is valid");
        // The reference has no push. It gets the same steps as a file.
        let theirs = match self.changes(&desired) {
            Ok(changes) if changes.is_empty() => Ok(false),
            Ok(changes) => {
                let mut file =
                    migration_file(self.numbers[1], "m", self.reference.epoch(), &changes);
                for step in file["steps"].as_array_mut().into_iter().flatten() {
                    if accept {
                        step["accept_data_loss"] = json!(true);
                    }
                }
                file["checksum"] = json!(migration_checksum(&file));
                self.reference.migrate(&file.to_string(), Limits::default())
            }
            Err(error) => Err(error),
        };
        self.migrated(ours, theirs, false)
    }

    fn changes(&self, desired: &Catalog) -> Result<Vec<Change>, CatalogError> {
        self.reference.catalog().diff(desired)
    }

    fn now(&self) -> generate::Now<'_> {
        generate::Now {
            catalog: self.reference.catalog(),
            objects: dump_ref(&self.reference),
            queries: self.cursors.keys().copied().collect(),
            time: self.clock.load(Ordering::SeqCst),
        }
    }

    /// What must hold at the end of any history.
    fn finish(&self) -> Answer {
        self.sound()?;
        for (id, receipt) in &self.receipts {
            let found = self.db().receipt(id);
            let found = found.map_err(|error| ("answer", error.to_string()))?;
            let made = u64::from_str_radix(&id.replace('-', "")[..12], 16);
            let made = made.expect("made of hex digits");
            let gone = found.is_none() && made <= self.reference.receipt_floor().unwrap_or(0);
            if !gone && found.as_ref() != Some(receipt) {
                let detail = format!("request {id} had {receipt:?}\nand now {found:?}");
                return Err(("answer", detail));
            }
        }
        Ok(())
    }
}

/// Does something, and turns a panic into a difference.
fn guarded<T>(work: impl FnOnce() -> Answer<T>) -> Answer<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|cause| {
        let text = cause.downcast_ref::<String>().cloned();
        let text = text.or_else(|| cause.downcast_ref::<&str>().map(|text| (*text).to_owned()));
        Err(("panic", text.unwrap_or_default()))
    })
}

/// Runs a history from beginning to end.
///
/// # Errors
///
/// The first difference.
pub fn replay(history: &Json) -> Result<Tally, Difference> {
    let mut tally = Tally::new();
    let differ = |step: usize, kind: &str, (what, detail): (&str, String)| Difference {
        step,
        what: format!("{what} at `{kind}`"),
        detail,
    };
    let mut pair = guarded(|| Pair::new(&history["schema"]).map_err(|error| ("answer", error)))
        .map_err(|found| differ(0, "schema", found))?;
    let steps = history["steps"].as_array().expect("a history has steps");
    for (number, step) in steps.iter().enumerate() {
        let kind = &kind(step);
        let answer = guarded(|| pair.step(step)).map_err(|found| differ(number, kind, found))?;
        *tally
            .entry(format!("{kind} {}", name(&answer)))
            .or_default() += 1;
    }
    let end = steps.len().saturating_sub(1);
    guarded(|| pair.finish()).map_err(|found| differ(end, "end", found))?;
    Ok(tally)
}

/// Makes a history up from a seed while running it, because what comes next depends
/// on what is there. The history ends at the first difference.
pub fn explore(seed: u64, steps: usize) -> (Json, Result<Tally, Difference>) {
    let mut dice = generate::Dice::new(seed);
    let schema = generate::schema(&mut dice);
    let mut history = json!({"seed": seed, "schema": schema, "steps": []});
    let mut tally = Tally::new();
    let mut pair = match Pair::new(&history["schema"]) {
        Ok(pair) => pair,
        Err(error) => {
            let difference = Difference {
                step: 0,
                what: "answer at `schema`".to_owned(),
                detail: error,
            };
            return (history, Err(difference));
        }
    };
    let mut maker = generate::Maker::default();
    for number in 0..steps {
        let step = maker.step(&mut dice, &pair.now());
        let kind = kind(&step);
        let answer = guarded(|| pair.step(&step));
        history["steps"]
            .as_array_mut()
            .expect("made above")
            .push(step);
        match answer {
            Ok(answer) => {
                *tally
                    .entry(format!("{kind} {}", name(&answer)))
                    .or_default() += 1
            }
            Err((what, detail)) => {
                let what = format!("{what} at `{kind}`");
                return (
                    history,
                    Err(Difference {
                        step: number,
                        what,
                        detail,
                    }),
                );
            }
        }
    }
    let end = guarded(|| pair.finish()).map_err(|(what, detail)| Difference {
        step: steps.saturating_sub(1),
        what: format!("{what} at `end`"),
        detail,
    });
    (history, end.map(|()| tally))
}

/// A run over many histories.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// The first seed. Each history takes the next one.
    pub seed: u64,
    /// How many histories. `None` goes on until the time is over.
    pub histories: Option<u64>,
    /// How long no new history is started after.
    pub time: Duration,
    /// Steps in each.
    pub steps: usize,
    /// How many threads.
    pub jobs: u32,
}

/// What a run found.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Histories that ended well.
    pub histories: u64,
    /// What came of their steps.
    pub tally: Tally,
    /// The first history that did not, as it was made.
    pub failure: Option<(Json, Difference)>,
}

/// Runs histories until there are enough, the time is over, or one fails.
pub fn run(settings: Settings) -> Report {
    let report = Mutex::new(Report::default());
    let (next, stop) = (AtomicU64::new(0), AtomicBool::new(false));
    let until = Instant::now() + settings.time;
    std::thread::scope(|scope| {
        for _ in 0..settings.jobs {
            scope.spawn(|| {
                while !stop.load(Ordering::SeqCst) && Instant::now() < until {
                    let n = next.fetch_add(1, Ordering::SeqCst);
                    if settings.histories.is_some_and(|most| n >= most) {
                        break;
                    }
                    let (history, end) = explore(settings.seed + n, settings.steps);
                    let mut report = report.lock().expect("no thread panics with it");
                    match end {
                        Ok(tally) => {
                            report.histories += 1;
                            for (name, times) in tally {
                                *report.tally.entry(name).or_default() += times;
                            }
                        }
                        Err(difference) => {
                            stop.store(true, Ordering::SeqCst);
                            report.failure.get_or_insert((history, difference));
                        }
                    }
                }
            });
        }
    });
    report.into_inner().expect("no thread panics with it")
}

/// Writes a failure to a folder: the history, and the same for people.
///
/// # Errors
///
/// When the files cannot be written.
pub fn keep(folder: &Path, history: &Json, difference: &Difference) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let pretty = serde_json::to_string_pretty(history).expect("it is JSON");
    std::fs::write(folder.join("history.json"), pretty + "\n")?;
    std::fs::write(folder.join("history.txt"), show(history, difference))
}

/// A history as text.
pub fn show(history: &Json, difference: &Difference) -> String {
    let mut out = format!("schema: {}\n", history["schema"]);
    for (number, step) in history["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let mut rest = step.clone();
        let rest = rest.as_object_mut().expect("a step is an object");
        let kind = rest.remove("do");
        let mql = rest.remove("mql");
        let kind = kind.as_ref().and_then(Json::as_str).unwrap_or("?");
        out += &format!("\n{number}. {kind} {}\n", Json::Object(rest.clone()));
        if let Some(mql) = mql.as_ref().and_then(Json::as_str) {
            out += &format!("{mql}\n");
        }
    }
    out + &format!("\n{difference}\n")
}

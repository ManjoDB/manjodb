//! Write documents sent to the engine, as a client sends them: each with a request
//! ID, and with a memory of every answer.
//!
//! Request `n` follows from the seed alone. Some are refused and some change
//! nothing, so the number of a request is not the number of a commit.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use manjo_engine::{Clock, Database, Options, Parameters, Value};
use manjo_graph::layout::Key;
use manjo_graph::made;
use manjo_graph::store::{Read as _, Store as _};
use manjo_store_redb::Redb;

use crate::Dice;
use crate::workload::{Mode, State, Work};

const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {
    "Service": {"properties": {
      "name": {"kind": "string", "unique": true},
      "size": {"kind": "int", "index": true, "optional": true},
      "note": {"kind": "string", "optional": true}}},
    "Team": {}},
  "relationshipTypes": {
    "CALLS": {"endpoints": [{"from": "Service", "to": "Service"}],
      "properties": {"since": {"kind": "int"}}},
    "OWNED_BY": {"endpoints": [{"from": "Service", "to": "Team"}]}}}"#;

/// What a client that hears too early was told.
pub(crate) const EARLY: &str = "early";
/// Services younger than this many requests are not removed.
const YOUNG: u64 = 60;

/// How many requests long receipts are kept while they are pruned. The time of a
/// request is its number, in milliseconds.
const KEPT: u64 = 24;
/// The same for the log.
const LOG_KEPT: u64 = 36;

/// A stored key and its value.
type Entry = (Vec<u8>, Vec<u8>);

/// A database, and the clock that it reads.
#[derive(Debug)]
pub(crate) struct Timed {
    pub db: Database,
    clock: Arc<AtomicI64>,
    work: Work,
}

impl Timed {
    fn new(
        work: Work,
        open: impl FnOnce(Options) -> manjo_engine::Result<Database>,
    ) -> Result<Self, String> {
        let clock = Arc::new(AtomicI64::new(0));
        let now = Arc::clone(&clock);
        let mut options = Options {
            clock: Clock::new(move || now.load(Ordering::SeqCst)),
            // A slow disk must not decide what is refused.
            write_time: Duration::from_secs(600),
            ..Options::default()
        };
        if work == Work::Pruning {
            options.receipts_kept = Duration::from_millis(KEPT);
            options.log_kept = Duration::from_millis(LOG_KEPT);
        }
        let db = open(options).map_err(|error| error.to_string())?;
        let epoch = db.snapshot().map_err(|error| error.to_string())?;
        if epoch.catalog_epoch() == 0 {
            db.push(SCHEMA, false).map_err(|error| error.to_string())?;
        }
        Ok(Self { db, clock, work })
    }

    /// Opens the database in a folder, or makes it.
    pub fn open(folder: &Path, work: Work) -> Result<Self, String> {
        Self::new(work, |options| Database::open_with(folder, options))
    }

    /// The same, on a store that is open.
    pub fn on(store: Redb, work: Work) -> Result<Self, String> {
        Self::new(work, |options| Database::on(store, options))
    }

    fn memory(work: Work) -> Result<Self, String> {
        Self::on(Redb::in_memory().map_err(|error| error.to_string())?, work)
    }

    /// Sends request `n`. Returns what the client gets to see.
    fn send(&self, seed: u64, n: u64) -> Result<String, String> {
        self.clock.store(n as i64, Ordering::SeqCst);
        let (mql, parameters) = document(seed, n);
        match self.db.write_once(&request_id(n), &mql, &parameters) {
            Ok(receipt) => Ok(receipt.to_json().to_string()),
            Err(error) if error.code.name() == "requirement_failed" => Ok(error.to_string()),
            Err(error) => Err(format!("request {n}: {error}\n{mql}")),
        }
    }

    /// The receipt of request `n`, as the client saw it.
    fn receipt(&self, n: u64) -> Result<Option<String>, String> {
        let found = self.db.receipt(&request_id(n));
        let found = found.map_err(|error| format!("half-done: the receipt of {n}: {error}"))?;
        Ok(found.map(|receipt| receipt.to_json().to_string()))
    }

    /// The time until which receipts are gone, and the first commit still in the log.
    fn floors(&self) -> Result<[u64; 2], String> {
        let read = self.db.snapshot().map_err(|error| error.to_string())?;
        let receipts = read.receipt_floor().map_err(|error| error.to_string())?;
        let log = read.log_floor().map_err(|error| error.to_string())?;
        Ok([receipts, log])
    }

    /// Everything stored, but for what is random: the IDs of the database, and the
    /// commit that made the schema. Also without the floors, and the receipts and log
    /// entries below these.
    fn entries(&self, [receipts, log]: [u64; 2]) -> Result<Vec<Entry>, String> {
        let text = |error: manjo_graph::store::Error| error.to_string();
        let read = self.db.store().read().map_err(text)?;
        let mut entries = Vec::new();
        for entry in read.range(&[], None).map_err(text)? {
            let (key, value) = entry.map_err(text)?;
            let random = match Key::decode(key.as_ref()) {
                Ok(Key::Meta(name)) => {
                    let own = ["database_uuid", "timeline_id", "receipt_floor", "log_floor"];
                    own.contains(&name.as_str())
                }
                // The database made up the ID of the schema's.
                Ok(Key::Receipt(id)) => {
                    id[8..] != [0x80, 0, 0, 0, 0, 0, 0, 0] || made(&id) <= receipts
                }
                Ok(Key::Log(number)) => number == 1 || number < log,
                _ => false,
            };
            if !random {
                entries.push((key.as_ref().to_vec(), value.as_ref().to_vec()));
            }
        }
        Ok(entries)
    }
}

/// A UUIDv7 made at millisecond `n`, which is never 0.
fn request_id(n: u64) -> String {
    let hex = format!("{n:012x}");
    format!("{}-{}-7000-8000-000000000000", &hex[..8], &hex[8..])
}

/// What request `n` does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Fails, after it has changed something.
    Refused,
    /// Only looks.
    Nothing,
    /// Adds a service, and changes others.
    Few,
    /// The same, with enough objects to take a while.
    Many,
}

fn kind(seed: u64, n: u64) -> Kind {
    match Dice::new(seed, n).roll(12) {
        // The first ones make something to work on.
        _ if n <= 3 => Kind::Few,
        0 => Kind::Refused,
        1 => Kind::Nothing,
        2 => Kind::Many,
        _ => Kind::Few,
    }
}

/// Whether request `n` makes the service with its number. None of those fails.
fn adds(seed: u64, n: u64) -> bool {
    matches!(kind(seed, n), Kind::Few | Kind::Many)
}

fn document(seed: u64, n: u64) -> (String, Parameters) {
    let mut dice = Dice::new(seed ^ 0x6d71_6c00, n);
    let kind = kind(seed, n);
    let mut mql = String::from("write\n");
    let mut line = |line: String| {
        let _ = writeln!(mql, "  {line}");
    };
    let mut parameters = Parameters::new();
    // Up to four younger services, which are all there.
    let young = (n.saturating_sub(YOUNG - 10).max(1)..n).filter(|m| adds(seed, *m));
    let mut young: Vec<u64> = young.collect();
    let mut others = Vec::new();
    for _ in 0..1 + dice.roll(4) {
        if !young.is_empty() {
            let m = young.swap_remove(dice.roll(young.len() as u64) as usize);
            line(format!("node o{m}: Service by name = \"service-{m}\""));
            others.push(m);
        }
    }
    if kind == Kind::Nothing {
        let m = others[0];
        line(format!("show o{m}._id, o{m}.size, o{m}.note"));
        mql.push_str("end");
        return (mql, parameters);
    }

    line("add s: Service".to_owned());
    line("set s.name = $name".to_owned());
    parameters.insert(
        "name".to_owned(),
        Some(Value::String(format!("service-{n}"))),
    );
    for m in &others {
        line(format!("connect s through c{m}: CALLS to o{m}"));
        line(format!("set c{m}.since = {n}"));
        match dice.roll(5) {
            0 => line(format!("set o{m}.size = {}", dice.roll(20) as i64 - 10)),
            1 => {
                let note = "n".repeat(dice.roll(3000) as usize);
                line(format!("set o{m}.note = $note{m}"));
                parameters.insert(format!("note{m}"), Some(Value::String(note)));
            }
            2 => line(format!("clear o{m}.note, o{m}.size")),
            3 => line(format!("remove edge c{m}")),
            _ => {}
        }
    }
    if kind == Kind::Many {
        for i in 0..150 {
            line(format!("add t{i}: Team"));
            line(format!("connect s through w{i}: OWNED_BY to t{i}"));
        }
    }
    if n > YOUNG && adds(seed, n - YOUNG) {
        line(format!(
            "node old: Service by name = \"service-{}\"",
            n - YOUNG
        ));
        line("remove node old with edges".to_owned());
    }
    if kind == Kind::Refused {
        line("require s.size is present".to_owned());
    }
    line("show s._id, s.name, s.size".to_owned());
    mql.push_str("end");
    (mql, parameters)
}

/// Sends the requests after `from`, up to a number or for ever, and reports what
/// came of each. First it sends the last ones again, like a client that is not sure.
pub(crate) fn requests(
    timed: &Timed,
    seed: u64,
    mode: Mode,
    from: u64,
    until: Option<u64>,
    report: &mut dyn FnMut(u64, &str) -> Result<(), String>,
) -> Result<(), String> {
    for n in from.saturating_sub(2).max(1)..=from {
        // A refused one could succeed now, which is right and helps no test.
        if timed.receipt(n)?.is_some() {
            report(n, &timed.send(seed, n)?)?;
        }
    }
    let mut n = from;
    while until.is_none_or(|until| n < until) {
        n += 1;
        match mode {
            Mode::Early => {
                report(n, EARLY)?;
                timed.send(seed, n)?;
            }
            Mode::Split => return Err("the engine makes no split commits".to_owned()),
            Mode::Honest | Mode::Unflushed => report(n, &timed.send(seed, n)?)?,
        }
    }
    Ok(())
}

/// Checks a database after a kill against all that the client has seen, and against
/// one in memory that got the same requests. Returns the state it is in.
pub(crate) fn check(
    timed: &Timed,
    seed: u64,
    mut state: State,
    reported: u64,
) -> Result<State, String> {
    // Kept from check to check, because it takes long to make.
    let model = match state.model.take() {
        Some(model) => model,
        None => Arc::new(Timed::memory(timed.work)?),
    };
    // One request may have committed without a report.
    let last = reported + u64::from(timed.receipt(reported + 1)?.is_some());
    for n in state.commits + 1..=last {
        model.send(seed, n)?;
    }

    for n in 1.max(reported.saturating_sub(5))..=reported {
        if model.receipt(n)?.is_some() && timed.receipt(n)?.is_none() {
            return Err(format!(
                "lost: request {n} was reported, and has no receipt"
            ));
        }
    }
    let problems = timed.db.check().map_err(|error| error.to_string())?;
    if let Some(first) = problems.first() {
        return Err(format!("half-done: {} problems: {first}", problems.len()));
    }
    let floors = timed.floors()?;
    // The commit of the schema, and one for each request that added something and is
    // older than the log is kept.
    let old = (1..=last.saturating_sub(LOG_KEPT)).filter(|n| adds(seed, *n));
    let old = 1 + old.count() as u64;
    if floors[0] > last.saturating_sub(KEPT) || floors[1] > old + 1 {
        return Err(format!(
            "lost: after request {last} the floors are {floors:?}, and {old} commits are old"
        ));
    }
    // Otherwise the kills do not test what they are for.
    if timed.work == Work::Pruning && last > 4 * KEPT && (floors[0] == 0 || floors[1] == 1) {
        return Err(format!("nothing was pruned in {last} requests"));
    }
    for (&n, seen) in &state.seen {
        let found = timed.receipt(n)?;
        // An error has no receipt.
        let wanted = seen.starts_with('{').then_some(seen);
        // An old one may be gone, but not be another.
        let gone = found.is_none() && n <= floors[0];
        if seen != EARLY && !gone && found.as_ref() != wanted {
            return Err(format!(
                "request {n}: the client saw {seen}, and the database has {found:?}"
            ));
        }
    }
    // A crash can come after a write and before the commit that prunes.
    let other = model.floors()?;
    let floors = [0, 1].map(|n| floors[n].max(other[n]));
    let (found, wanted) = (timed.entries(floors)?, model.entries(floors)?);
    if found != wanted {
        let differ = found
            .iter()
            .zip(&wanted)
            .find(|(found, wanted)| found != wanted);
        let key = differ.map(|(found, _)| Key::decode(&found.0));
        return Err(format!(
            "half-done: after request {last} there are {} entries and not {}; the first that differs: {key:?}",
            found.len(),
            wanted.len()
        ));
    }
    state.commits = last;
    state.model = Some(model);
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same for the kills in the middle of pruning.
    #[test]
    fn every_second_or_third_write_prunes() {
        let timed = Timed::memory(Work::Pruning).unwrap();
        let mut floors = Vec::new();
        requests(&timed, 7, Mode::Honest, 0, Some(400), &mut |_, _| {
            floors.push(timed.floors()?);
            Ok(())
        })
        .unwrap();
        assert_eq!(floors[KEPT as usize - 1], [0, 1]);
        for floor in [0, 1] {
            let moved = floors.windows(2).filter(|w| w[0][floor] != w[1][floor]);
            let moved = moved.count();
            assert!(moved > 120, "floor {floor} moved {moved} times");
        }
        assert_eq!(timed.db.check().unwrap(), Vec::<String>::new());
    }

    /// Otherwise the kills would not test what they are for.
    #[test]
    fn requests_are_of_every_kind_and_do_what_they_should() {
        let timed = Timed::memory(Work::Mql).unwrap();
        let mut seen = Vec::new();
        let mut hear = |n, text: &str| {
            seen.push((n, text.to_owned()));
            Ok(())
        };
        requests(&timed, 7, Mode::Honest, 0, Some(400), &mut hear).unwrap();
        assert_eq!(seen.len(), 400);
        let mut commits = 1;
        let mut unchanged = 0;
        for (n, text) in &seen {
            let refused = kind(7, *n) == Kind::Refused;
            assert_eq!(timed.receipt(*n).unwrap().is_none(), refused, "{n}: {text}");
            commits += u64::from(adds(7, *n));
            unchanged += u32::from(kind(7, *n) == Kind::Nothing);
        }
        // One that changes nothing has a receipt, and no commit.
        assert!(unchanged > 10);
        let read = timed.db.snapshot().unwrap();
        assert_eq!(read.commit_seq().unwrap(), commits);
        // Most old ones go. One stays if the request that would remove it is refused.
        let services = read.nodes("Service").unwrap().count() as u64;
        assert!(services < commits / 2, "{services} of {commits}");
        assert_eq!(timed.db.check().unwrap(), Vec::<String>::new());
        // The time of a commit is the number of its request.
        assert_eq!(timed.db.commit_time(2).unwrap(), Some(1));
        // The last ones again: the same answers, and nothing new.
        let mut again = Vec::new();
        let mut hear = |n, text: &str| {
            again.push((n, text.to_owned()));
            Ok(())
        };
        requests(&timed, 7, Mode::Honest, 400, Some(400), &mut hear).unwrap();
        assert!(!again.is_empty() && again.iter().all(|found| seen.contains(found)));
        assert_eq!(timed.db.snapshot().unwrap().commit_seq().unwrap(), commits);
    }
}

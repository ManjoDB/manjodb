//! What small writes cost over time (M3 task T12, gates S9, S11, and S12).

use std::fmt::Write as _;
use std::hint::black_box;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use manjo_core::{Catalog, CatalogId, EdgeId, NodeId, Value};
use manjo_graph::layout::{
    Direction, EdgeRecord, Key, LogChange, LogEntry, NodeRecord, Properties, PropertyKey, Receipt,
    State,
};
use manjo_graph::store::{Store, Write};
use manjo_graph::{Graph, Request, sum};

use crate::measure::percentile;
use crate::place::{Dice, Job, Kind, Place, Result, graph, open, used, written};
use crate::shapes::{Make, SCHEMA, Shapes};

/// How long a long reader holds its snapshot.
const HOLD: Duration = Duration::from_secs(10);

/// A request with an ID that says nothing about the others, as clients make them.
fn request(dice: &mut Dice) -> Request {
    let halves = [(); 2].map(|()| dice.roll(u64::MAX).to_be_bytes());
    Request {
        id: *halves.concat().first_chunk().expect("there are 16 bytes"),
        fingerprint: [7; 32],
        principal: "service-account".to_owned(),
        time: 1_800_000_000_000,
    }
}

/// The body of a receipt: about what RFC-0004 §5.2 asks for.
fn body() -> Vec<u8> {
    vec![7; 100]
}

/// Types of the graph that `shapes` makes.
#[derive(Clone, Copy)]
struct Types {
    item: CatalogId,
    link: CatalogId,
    key: CatalogId,
    size: CatalogId,
}

impl Types {
    fn key(self) -> PropertyKey {
        PropertyKey::Declared(self.key)
    }

    fn size(self) -> PropertyKey {
        PropertyKey::Declared(self.size)
    }
}

fn types(catalog: &Catalog) -> Result<Types> {
    let item = catalog.node_type("Item").ok_or("no Item")?;
    Ok(Types {
        key: item.properties["key"].id,
        size: item.properties["size"].id,
        item: item.id,
        link: catalog.relationship_type("LINK").ok_or("no LINK")?.id,
    })
}

/// Commits one node with two edges, as gates S8 and S9 say.
fn commit<S: Store>(graph: &Graph<S>, types: Types, dice: &mut Dice, nodes: u64) -> Result<()> {
    let ends = [(); 2].map(|()| NodeId::new(1 + dice.roll(nodes)).expect("it is not 0"));
    // An item needs a key, which is unique, and a size.
    let request = request(dice);
    let n = u128::from_be_bytes(request.id);
    let item = Properties::from([
        (types.key(), Value::String(format!("new-{n:x}"))),
        (types.size(), Value::Int(1)),
    ]);
    graph.write(&request, |tx| {
        let node = tx.add_node(types.item, item)?;
        for end in ends {
            tx.add_edge(types.link, node, end, Properties::new())?;
        }
        Ok(body())
    })?;
    Ok(())
}

/// What receipts and the log add to a commit (S11). Four stores take turns.
pub fn overhead(kind: Kind, commits: usize) -> Result<String> {
    let mut lines = vec![format!(
        "{:<22}{:>10}{:>10}{:>10}{:>12}",
        "", "p50 µs", "p95 µs", "p99 µs", "KB written"
    )];
    let place = Place::new(None)?;
    let folders: Vec<_> = (0..4).map(|n| place.0.join(n.to_string())).collect();
    for folder in &folders {
        std::fs::create_dir_all(folder)?;
    }
    // Nested, because each open store has a type of its own.
    let results = with_all(kind, &folders, commits)?;
    let names = ["neither", "receipts", "log", "both"];
    for (name, (times, bytes)) in names.iter().zip(&results) {
        let at = |share| percentile(times, share) as f64 / 1e3;
        lines.push(format!(
            "{name:<22}{:>10.1}{:>10.1}{:>10.1}{:>12.1}",
            at(0.5),
            at(0.95),
            at(0.99),
            bytes / commits as f64 / 1e3
        ));
    }
    let mean = |place: usize| {
        let (times, _) = &results[place];
        times.iter().sum::<u64>() as f64 / times.len() as f64
    };
    lines.push(format!(
        "both add {:.0}% to the mean and {:.0}% to the median; S11 allows 25%",
        (mean(3) / mean(0) - 1.0) * 100.0,
        (percentile(&results[3].0, 0.5) as f64 / percentile(&results[0].0, 0.5) as f64 - 1.0)
            * 100.0,
    ));
    Ok(lines.join("\n"))
}

type Cost = (Vec<u64>, f64);

fn with_all(kind: Kind, folders: &[std::path::PathBuf], commits: usize) -> Result<Vec<Cost>> {
    struct First<'a>(Kind, &'a [std::path::PathBuf], usize);
    struct Second<'a, A>(&'a [std::path::PathBuf], usize, A, Kind);
    struct Third<A, B>(usize, A, B, Kind, std::path::PathBuf);
    struct Fourth<A, B, C>(usize, A, B, C);
    impl Job for First<'_> {
        type Output = Vec<Cost>;
        fn run<S: Store>(self, store: S) -> Result<Vec<Cost>> {
            open(self.0, &self.1[1], Second(self.1, self.2, store, self.0))
        }
    }
    impl<A: Store> Job for Second<'_, A> {
        type Output = Vec<Cost>;
        fn run<S: Store>(self, store: S) -> Result<Vec<Cost>> {
            let last = self.0[3].clone();
            open(
                self.3,
                &self.0[2],
                Third(self.1, self.2, store, self.3, last),
            )
        }
    }
    impl<A: Store, B: Store> Job for Third<A, B> {
        type Output = Vec<Cost>;
        fn run<S: Store>(self, store: S) -> Result<Vec<Cost>> {
            open(self.3, &self.4, Fourth(self.0, self.1, self.2, store))
        }
    }
    impl<A: Store, B: Store, C: Store> Job for Fourth<A, B, C> {
        type Output = Vec<Cost>;
        fn run<D: Store>(self, store: D) -> Result<Vec<Cost>> {
            let mut sides: Vec<Box<dyn Side>> = vec![
                Box::new(Kept::new(self.1, NODES, false, false)?),
                Box::new(Kept::new(self.2, NODES, true, false)?),
                Box::new(Kept::new(self.3, NODES, false, true)?),
                Box::new(Kept::new(store, NODES, true, true)?),
            ];
            let mut costs: Vec<Cost> = vec![(Vec::new(), 0.0); 4];
            for round in 0..self.0 + self.0 / 10 {
                for (side, cost) in sides.iter_mut().zip(&mut costs) {
                    let before = written();
                    let began = Instant::now();
                    side.commit()?;
                    // The first tenth warms up.
                    if round >= self.0 / 10 {
                        cost.0.push(u64::try_from(began.elapsed().as_nanos())?);
                        cost.1 += written() - before;
                    }
                }
            }
            costs.iter_mut().for_each(|cost| cost.0.sort_unstable());
            Ok(costs)
        }
    }
    open(kind, &folders[0], First(kind, folders, commits))
}

trait Side {
    fn commit(&mut self) -> Result<()>;
}

/// A graph that keeps receipts, or the log, or both.
struct Kept<S> {
    graph: Graph<S>,
    types: Types,
    dice: Dice,
    nodes: u64,
}

/// Nodes in each graph to begin with.
const NODES: u64 = 20_000;

impl<S: Store> Kept<S> {
    fn new(store: S, nodes: u64, receipts: bool, log: bool) -> Result<Self> {
        let make = Make {
            catalog: Catalog::from_schema_document(SCHEMA)?,
            shapes: Shapes::new(100),
            nodes,
        };
        let graph = graph(store, &make.catalog)?;
        let graph = graph.keeping(receipts, log);
        make.fill(&graph)?;
        Ok(Self {
            graph,
            types: types(&make.catalog)?,
            dice: Dice(9),
            nodes,
        })
    }
}

impl<S: Store> Side for Kept<S> {
    fn commit(&mut self) -> Result<()> {
        commit(&self.graph, self.types, &mut self.dice, self.nodes)
    }
}

/// Stores the receipts and log entries of this many small writes, many at a time,
/// and says how much of the disk they take (S11).
pub fn day(kind: Kind, writes: u64) -> Result<String> {
    struct Day(u64);
    impl Job for Day {
        type Output = f64;
        fn run<S: Store>(self, store: S) -> Result<f64> {
            let began = Instant::now();
            let mut dice = Dice(3);
            let mut number = 0;
            while number < self.0 {
                store.write(|write| {
                    for _ in 0..2000.min(self.0 - number) {
                        number += 1;
                        keep(write, number, &request(&mut dice))?;
                    }
                    Ok::<_, manjo_graph::store::Error>(())
                })?;
            }
            Ok(began.elapsed().as_secs_f64())
        }
    }
    let place = Place::new(None)?;
    let seconds = open(kind, &place.0, Day(writes))?;
    let file = place.file(kind).ok_or("this store has no file")?;
    let bytes = used(&file)?;
    Ok(format!(
        "{writes} receipts and log entries take {:.2} GiB, {:.0} bytes each; S11 allows 20 GiB \
         for 8640000 ({seconds:.0} s)",
        bytes / f64::from(1 << 30),
        bytes / writes as f64
    ))
}

/// What one small write leaves besides the graph itself.
fn keep(write: &mut impl Write, number: u64, request: &Request) -> manjo_graph::store::Result {
    let id = |raw| NodeId::new(raw).expect("it is not 0");
    let edge = |raw| EdgeId::new(raw).expect("it is not 0");
    let type_id = CatalogId::new(1).expect("it is not 0");
    let node = NodeRecord {
        type_id,
        properties: Properties::new(),
    };
    let link = EdgeRecord {
        type_id,
        from: id(number),
        to: id(1),
        properties: Properties::new(),
    };
    let change = |key, value| LogChange {
        key,
        value: Some(value),
    };
    let entry = LogEntry {
        request: request.id,
        principal: request.principal.clone(),
        time: request.time,
        catalog_epoch: 1,
        changes: vec![
            change(Key::Node(id(number)), node.encode()),
            change(Key::Edge(edge(2 * number - 1)), link.encode()),
            change(Key::Edge(edge(2 * number)), link.encode()),
        ],
    };
    let receipt = Receipt {
        state: State::Committed,
        fingerprint: request.fingerprint,
        principal: request.principal.clone(),
        commit_seq: number,
        time: request.time,
        body: body(),
    };
    for (key, value) in [
        (Key::Receipt(request.id), receipt.encode()),
        (Key::Log(number), entry.encode()),
    ] {
        let key = key.encode();
        write.put(&key, &sum::seal(&key, &value))?;
    }
    Ok(())
}

/// How to write steadily.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    pub seconds: u64,
    /// Writes that come in each second, whether or not the last one is done.
    pub rate: u64,
    /// Whether someone reads all the time, 10 seconds from each snapshot.
    pub reader: bool,
}

/// Writes at a steady rate to a graph that `shapes` made (S9 and S12).
pub fn run(kind: Kind, folder: &Path, pace: Pace) -> Result<String> {
    let place = Place::existing(folder);
    let file = place.file(kind).ok_or("this store has no file")?;
    let job = Steady {
        catalog: place.catalog()?,
        pace,
        file: &file,
    };
    open(kind, folder, job)
}

struct Steady<'a> {
    catalog: Catalog,
    pace: Pace,
    file: &'a Path,
}

impl Job for Steady<'_> {
    type Output = String;

    fn run<S: Store>(self, store: S) -> Result<String> {
        let types = types(&self.catalog)?;
        let graph = graph(store, &self.catalog)?;
        let nodes = graph.read()?.highest_node()?;
        let (stop, snapshots) = (AtomicBool::new(false), AtomicU64::new(0));
        let start = used(self.file)?;
        let mut report = format!(
            "{:>8}{:>14}{:>12}{:>10}{:>10}{:>10}{:>10}",
            "minute", "least queued", "most queued", "p50 ms", "p99 ms", "max ms", "file MB"
        );
        writeln!(report, "\n{:>8}{:>66.1}", "start", start / 1e6)?;
        let mut queues = Vec::new();
        std::thread::scope(|scope| -> Result<()> {
            if self.pace.reader {
                scope.spawn(|| read(&graph, types, nodes, &stop, &snapshots));
            }
            let total = self.pace.seconds * self.pace.rate;
            let done = self.write(&graph, types, nodes, total, &mut report, &mut queues);
            stop.store(true, Ordering::SeqCst);
            done
        })?;
        writeln!(
            report,
            "the queue emptied in {} of {} parts of the run, and held {} at the end (S9: it must \
             not grow); {} long snapshots",
            queues.iter().filter(|least| **least == 0).count(),
            queues.len(),
            queues.last().copied().unwrap_or(0),
            snapshots.into_inner()
        )?;
        let end = used(self.file)?;
        write!(
            report,
            "the file grew from {:.1} to {:.1} MB",
            start / 1e6,
            end / 1e6
        )?;
        Ok(report)
    }
}

impl Steady<'_> {
    fn write<S: Store>(
        &self,
        graph: &Graph<S>,
        types: Types,
        nodes: u64,
        total: u64,
        report: &mut String,
        queues: &mut Vec<u64>,
    ) -> Result<()> {
        let mut dice = Dice(u64::from(std::process::id()));
        let gap = Duration::from_secs(1) / u32::try_from(self.pace.rate)?;
        let began = Instant::now();
        let mut times = Vec::new();
        // A stall of the disk makes the queue long for a moment. Only if it never
        // empties again is it growing.
        let (mut least, mut most) = (u64::MAX, 0);
        // One line a minute, or ten for a short run.
        let lines = (self.pace.seconds / 60).max(10);
        for number in 0..total {
            let due = gap * u32::try_from(number)?;
            std::thread::sleep(due.saturating_sub(began.elapsed()));
            let waiting = (began.elapsed().saturating_sub(due)).as_nanos() / gap.as_nanos();
            let waiting = u64::try_from(waiting)?;
            (least, most) = (least.min(waiting), most.max(waiting));
            commit(graph, types, &mut dice, nodes)?;
            // From when it came in, not from when its turn came.
            times.push(u64::try_from((began.elapsed() - due).as_nanos())?);
            if (number + 1).is_multiple_of(total.div_ceil(lines)) || number + 1 == total {
                times.sort_unstable();
                let ms = |share| percentile(&times, share) as f64 / 1e6;
                writeln!(
                    report,
                    "{:>8.1}{least:>14}{most:>12}{:>10.2}{:>10.2}{:>10.2}{:>10.1}",
                    began.elapsed().as_secs_f64() / 60.0,
                    ms(0.5),
                    ms(0.99),
                    ms(1.0),
                    used(self.file)? / 1e6
                )?;
                queues.push(least);
                times.clear();
                (least, most) = (u64::MAX, 0);
            }
        }
        Ok(())
    }
}

/// Reads from one snapshot for 10 seconds, and then from the next, without a gap.
fn read<S: Store>(
    graph: &Graph<S>,
    types: Types,
    nodes: u64,
    stop: &AtomicBool,
    snapshots: &AtomicU64,
) {
    let mut dice = Dice(5);
    while !stop.load(Ordering::SeqCst) {
        let began = Instant::now();
        let read = graph.read().expect("a snapshot opens");
        while began.elapsed() < HOLD && !stop.load(Ordering::SeqCst) {
            let node = NodeId::new(1 + dice.roll(nodes)).expect("it is not 0");
            let list = read.neighbors(node, Direction::Out, types.link);
            black_box(list.expect("the list is read").count());
            // Holding it is what matters. A busy loop would take a core as well.
            std::thread::sleep(Duration::from_millis(1));
        }
        snapshots.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_run_reports_the_queue_and_the_file() {
        let folder = std::env::temp_dir().join(format!("manjo-steady-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        crate::shapes::run(Kind::Redb, &folder, 1500, 100).unwrap();
        let pace = Pace {
            seconds: 1,
            rate: 50,
            reader: true,
        };
        let said = run(Kind::Redb, &folder, pace).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        // The heading, the start, ten lines, and the end.
        assert_eq!(said.lines().count(), 14, "{said}");
        assert!(said.contains("1 long snapshots"), "{said}");
        assert!(said.contains("emptied in"), "{said}");
    }

    #[test]
    fn a_queue_that_grows_is_seen_to_grow() {
        let folder = std::env::temp_dir().join(format!("manjo-queue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        crate::shapes::run(Kind::Redb, &folder, 1500, 100).unwrap();
        // More than any disk can flush one by one.
        let pace = Pace {
            seconds: 1,
            rate: 100_000,
            reader: false,
        };
        let catalog = Place::existing(&folder).catalog().unwrap();
        let job = Steady {
            catalog,
            pace,
            file: &folder.join("data.redb"),
        };
        let queues = open(Kind::Redb, &folder, Queues(job, 400)).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(
            queues.is_sorted() && queues.last() > Some(&100),
            "{queues:?}"
        );
    }

    /// Only the queues of the first writes, so that it ends soon.
    struct Queues<'a>(Steady<'a>, u64);

    impl Job for Queues<'_> {
        type Output = Vec<u64>;

        fn run<S: Store>(self, store: S) -> Result<Vec<u64>> {
            let types = types(&self.0.catalog)?;
            let graph = graph(store, &self.0.catalog)?;
            let mut queues = Vec::new();
            let mut report = String::new();
            self.0
                .write(&graph, types, 1500, self.1, &mut report, &mut queues)?;
            Ok(queues)
        }
    }

    #[test]
    fn receipts_and_the_log_are_kept_only_if_asked() {
        let kept = |receipts, log| {
            let store = manjo_graph::store::Memory::default();
            let mut kept = Kept::new(store, 1500, receipts, log).unwrap();
            let before = kept.graph.read().unwrap().commit_seq().unwrap();
            kept.commit().unwrap();
            let read = kept.graph.read().unwrap();
            assert_eq!(read.commit_seq().unwrap(), before + 1);
            let mut dice = Dice(9);
            let [_, _] = [(); 2].map(|()| dice.roll(1500));
            let id = request(&mut dice).id;
            let receipt = read.receipt(&id).unwrap().is_some();
            (receipt, read.log(before + 1).unwrap().is_some())
        };
        for keeps in [(true, true), (true, false), (false, true), (false, false)] {
            assert_eq!(kept(keeps.0, keeps.1), keeps);
        }
    }
}

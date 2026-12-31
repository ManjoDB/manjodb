//! Measures one store: what gates S2 to S8 ask about (RFC-0006 §3).
//!
//! Every round runs the same operations, and the first round only warms the
//! cache. The table shows the middle round, and how far the rounds lie apart.

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::hint::black_box;
use std::io::{Seek, SeekFrom, Write as _};
use std::path::Path;
use std::time::Instant;

use manjo_core::{Catalog, CatalogId, NodeId, Value};
use manjo_graph::layout::{Direction, PropertyKey};
use manjo_graph::store::{Read, Store};
use manjo_graph::{Graph, Request, Snapshot};
use serde_json::{Value as Json, json};

use crate::place::{Dice, Job, Kind, Place, Result, graph, open, required};
use crate::shapes::Shapes;

/// What to run.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub rounds: usize,
    pub seed: u64,
    /// Divides the number of operations. More than 1 is for tests.
    pub fewer: usize,
}

/// The times of one operation, in nanoseconds.
#[derive(Debug)]
pub(crate) struct Series {
    pub name: String,
    /// What each time is divided by, such as the edges of a hub.
    pub per: u64,
    /// One sorted list for each round.
    pub rounds: Vec<Vec<u64>>,
}

/// The time that this share of the sorted times does not exceed.
pub(crate) fn percentile(sorted: &[u64], share: f64) -> u64 {
    let rank = (share * sorted.len() as f64).ceil() as usize;
    sorted.get(rank.max(1) - 1).copied().unwrap_or(0)
}

/// The middle of the rounds, and the highest divided by the lowest.
fn middle(rounds: &[Vec<u64>], share: f64) -> (u64, f64) {
    let mut all: Vec<u64> = rounds.iter().map(|r| percentile(r, share)).collect();
    all.sort_unstable();
    let (low, high) = (all[0], all[all.len() - 1]);
    (all[(all.len() - 1) / 2], high as f64 / low.max(1) as f64)
}

impl Series {
    fn at(&self, share: f64) -> f64 {
        middle(&self.rounds, share).0 as f64 / self.per as f64
    }

    pub fn to_json(&self) -> Json {
        let round = |times: &Vec<u64>| {
            let at = |share| percentile(times, share);
            json!({"p50": at(0.5), "p95": at(0.95), "p99": at(0.99), "highest": at(1.0)})
        };
        json!({
            "name": self.name,
            "divided_by": self.per,
            "samples": self.rounds[0].len(),
            "rounds_ns": self.rounds.iter().map(round).collect::<Vec<_>>(),
        })
    }
}

/// Measures the store in a folder. Returns a table, and the results as JSON.
pub fn run(kind: Kind, folder: &Path, settings: Settings) -> Result<(String, Json)> {
    let place = Place::existing(folder);
    let shapes = match std::fs::read_to_string(folder.join("shapes.json")) {
        Ok(text) => Shapes::from_json(&serde_json::from_str(&text)?),
        Err(_) => None,
    };
    let job = Measure {
        catalog: place.catalog()?,
        shapes,
        settings,
        folder,
    };
    let series = open(kind, folder, job)?;
    let size = place.file(kind).map(std::fs::metadata).transpose()?;
    let results = json!({
        "store": kind.name(),
        "seed": settings.seed,
        "file_bytes": size.map(|file| file.len()),
        "machine": machine(),
        "versions": versions(),
        "series": series.iter().map(Series::to_json).collect::<Vec<_>>(),
    });
    Ok((table(&series), results))
}

pub(crate) struct Measure<'a> {
    pub catalog: Catalog,
    pub shapes: Option<Shapes>,
    pub settings: Settings,
    /// Where the flushes of a plain file are timed.
    pub folder: &'a Path,
}

/// What the operations work on, chosen before anything is timed.
struct Plan {
    /// Values of unique properties.
    keys: Vec<(CatalogId, Value)>,
    /// Lists of 1 to 100 neighbors.
    hops: Vec<(NodeId, Direction, CatalogId)>,
    /// Where traversals start.
    starts: Vec<NodeId>,
}

impl Job for Measure<'_> {
    type Output = Vec<Series>;

    fn run<S: Store>(self, store: S) -> Result<Vec<Series>> {
        let graph = graph(store, &self.catalog)?;
        let plan = self.plan(&graph.read()?)?;
        let mut all: Vec<Series> = Vec::new();
        for round in 0..=self.settings.rounds {
            let mut results = self.reads(&graph.read()?, &plan)?;
            results.extend(self.writes(&graph, &plan, round)?);
            if round == 0 {
                continue;
            }
            for (place, (name, per, mut times)) in results.into_iter().enumerate() {
                times.sort_unstable();
                if all.len() <= place {
                    let rounds = Vec::new();
                    all.push(Series { name, per, rounds });
                }
                all[place].rounds.push(times);
            }
        }
        Ok(all)
    }
}

type Times = (String, u64, Vec<u64>);

/// Times each operation by itself.
fn time<T>(
    name: impl Into<String>,
    per: u64,
    over: impl IntoIterator<Item = T>,
    mut operation: impl FnMut(T) -> Result<()>,
) -> Result<Times> {
    let mut times = Vec::new();
    for item in over {
        let began = Instant::now();
        operation(item)?;
        times.push(u64::try_from(began.elapsed().as_nanos())?);
    }
    Ok((name.into(), per, times))
}

impl Measure<'_> {
    fn count(&self, usual: usize) -> usize {
        (usual / self.settings.fewer).max(3)
    }

    fn edge_types(&self) -> Vec<CatalogId> {
        self.catalog
            .relationship_types()
            .map(|(_, t)| t.id)
            .collect()
    }

    fn plan<R: Read>(&self, read: &Snapshot<R>) -> Result<Plan> {
        let mut dice = Dice(self.settings.seed);
        let types = self.edge_types();
        let highest = read.highest_node()?;
        let (want_keys, want_hops) = (self.count(20_000), self.count(5_000));
        let mut plan = Plan {
            keys: Vec::new(),
            hops: Vec::new(),
            starts: Vec::new(),
        };
        for _ in 0..want_keys * 50 {
            if plan.keys.len() >= want_keys && plan.hops.len() >= want_hops {
                break;
            }
            let Some(id) = NodeId::new(1 + dice.roll(highest)) else {
                continue;
            };
            let Some(record) = read.node(id)? else {
                continue;
            };
            plan.starts.push(id);
            let node_type = self
                .catalog
                .node_types()
                .find(|(_, t)| t.id == record.type_id);
            let (_, node_type) = node_type.ok_or("a node of an unknown type")?;
            let mut unique = node_type.properties.values().filter(|p| p.unique);
            let key = unique.find_map(|property| {
                let value = record.properties.get(&PropertyKey::Declared(property.id))?;
                Some((property.id, value.clone()))
            });
            if plan.keys.len() < want_keys {
                plan.keys.extend(key);
            }
            let direction = Direction::BOTH[dice.roll(2) as usize];
            let edge_type = types[dice.roll(types.len() as u64) as usize];
            let edges = read.neighbors(id, direction, edge_type)?.take(101).count();
            if plan.hops.len() < want_hops && (1..=100).contains(&edges) {
                plan.hops.push((id, direction, edge_type));
            }
        }
        match plan.hops.is_empty() {
            true => Err("the graph has no node to start from".into()),
            false => Ok(plan),
        }
    }

    fn reads<R: Read>(&self, read: &Snapshot<R>, plan: &Plan) -> Result<Vec<Times>> {
        let types = self.edge_types();
        let mut all = Vec::new();
        if !plan.keys.is_empty() {
            all.push(time("lookup", 1, &plan.keys, |(property, value)| {
                let id = read.find(*property, value)?.ok_or("a key is gone")?;
                black_box(read.node(id)?.ok_or("a node is gone")?);
                Ok(())
            })?);
        }
        all.push(time("hop", 1, &plan.hops, |(id, direction, edge_type)| {
            for entry in read.neighbors(*id, *direction, *edge_type)? {
                black_box(read.node(entry?.1)?);
            }
            Ok(())
        })?);
        for (edges, times) in [(10_000, 500), (100_000, 300)] {
            let edges = edges / self.settings.fewer;
            let starts = plan
                .starts
                .iter()
                .cycle()
                .step_by(7)
                .take(self.count(times));
            let name = format!("traverse {edges}");
            all.push(time(name, 1, starts, |start| {
                traverse(read, &types, *start, edges)
            })?);
        }
        if let Some(shapes) = &self.shapes {
            let link = self.catalog.relationship_type("LINK").ok_or("no LINK")?.id;
            let list = |node: u64| -> Result<()> {
                let node = NodeId::new(node).ok_or("no node 0")?;
                for entry in read.neighbors(node, Direction::Out, link)? {
                    black_box(entry?);
                }
                Ok(())
            };
            for (edges, node) in &shapes.hubs {
                // About as many edges for each size, so that each takes as long.
                let times = (20_000_000 / edges).clamp(300, 5000) as usize;
                let nodes = std::iter::repeat_n(*node, self.count(times));
                all.push(time(format!("hub {edges}"), *edges, nodes, list)?);
            }
            for (edges, node) in &shapes.mixed {
                let nodes = std::iter::repeat_n(*node, self.count(5000));
                all.push(time(format!("among {edges} others"), 1, nodes, list)?);
            }
        }
        Ok(all)
    }

    /// Commits one node with two edges at a time. After each, one block of a plain
    /// file is written and flushed, to compare with. They take turns, so that both
    /// see the same disk, whatever else it is doing.
    fn writes<S: Store>(&self, graph: &Graph<S>, plan: &Plan, round: usize) -> Result<Vec<Times>> {
        let read = graph.read()?;
        let mut dice = Dice(self.settings.seed ^ 0x5eed);
        // Any type that may point at the type of a node there is.
        let edge_types: Vec<_> = self.catalog.relationship_types().collect();
        let (mut writes, mut misses) = (Vec::new(), 0);
        while writes.len() < self.count(2000) {
            let to = plan.starts[dice.roll(plan.starts.len() as u64) as usize];
            let target = read.node(to)?.ok_or("a node is gone")?.type_id;
            let fitting = edge_types.iter().find_map(|(_, edge_type)| {
                let mut ends = edge_type.endpoints();
                let (from, _) = ends.find(|(_, end)| *end == target)?;
                Some((edge_type.id, from))
            });
            if let Some((edge_type, from)) = fitting {
                writes.push((edge_type, from, to));
                misses = 0;
            } else {
                misses += 1;
                if misses > 100_000 {
                    return Err("no relationship type points at these nodes".into());
                }
            }
        }
        drop(read);

        let path = self.folder.join("flush-test");
        let mut file = File::create(&path)?;
        file.write_all(&[0; 4096])?;
        file.sync_all()?;
        // No two requests may have one ID, across rounds and runs.
        let run = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
        let run = run.as_nanos() ^ (round as u128);
        let (mut commits, mut flushes) = (Vec::new(), Vec::new());
        for ((edge_type, from, to), number) in writes.iter().zip(0_u128..) {
            let request = Request {
                id: (run.wrapping_mul(1 << 32) + number).to_be_bytes(),
                fingerprint: [0; 32],
                principal: "lab".to_owned(),
                time: 0,
            };
            let n = u64::try_from(run % (1 << 40))? + u64::try_from(number)?;
            let of_node = required(&self.catalog, *from, n);
            let of_edge = required(&self.catalog, *edge_type, n);
            let began = Instant::now();
            graph.write(&request, |tx| {
                let node = tx.add_node(*from, of_node)?;
                for _ in 0..2 {
                    tx.add_edge(*edge_type, node, *to, of_edge.clone())?;
                }
                Ok(Vec::new())
            })?;
            commits.push(u64::try_from(began.elapsed().as_nanos())?);

            let began = Instant::now();
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&[1; 4096])?;
            file.sync_data()?;
            flushes.push(u64::try_from(began.elapsed().as_nanos())?);
        }
        drop(file);
        std::fs::remove_file(path)?;
        Ok(vec![
            ("write".to_owned(), 1, commits),
            ("flush".to_owned(), 1, flushes),
        ])
    }
}

/// Follows edges of every type both ways, nearest nodes first, and reads each
/// node it comes to, until it has examined this many edges.
fn traverse<R: Read>(
    read: &Snapshot<R>,
    types: &[CatalogId],
    start: NodeId,
    edges: usize,
) -> Result<()> {
    let mut seen = HashSet::from([start]);
    let mut next = VecDeque::from([start]);
    let mut examined = 0;
    while let Some(node) = next.pop_front() {
        black_box(read.node(node)?);
        for direction in Direction::BOTH {
            for edge_type in types {
                for entry in read.neighbors(node, direction, *edge_type)? {
                    let (_, other) = entry?;
                    if seen.insert(other) {
                        next.push_back(other);
                    }
                    examined += 1;
                    if examined == edges {
                        return Ok(());
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn table(series: &[Series]) -> String {
    let find = |name: &str| series.iter().find(|s| s.name == name);
    let mut lines = vec![format!(
        "{:<22}{:>8}{:>11}{:>11}{:>11}  {:<14}{}",
        "", "samples", "p50 µs", "p95 µs", "p99 µs", "rounds apart", "gate"
    )];
    for one in series {
        let p99 = one.at(0.99) / 1e6;
        let limit = |id: &str, ms: f64| {
            let passes = if p99 <= ms { "passes" } else { "FAILS" };
            format!("{id}: at most {ms} ms, {passes}")
        };
        let ratio = |id: &str, base: Option<&Series>, share: f64, most: f64| {
            let Some(base) = base else {
                return String::new();
            };
            let times = one.at(share) / base.at(share);
            let passes = if times <= most { "passes" } else { "FAILS" };
            format!("{id}: {times:.2} times, at most {most}, {passes}")
        };
        let gate = match one.name.as_str() {
            "lookup" => limit("S2", 5.0),
            "hop" => limit("S3", 10.0),
            "traverse 10000" => limit("S4", 100.0),
            "traverse 100000" => limit("S5", 1000.0),
            "hub 100000" => ratio("S6", find("hub 100"), 0.5, 2.0),
            "among 100000 others" => ratio("S7", find("among 100 others"), 0.5, 1.5),
            "write" => ratio("S8", find("flush"), 0.99, 3.0),
            _ => String::new(),
        };
        let per = if one.per > 1 { " / edge" } else { "" };
        let apart = |share| middle(&one.rounds, share).1;
        lines.push(format!(
            "{:<22}{:>8}{:>11.2}{:>11.2}{:>11.2}  {:<14}{gate}",
            format!("{}{per}", one.name),
            one.rounds[0].len(),
            one.at(0.5) / 1e3,
            one.at(0.95) / 1e3,
            one.at(0.99) / 1e3,
            format!("{:.2} / {:.2}", apart(0.5), apart(0.99)),
        ));
    }
    lines.join("\n")
}

/// Sets the results of two runs side by side: the second divided by the first.
pub fn compare(first: &Json, second: &Json) -> Result<String> {
    let series = |json: &Json| json["series"].as_array().cloned().ok_or("not a result");
    let at = |one: &Json, share: &str| -> Result<f64> {
        let rounds = one["rounds_ns"].as_array().ok_or("no rounds")?;
        let mut all: Vec<u64> = rounds.iter().filter_map(|r| r[share].as_u64()).collect();
        all.sort_unstable();
        let place = all.len().checked_sub(1).ok_or("no rounds")? / 2;
        Ok(all[place].max(1) as f64 / one["divided_by"].as_u64().unwrap_or(1) as f64)
    };
    let shares = ["p50", "p95", "p99"];
    let mut lines = vec![format!("{:<22}{:>8}{:>8}{:>8}", "", "p50", "p95", "p99")];
    let mut furthest = [1.0_f64; 3];
    let others = series(second)?;
    for one in series(first)? {
        let Some(other) = others.iter().find(|other| other["name"] == one["name"]) else {
            continue;
        };
        let mut line = format!("{:<22}", one["name"].as_str().unwrap_or(""));
        for (share, furthest) in shares.iter().zip(&mut furthest) {
            let times = at(other, share)? / at(&one, share)?;
            *furthest = furthest.max(times).max(1.0 / times);
            line += &format!("{times:>8.2}");
        }
        lines.push(line);
    }
    let [p50, p95, p99] = furthest;
    lines.push(format!(
        "{:<22}{p50:>8.2}{p95:>8.2}{p99:>8.2}",
        "furthest apart"
    ));
    Ok(lines.join("\n"))
}

/// What is known about this machine. Nothing that names it or its owner.
pub(crate) fn machine() -> Json {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let line = |text: &str, start: &str| {
        let mut lines = text.lines();
        let found = lines.find_map(|line| line.strip_prefix(start));
        found.map(|rest| rest.trim_matches([' ', '\t', ':']).to_owned())
    };
    json!({
        "system": std::env::consts::OS,
        "kernel": line(&read("/proc/version"), "Linux version ")
            .and_then(|text| text.split(' ').next().map(str::to_owned)),
        "processor": line(&read("/proc/cpuinfo"), "model name")
            .or_else(|| std::env::var("PROCESSOR_IDENTIFIER").ok()),
        "threads": std::thread::available_parallelism().map(usize::from).ok(),
        "memory": line(&read("/proc/meminfo"), "MemTotal:"),
        "debug_build": cfg!(debug_assertions),
    })
}

pub(crate) fn versions() -> Json {
    let lock = include_str!("../../../Cargo.lock");
    let version = |name: &str| {
        let after = lock
            .split(&format!("name = \"{name}\"\nversion = \""))
            .nth(1)?;
        after.split('"').next()
    };
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output();
    let commit = commit.ok().filter(|done| done.status.success());
    json!({
        "redb": version("redb"),
        "manjodb": commit.map(|done| String::from_utf8_lossy(&done.stdout).trim().to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use manjo_graph::layout::Properties;

    use super::*;

    #[test]
    fn percentiles_are_times_that_were_measured() {
        let times: Vec<u64> = (1..=200).collect();
        let at = |share| percentile(&times, share);
        assert_eq!((at(0.5), at(0.95), at(0.99), at(1.0)), (100, 190, 198, 200));
        assert_eq!(percentile(&[7], 0.5), 7);
    }

    #[test]
    fn runs_are_compared_by_their_middle_rounds() {
        let run = |times: [u64; 3], per: u64| {
            let rounds = times.map(|t| json!({"p50": t, "p95": t, "p99": t}));
            json!({"series": [{"name": "a", "divided_by": per, "rounds_ns": rounds}]})
        };
        let said = compare(&run([10, 90, 20], 1), &run([100, 5, 50], 10)).unwrap();
        // 5 against 20: the second takes a quarter of the time.
        assert!(said.contains("a                         0.25"), "{said}");
        assert!(said.ends_with("4.00    4.00    4.00"), "{said}");
        assert!(compare(&json!({}), &json!({})).is_err());
    }

    #[test]
    fn the_middle_round_counts() {
        let rounds = [vec![30], vec![10], vec![20]];
        assert_eq!(middle(&rounds, 0.5), (20, 3.0));
    }

    #[test]
    fn nodes_that_nothing_points_at_do_not_stop_the_writes() {
        let schema = r#"{"format": 1, "nodeTypes": {"Source": {}, "Target": {}},
            "relationshipTypes": {"AT": {"endpoints": [{"from": "Source", "to": "Target"}]}}}"#;
        let catalog = Catalog::from_schema_document(schema).unwrap();
        let types = ["Source", "Target"].map(|name| catalog.node_type(name).unwrap().id);
        let at = catalog.relationship_type("AT").unwrap().id;
        let store = manjo_graph::store::Memory::default();
        let graph = graph(store, &catalog).unwrap();
        let request = Request {
            id: [1; 16],
            fingerprint: [0; 32],
            principal: String::new(),
            time: 0,
        };
        // Only one node in 200 can be pointed at.
        let made = graph.write(&request, |tx| {
            let target = tx.add_node(types[1], Properties::new())?;
            for _ in 0..199 {
                let source = tx.add_node(types[0], Properties::new())?;
                tx.add_edge(at, source, target, Properties::new())?;
            }
            Ok(Vec::new())
        });
        made.unwrap();
        let folder = std::env::temp_dir().join(format!("manjo-rare-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let settings = Settings {
            rounds: 1,
            seed: 1,
            fewer: 20,
        };
        let job = Measure {
            catalog,
            shapes: None,
            settings,
            folder: &folder,
        };
        let done = job.run(graph.into_store());
        std::fs::remove_dir_all(&folder).unwrap();
        done.unwrap();
    }

    #[test]
    fn everything_the_gates_ask_about_is_measured() {
        let (graph, make) = crate::shapes::tests::small();
        let folder = std::env::temp_dir().join(format!("manjo-measure-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let job = Measure {
            catalog: make.catalog.clone(),
            shapes: Some(make.shapes.clone()),
            settings: Settings {
                rounds: 2,
                seed: 1,
                fewer: 100,
            },
            folder: &folder,
        };
        let before = graph.read().unwrap().commit_seq().unwrap();
        let store = graph.into_store();
        let series = job.run(store).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(before > 0);
        let names: Vec<&str> = series.iter().map(|s| s.name.as_str()).collect();
        let expected = [
            "lookup",
            "hop",
            "traverse 100",
            "traverse 1000",
            "hub 100",
            "hub 1000",
            "among 100 others",
            "among 1000 others",
            "write",
            "flush",
        ];
        assert_eq!(names, expected);
        for one in &series {
            assert_eq!(one.rounds.len(), 2, "the first round is not counted");
            assert!(one.at(0.5) > 0.0, "{}", one.name);
        }
        assert!(table(&series).contains("lookup"));
        assert!(versions()["redb"].is_string());
    }
}

//! Gates S2 to S5 and S8 as a program sees them (T21): documents and path requests to
//! the engine, on the D1 data. `measure` asks the graph layer the same.

use std::fs::File;
use std::hint::black_box;
use std::io::{Seek as _, SeekFrom, Write as _};
use std::path::Path;
use std::time::Instant;

use manjo_engine::{Database, Error, Options, Parameters, Value};
use serde_json::{Value as Json, json};

use crate::measure::{Series, machine, table, versions};
use crate::place::{Dice, Result};

const LOOKUP: &str = "find s: Service\nwhere s.key = $service\nshow s.name, s.tier";
const HOP: &str = "find s: Service\nwhere s.key = $service\n\
    follow s through DEPENDS_ON from consumer: Service\n\
    show consumer.key, consumer.name\ntake 100";
/// Nobody has this name, so it looks at all there is within three steps.
const THREE: &str = "find s: Service\nwhere s.key = $service\n\
    follow s through DEPENDS_ON from a: Service\n\
    follow a through DEPENDS_ON from b: Service\n\
    follow b through DEPENDS_ON from c: Service\n\
    where c.name = \"nobody\"\nshow c.key\ntake 100";
const WRITE: &str = "write\n  node a: Service by key = $a\n  node b: Service by key = $b\n\
    \x20 add s: Service\n  set s.key = $key, s.name = $key\n\
    \x20 connect s through d: DEPENDS_ON to a\n\
    \x20 set d.environment = \"prod\", d.source = \"manual\", d.observed_at_ms = 1\n\
    \x20 connect s through e: DEPENDS_ON to b\n\
    \x20 set e.environment = \"prod\", e.source = \"manual\", e.observed_at_ms = 1\nend";

fn key(name: &str, key: &str) -> Parameters {
    [(name.to_owned(), Some(Value::String(key.to_owned())))].into()
}

fn reach(service: &str) -> Json {
    json!({"start": {"type": "Service", "key": "key", "value": service},
           "steps": [{"direction": "in", "types": ["DEPENDS_ON"]}],
           "max_depth": 3, "max_nodes": 10_000})
}

/// Services to start from, chosen before anything is timed, with how many edges a
/// request looks at from there.
#[derive(Default)]
struct Plan {
    keys: Vec<String>,
    hops: Vec<String>,
    /// For 10,000 and for 100,000 edges: of the query, and of the path request.
    three: [Vec<(String, u64)>; 2],
    reach: [Vec<(String, u64)>; 2],
}

/// The most edges of S4 and S5. A start counts for one of them if it takes more than
/// half as many.
const EDGES: [u64; 2] = [10_000, 100_000];
const STARTS: usize = 60;

/// Whether a read was given up. Before the file is in memory, some take too long.
fn is_over(error: &Error) -> bool {
    ["budget_exceeded", "deadline_exceeded"].contains(&error.code.name())
}

fn plan(db: &Database, dice: &mut Dice) -> Result<Plan> {
    let services = db.snapshot()?.nodes("Service")?.count() as u64;
    let mut plan = Plan::default();
    let sort_in = |lists: &mut [Vec<(String, u64)>; 2], key: &str, examined: u64| {
        for (list, most) in lists.iter_mut().zip(EDGES) {
            if (most / 2..=most).contains(&examined) && list.len() < STARTS {
                list.push((key.to_owned(), examined));
            }
        }
    };
    let began = Instant::now();
    for n in 0.. {
        let full = |lists: &[Vec<_>; 2]| lists.iter().all(|list| list.len() == STARTS);
        let done = plan.keys.len() >= 5000 && plan.hops.len() >= 2000;
        let is_late = began.elapsed().as_secs() > 60;
        if done && (full(&plan.three) && full(&plan.reach) || is_late) {
            break;
        }
        // Old services have the most consumers, and so many edges within three steps.
        let among = if n % 2 == 0 { services } else { services / 100 };
        let name = format!("svc-{:07}", dice.roll(among));
        if plan.keys.len() < 5000 {
            plan.keys.push(name.clone());
        }
        if plan.hops.len() < 2000 {
            let page = db.query(HOP, &key("service", &name))?;
            if !page.has_more && !page.rows.is_empty() {
                plan.hops.push(name.clone());
            }
        }
        if n % 2 == 0 || is_late || full(&plan.three) && full(&plan.reach) {
            continue;
        }
        match db.query(THREE, &key("service", &name)) {
            Ok(page) => sort_in(&mut plan.three, &name, page.examined_edges),
            Err(error) if is_over(&error) => {}
            Err(error) => return Err(error.into()),
        }
        match db.reach(&reach(&name)) {
            Ok(body) => {
                let examined = body["meta"]["examined_edges"].as_u64();
                sort_in(&mut plan.reach, &name, examined.ok_or("no count of edges")?);
            }
            Err(error) if is_over(&error) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(plan)
}

impl Plan {
    fn to_json(&self) -> Json {
        json!({"keys": self.keys, "hops": self.hops, "three": self.three, "reach": self.reach})
    }

    fn from_json(json: &Json) -> Option<Self> {
        let texts = |json: &Json| -> Option<Vec<String>> {
            let all = json.as_array()?.iter();
            all.map(|key| Some(key.as_str()?.to_owned())).collect()
        };
        let lists = |json: &Json| -> Option<[Vec<(String, u64)>; 2]> {
            let list = |json: &Json| -> Option<Vec<(String, u64)>> {
                let all = json.as_array()?.iter();
                all.map(|one| Some((one[0].as_str()?.to_owned(), one[1].as_u64()?)))
                    .collect()
            };
            Some([list(&json[0])?, list(&json[1])?])
        };
        Some(Self {
            keys: texts(&json["keys"])?,
            hops: texts(&json["hops"])?,
            three: lists(&json["three"])?,
            reach: lists(&json["reach"])?,
        })
    }

    /// A few of each, for reads that go to the disk.
    fn few(mut self) -> Self {
        self.keys.truncate(300);
        self.hops.truncate(300);
        for list in self.three.iter_mut().chain(&mut self.reach) {
            list.truncate(15);
        }
        self
    }
}

/// Times the first reads of a program whose file is not in memory, with the plan that an
/// earlier run has kept. The caller has to see to it that the system has forgotten the
/// file. Each start is used once.
pub fn cold(folder: &Path, plan: &Path) -> Result<(String, Json)> {
    let plan = serde_json::from_str(&std::fs::read_to_string(plan)?)?;
    let plan = Plan::from_json(&plan).ok_or("this is no plan")?.few();
    let options = Options {
        read_time: std::time::Duration::from_secs(120),
        ..Options::default()
    };
    let db = Database::open_with(folder, options)?;
    let series: Vec<Series> = reads(&db, &plan, 1)?
        .into_iter()
        .map(|(name, mut times)| {
            times.sort_unstable();
            let rounds = vec![times];
            Series {
                name,
                per: 1,
                rounds,
            }
        })
        .collect();
    let results = json!({
        "through": "MQL and path requests, with nothing in memory",
        "machine": machine(),
        "series": series.iter().map(Series::to_json).collect::<Vec<_>>(),
    });
    Ok((table(&series), results))
}

/// Times each operation by itself.
fn time<T>(
    over: impl IntoIterator<Item = T>,
    mut run: impl FnMut(T) -> Result<()>,
) -> Result<Vec<u64>> {
    let mut times = Vec::new();
    for item in over {
        let began = Instant::now();
        run(item)?;
        times.push(u64::try_from(began.elapsed().as_nanos())?);
    }
    Ok(times)
}

type Named = (String, Vec<u64>);

/// `samples` is how often each long one runs, at least once from each start.
fn reads(db: &Database, plan: &Plan, samples: usize) -> Result<Vec<Named>> {
    let mut all = Vec::new();
    let query = |mql: &str, service: &str| -> Result<()> {
        black_box(db.query(mql, &key("service", service))?);
        Ok(())
    };
    all.push(("lookup".to_owned(), time(&plan.keys, |k| query(LOOKUP, k))?));
    all.push(("hop".to_owned(), time(&plan.hops, |k| query(HOP, k))?));
    for (place, most) in EDGES.iter().enumerate() {
        let some = |list: &'_ Vec<(String, u64)>| -> Vec<String> {
            let keys = list.iter().map(|(key, _)| key.clone());
            let count = if list.is_empty() {
                0
            } else {
                samples.max(list.len())
            };
            keys.cycle().take(count).collect()
        };
        let starts = some(&plan.three[place]);
        if !starts.is_empty() {
            let times = time(&starts, |k| query(THREE, k))?;
            all.push((format!("traverse {most}"), times));
        }
        let starts = some(&plan.reach[place]);
        if !starts.is_empty() {
            let times = time(&starts, |k| {
                black_box(db.reach(&reach(k))?);
                Ok(())
            })?;
            all.push((format!("reach {most}"), times));
            // The same search, with an answer of one line. The first service depends on
            // nothing, so it is never found.
            let times = time(&starts, |k| {
                let mut request = reach(k);
                request["target"] =
                    json!({"type": "Service", "key": "key", "value": "svc-0000000"});
                request
                    .as_object_mut()
                    .map(|request| request.remove("max_nodes"));
                black_box(db.shortest_path(&request)?);
                Ok(())
            })?;
            all.push((format!("search {most}"), times));
        }
    }
    Ok(all)
}

/// Writes a service with two dependencies, `count` times. After each, one block of a
/// plain file is written and flushed, to compare with.
pub(crate) fn writes(
    db: &Database,
    keys: &[String],
    folder: &Path,
    count: usize,
) -> Result<[Vec<u64>; 2]> {
    let path = folder.join("flush-test");
    let mut file = File::create(&path)?;
    file.write_all(&[0; 4096])?;
    file.sync_all()?;
    // No two services may have one key, across rounds and runs.
    let run = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let (mut commits, mut flushes) = (Vec::new(), Vec::new());
    for n in 0..count {
        let new = format!("lab-{}-{n}", run.as_nanos());
        let mut given = key("a", &keys[n % keys.len()]);
        given.extend(key("b", &keys[(n * 7 + 1) % keys.len()]));
        given.extend(key("key", &new));
        commits.extend(time([()], |()| {
            db.write(WRITE, &given)?;
            Ok(())
        })?);
        flushes.extend(time([()], |()| {
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&[1; 4096])?;
            Ok(file.sync_data()?)
        })?);
    }
    drop(file);
    std::fs::remove_file(path)?;
    Ok([commits, flushes])
}

/// Keys of services that are there.
pub(crate) fn some_keys(db: &Database, dice: &mut Dice) -> Result<Vec<String>> {
    let services = db.snapshot()?.nodes("Service")?.count() as u64;
    let keys = (0..5000).map(|_| dice.roll(services));
    // Those that this program added have other keys.
    let there = keys.map(|n| format!("svc-{n:07}")).filter(|name| {
        db.query(LOOKUP, &key("service", name))
            .is_ok_and(|page| !page.rows.is_empty())
    });
    Ok(there.collect())
}

/// Measures the database in a folder. Returns a table, and the results as JSON.
pub fn run(folder: &Path, rounds: usize, seed: u64, keep: Option<&Path>) -> Result<(String, Json)> {
    let db = Database::open_with(folder, Options::default())?;
    let mut dice = Dice(seed);
    let plan = plan(&db, &mut dice)?;
    if let Some(keep) = keep {
        std::fs::write(keep, plan.to_json().to_string())?;
    }
    let keys = some_keys(&db, &mut dice)?;
    let mut all: Vec<Series> = Vec::new();
    // The first round only warms the cache.
    for round in 0..=rounds {
        let mut results = reads(&db, &plan, 300)?;
        let [commits, flushes] = writes(&db, &keys, folder, 1000)?;
        results.extend([("write".to_owned(), commits), ("flush".to_owned(), flushes)]);
        if round == 0 {
            continue;
        }
        for (place, (name, mut times)) in results.into_iter().enumerate() {
            times.sort_unstable();
            if all.len() <= place {
                let rounds = Vec::new();
                all.push(Series {
                    name,
                    per: 1,
                    rounds,
                });
            }
            all[place].rounds.push(times);
        }
    }
    let middle = |list: &Vec<(String, u64)>| {
        let mut edges: Vec<u64> = list.iter().map(|(_, edges)| *edges).collect();
        edges.sort_unstable();
        json!({"starts": edges.len(), "middle_edges": edges.get(edges.len() / 2)})
    };
    let starts = json!({
        "query": plan.three.iter().map(middle).collect::<Vec<_>>(),
        "reach": plan.reach.iter().map(middle).collect::<Vec<_>>(),
    });
    let results = json!({
        "through": "MQL and path requests",
        "seed": seed,
        "file_bytes": std::fs::metadata(folder.join("data.redb"))?.len(),
        "machine": machine(),
        "versions": versions(),
        "starts": starts,
        "series": all.iter().map(Series::to_json).collect::<Vec<_>>(),
    });
    Ok((format!("{}\n{starts}", table(&all)), results))
}

//! A check that takes the same time however large the database is.

use super::{Check, Counters, Kind, Report};
use crate::ends;
use crate::graph::{Error, Result, sides};
use crate::layout::{EMPTY, Key};
use crate::schema::Rules;
use crate::store::{Read, Store};
use crate::sum;

/// How many nodes, and how many edges, to look at.
const SAMPLE: u64 = 1000;
/// How many of the last commits to look at.
const COMMITS: u64 = 10;

/// Checks the counters, the catalog, the last commits, and some nodes and edges from
/// everywhere with all that belongs to them.
pub(super) fn sample<S: Store>(store: &S) -> Result<Report> {
    let read = store.read()?;
    let mut check = Check::new(&read);
    let counters = check.counters();
    let schema = check.schema(counters.epoch)?;
    let rules = schema.as_ref().map(|schema| &schema.rules);
    for entry in read.range(&[1], Some(&[3]))? {
        let (key, value) = entry?;
        let bytes = key.as_ref();
        match (Key::decode(bytes), sum::unseal(bytes, value)) {
            (Ok(Key::Meta(name)), _) if name == "format" => {}
            (Ok(Key::Meta(name)), Ok(value)) => check.meta(&name, value.as_ref()),
            (Ok(_), Ok(_)) => {}
            _ => {
                let what = format!("the entry under {bytes:02x?} is damaged");
                check.problem(Kind::of(bytes), None, what);
            }
        }
    }
    let nodes = check.some(3, counters.next_node, &counters, rules)?;
    let edges = check.some(4, counters.next_edge, &counters, rules)?;
    let first = counters
        .log_floor
        .max(counters.commit_seq.saturating_sub(COMMITS - 1));
    let mut commits = 0;
    for number in first..=counters.commit_seq {
        commits += 1;
        match check.get(&Key::Log(number))? {
            // Without the entries before it, its epoch says nothing.
            Some(Ok(value)) => {
                check.epoch = None;
                if number > 1 {
                    check.log(number, &value, false)?;
                }
            }
            Some(Err(_)) => {
                let what = format!("the checksum of log entry {number} is wrong");
                check.problem(Kind::Log, None, what);
            }
            None => {
                let what = format!("log entry {number} is missing");
                check.problem(Kind::Log, None, what);
            }
        }
    }
    check.report.checked = [("nodes", nodes), ("edges", edges), ("log entries", commits)].into();
    let rest = "all nodes, edges, receipts, and log entries but these";
    check.report.unchecked.push(rest.to_owned());
    Ok(check.report)
}

impl<R: Read> Check<'_, R> {
    /// Looks at some records of a family, evenly over their IDs. Returns how many.
    fn some(
        &mut self,
        family: u8,
        next: u64,
        counters: &Counters,
        rules: Option<&Rules>,
    ) -> Result<u64> {
        let (mut looked, mut from) = (0, 0);
        for n in 0..SAMPLE.min(next) {
            // The first record from here on that was not looked at.
            let wide = u128::from(next) * u128::from(n) / u128::from(SAMPLE.min(next));
            from = u64::try_from(wide).unwrap_or(u64::MAX).max(from);
            let start = [&[family][..], &from.to_be_bytes()].concat();
            let read = self.read;
            let Some(entry) = read.range(&start, Some(&[family + 1]))?.next() else {
                break;
            };
            let (key, value) = entry?;
            let bytes = key.as_ref();
            looked += 1;
            let (Ok(key), Ok(value)) = (Key::decode(bytes), sum::unseal(bytes, value)) else {
                let what = format!("the entry under {bytes:02x?} is damaged");
                self.problem(Kind::of(bytes), None, what);
                from += 1;
                continue;
            };
            match key {
                Key::Node(id) => {
                    from = id.get() + 1;
                    self.whole_node(id, value.as_ref(), counters, rules)?;
                }
                Key::Edge(id) => {
                    from = id.get() + 1;
                    self.whole_edge(id, value.as_ref(), counters, rules)?;
                }
                _ => {}
            }
        }
        Ok(looked)
    }

    fn whole_node(
        &mut self,
        node: manjo_core::NodeId,
        value: &[u8],
        counters: &Counters,
        rules: Option<&Rules>,
    ) -> Result {
        let Some(record) = self.node(node, value, counters.next_node, rules) else {
            return Ok(());
        };
        let type_id = record.type_id;
        let mut needed = vec![(Kind::Membership, Key::Member { type_id, node })];
        for (index, value, _) in rules.map_or(Vec::new(), |rules| rules.entries(&record)) {
            needed.push((Kind::Index, Key::Index { index, value, node }));
        }
        for (kind, key) in needed {
            if !matches!(self.get(&key)?, Some(Ok(found)) if found == EMPTY) {
                let what = format!("{key:?} is missing or damaged");
                self.problem(kind, Some(node.into()), what);
            }
        }
        Ok(())
    }

    fn whole_edge(
        &mut self,
        id: manjo_core::EdgeId,
        value: &[u8],
        counters: &Counters,
        rules: Option<&Rules>,
    ) -> Result {
        let Some(record) = self.edge(id, value, counters.next_edge, rules) else {
            return Ok(());
        };
        self.joins(id, &record, rules)?;
        for (side, neighbor) in sides(&record) {
            let what = match ends::find(self.read, side, id) {
                Ok(Some(found)) if found == neighbor => continue,
                Ok(_) => format!("{side:?} lacks edge {id}"),
                Err(Error::Corrupt(what)) => what,
                Err(error) => return Err(error),
            };
            self.problem(Kind::Adjacency, Some(id.into()), what);
        }
        Ok(())
    }
}

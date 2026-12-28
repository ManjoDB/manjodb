//! Compares ways to store the ends of edges (M3 task T11, gates S6 and S7).
//!
//! It works on bare keys and values, beside the graph layer, so that a layout can
//! be tried without building it into the engine. Each edge has a record and two
//! ends, as in RFC-0001.

use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

use manjo_core::{CatalogId, NodeId};
use manjo_graph::layout::{Direction, adjacent, after};
use manjo_graph::store::{self, Read, Store, Write};

use crate::measure::percentile;
use crate::place::{Dice, Job, Kind, Place, Result, open};
use crate::shapes::{Shapes, sources};

/// How the ends of edges are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// One key for each end. The value is the neighbor. The layout of RFC-0001.
    Simple,
    /// The same, with the neighbor's type in the value.
    Typed,
    /// The same as `Simple`, and a count for each node, direction, and type.
    Counted,
    /// Up to this many ends in one value.
    ///
    /// New ends go into an open block, whose key comes last. A full block gets the
    /// ID of its last edge as its key. So a scan finds the edges in order, and an
    /// edge is found by the first block that does not end before it.
    Packed(usize),
}

pub const ALL: [Layout; 8] = [
    Layout::Simple,
    Layout::Typed,
    Layout::Counted,
    Layout::Packed(32),
    Layout::Packed(64),
    Layout::Packed(128),
    Layout::Packed(250),
    Layout::Packed(500),
];

const VERSION: u8 = 1;
const EDGE: u8 = 0x04;
const COUNT: u8 = 0x08;
/// The key of an open block. No edge has this ID.
const OPEN: u64 = u64::MAX;
/// An edge and its neighbor in a block.
const PAIR: usize = 16;

impl Layout {
    fn name(self) -> String {
        match self {
            Self::Simple => "simple".to_owned(),
            Self::Typed => "neighbor's type".to_owned(),
            Self::Counted => "counters".to_owned(),
            Self::Packed(most) => format!("packed {most}"),
        }
    }

    fn add(self, write: &mut impl Write, end: &End, edge: u64, neighbor: u64) -> store::Result {
        let prefix = end.prefix();
        let key = |suffix: u64| [&prefix[..], &suffix.to_be_bytes()].concat();
        let mut value = vec![VERSION];
        match self {
            Self::Simple | Self::Counted => {
                value.extend(neighbor.to_be_bytes());
                write.put(&key(edge), &value)?;
            }
            Self::Typed => {
                value.extend(neighbor.to_be_bytes());
                value.extend(1_u32.to_be_bytes());
                write.put(&key(edge), &value)?;
            }
            Self::Packed(most) => {
                if let Some(block) = write.get(&key(OPEN))? {
                    value = block.as_ref().to_vec();
                }
                value.extend(edge.to_be_bytes());
                value.extend(neighbor.to_be_bytes());
                if value.len() > most * PAIR {
                    write.put(&key(edge), &value)?;
                    write.delete(&key(OPEN))?;
                } else {
                    write.put(&key(OPEN), &value)?;
                }
            }
        }
        if self == Self::Counted {
            let mut key = prefix;
            key[0] = COUNT;
            let count = write.get(&key)?.map_or(0, |bytes| number(bytes.as_ref()));
            let value = [&[VERSION][..], &(count + 1).to_be_bytes()].concat();
            write.put(&key, &value)?;
        }
        Ok(())
    }

    fn remove(self, write: &mut impl Write, end: &End, edge: u64) -> store::Result {
        let prefix = end.prefix();
        let key = [&prefix[..], &edge.to_be_bytes()].concat();
        let Self::Packed(_) = self else {
            write.delete(&key)?;
            if self == Self::Counted {
                let mut key = prefix;
                key[0] = COUNT;
                let count = write.get(&key)?.map_or(1, |bytes| number(bytes.as_ref()));
                let value = [&[VERSION][..], &(count - 1).to_be_bytes()].concat();
                write.put(&key, &value)?;
            }
            return Ok(());
        };
        let block = {
            let mut blocks = write.range(&key, after(&prefix).as_deref())?;
            let Some((key, value)) = blocks.next().transpose()? else {
                return Ok(());
            };
            (key.as_ref().to_vec(), value.as_ref().to_vec())
        };
        let mut left = vec![VERSION];
        for pair in block.1[1..].as_chunks::<PAIR>().0 {
            if first(pair) != edge {
                left.extend(pair);
            }
        }
        match left.len() {
            1 => write.delete(&block.0),
            _ => write.put(&block.0, &left),
        }
    }

    /// Reads the ends in the order of their edges.
    fn each(self, read: &impl Read, end: &End, mut found: impl FnMut(u64, u64)) -> store::Result {
        let prefix = end.prefix();
        for entry in read.range(&prefix, after(&prefix).as_deref())? {
            let (key, value) = entry?;
            let value = &value.as_ref()[1..];
            if let Self::Packed(_) = self {
                for pair in value.as_chunks::<PAIR>().0 {
                    found(first(pair), first(&pair[8..]));
                }
            } else {
                found(first(&key.as_ref()[prefix.len()..]), first(value));
            }
        }
        Ok(())
    }

    fn count(self, read: &impl Read, end: &End) -> store::Result<u64> {
        if self == Self::Counted {
            let mut key = end.prefix();
            key[0] = COUNT;
            return Ok(read.get(&key)?.map_or(0, |bytes| number(bytes.as_ref())));
        }
        let mut count = 0;
        self.each(read, end, |_, _| count += 1)?;
        Ok(count)
    }
}

fn first(bytes: &[u8]) -> u64 {
    let bytes = bytes.first_chunk().expect("there are 8 bytes");
    u64::from_be_bytes(*bytes)
}

fn number(value: &[u8]) -> u64 {
    first(&value[1..])
}

/// One side of a node, and one type of edge there.
struct End {
    node: u64,
    direction: Direction,
    other: bool,
}

impl End {
    fn prefix(&self) -> Vec<u8> {
        let node = NodeId::new(self.node).expect("it is not 0");
        let edge_type = CatalogId::new(1 + u32::from(self.other)).expect("it is not 0");
        adjacent(node, Some((self.direction, Some(edge_type))))
    }
}

/// `(source, whether its type is OTHER, target)`
type Edge = (u64, bool, u64);

fn add(layout: Layout, write: &mut impl Write, id: u64, edge: Edge) -> store::Result {
    let (from, other, to) = edge;
    let mut record = vec![VERSION];
    record.extend((1 + u32::from(other)).to_be_bytes());
    record.extend(from.to_be_bytes());
    record.extend(to.to_be_bytes());
    record.extend([0, 0]);
    write.put(&[&[EDGE][..], &id.to_be_bytes()].concat(), &record)?;
    for (node, direction, neighbor) in [(from, Direction::Out, to), (to, Direction::In, from)] {
        let end = End {
            node,
            direction,
            other,
        };
        layout.add(write, &end, id, neighbor)?;
    }
    Ok(())
}

fn remove(layout: Layout, write: &mut impl Write, id: u64, edge: Edge) -> store::Result {
    let (from, other, to) = edge;
    write.delete(&[&[EDGE][..], &id.to_be_bytes()].concat())?;
    for (node, direction) in [(from, Direction::Out), (to, Direction::In)] {
        let end = End {
            node,
            direction,
            other,
        };
        layout.remove(write, &end, id)?;
    }
    Ok(())
}

/// Bytes this process has given to the system to write.
fn written() -> f64 {
    let io = std::fs::read_to_string("/proc/self/io").unwrap_or_default();
    let count = io.lines().find_map(|line| line.strip_prefix("wchar: "));
    count
        .and_then(|count| count.parse().ok())
        .unwrap_or(f64::NAN)
}

/// Builds the graph of `shapes` in each layout, and measures it.
pub fn run(kind: Kind, nodes: u64, highest: u64, only: Option<&str>) -> Result<String> {
    let mut lines = Vec::new();
    let asked = |layout: &Layout| only.is_none_or(|only| layout.name().contains(only));
    for layout in ALL.into_iter().filter(asked) {
        let place = Place::new(None)?;
        let try_out = Try {
            layout,
            nodes,
            shapes: Shapes::new(highest),
        };
        let mut results = open(kind, &place.0, try_out)?;
        if let Some(file) = place.file(kind) {
            // What it takes on the disk: a file may have holes.
            results.push(("file, MB".to_owned(), used(&file)? / 1e6));
        }
        if lines.is_empty() {
            lines.push(format!("{:<26}", ""));
            lines.extend(results.iter().map(|(name, _)| format!("{name:<26}")));
        }
        lines[0] += &format!("{:>16}", layout.name());
        for (line, (_, value)) in lines[1..].iter_mut().zip(&results) {
            *line += &format!("{value:>16.2}");
        }
    }
    Ok(lines.join("\n"))
}

#[cfg(unix)]
fn used(file: &Path) -> Result<f64> {
    use std::os::unix::fs::MetadataExt as _;
    Ok(std::fs::metadata(file)?.blocks() as f64 * 512.0)
}

#[cfg(not(unix))]
fn used(file: &Path) -> Result<f64> {
    Ok(std::fs::metadata(file)?.len() as f64)
}

struct Try {
    layout: Layout,
    nodes: u64,
    shapes: Shapes,
}

impl Job for Try {
    type Output = Vec<(String, f64)>;

    fn run<S: Store>(self, store: S) -> Result<Vec<(String, f64)>> {
        let layout = self.layout;
        let mut results = Vec::new();
        let first_ordinary = self.shapes.special() + 1;
        let mut dice = Dice(2);
        let mut ordinary = || first_ordinary + dice.roll(self.nodes - first_ordinary + 1);
        let edges: Vec<Edge> = sources(&self.shapes, self.nodes)
            .into_iter()
            .map(|(from, other)| (from, other, ordinary()))
            .collect();

        let began = Instant::now();
        let mut id = 0;
        for edges in edges.chunks(2000) {
            store.write(|write| {
                edges.iter().try_for_each(|edge| {
                    id += 1;
                    add(layout, write, id, *edge)
                })
            })?;
        }
        results.push(("build, s".to_owned(), began.elapsed().as_secs_f64()));

        // The middle of the times, after a first pass that warms the cache.
        let mut time =
            |name: String, per: f64, times: usize, work: &mut dyn FnMut() -> Result<()>| {
                for _ in 0..times / 5 {
                    work()?;
                }
                let mut all = Vec::new();
                for _ in 0..times {
                    let began = Instant::now();
                    work()?;
                    all.push(u64::try_from(began.elapsed().as_nanos())?);
                }
                all.sort_unstable();
                results.push((name, percentile(&all, 0.5) as f64 / 1e3 / per));
                Ok::<_, crate::place::Failure>(all)
            };
        let mut extra = Vec::new();
        let read = store.read()?;
        let list = |node, other| {
            let end = End {
                node,
                direction: Direction::Out,
                other,
            };
            layout.each(&read, &end, |edge, neighbor| {
                black_box((edge, neighbor));
            })
        };
        time("ordinary list, µs".to_owned(), 1.0, 20_000, &mut || {
            Ok(list(ordinary(), false)?)
        })?;
        for (edges, node) in &self.shapes.hubs {
            let times = (20_000_000 / edges).clamp(300, 5000) as usize;
            let name = format!("hub {edges}, ns / edge");
            time(name, *edges as f64 / 1e3, times, &mut || {
                Ok(list(*node, false)?)
            })?;
        }
        for (edges, node) in &self.shapes.mixed {
            let name = format!("among {edges}, µs");
            time(name, 1.0, 5000, &mut || Ok(list(*node, false)?))?;
        }
        let hub = self.shapes.hubs.last().ok_or("no hubs")?;
        let end = End {
            node: hub.1,
            direction: Direction::Out,
            other: false,
        };
        time(format!("count {}, µs", hub.0), 1.0, 300, &mut || {
            assert_eq!(layout.count(&read, &end)?, hub.0);
            Ok(())
        })?;
        drop(read);
        for (name, from) in [("write", None), ("write at the hub", Some(hub.1))] {
            let before = written();
            time(format!("{name}, µs"), 1.0, 2000, &mut || {
                let two = [(); 2].map(|()| (from.unwrap_or_else(&mut ordinary), false, ordinary()));
                store.write(|write| {
                    two.iter().try_for_each(|edge| {
                        id += 1;
                        add(layout, write, id, *edge)
                    })
                })?;
                Ok(())
            })?;
            extra.push((
                format!("{name}, KB each"),
                (written() - before) / 2400.0 / 1e3,
            ));
        }
        // Edges of the hub from anywhere in its list, two at a time.
        let mut old = edges
            .iter()
            .zip(1_u64..)
            .filter(|(edge, _)| edge.0 == hub.1);
        let before = written();
        time("remove at the hub, µs".to_owned(), 1.0, 2000, &mut || {
            let two = [old.next(), old.next()].map(|edge| edge.expect("the hub has enough"));
            store.write(|write| {
                two.iter()
                    .try_for_each(|(edge, id)| remove(layout, write, *id, **edge))
            })?;
            Ok(())
        })?;
        extra.push((
            "remove, KB each".to_owned(),
            (written() - before) / 2400.0 / 1e3,
        ));
        results.extend(extra);
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use manjo_graph::store::Memory;

    #[test]
    fn every_layout_gives_the_same_edges_in_the_same_order() {
        let mut dice = Dice(7);
        let mut edge = || (1 + dice.roll(5), dice.roll(2) == 0, 1 + dice.roll(5));
        let edges: Vec<Edge> = (0..900).map(|_| edge()).collect();
        for layout in ALL {
            let store = Memory::default();
            for (edges, id) in edges.chunks(10).zip(0_u64..) {
                let done = store.write(|write| {
                    let mut edges = edges.iter().zip(1 + id * 10..);
                    edges.try_for_each(|(edge, id)| add(layout, write, id, *edge))
                });
                done.unwrap();
            }
            // Some go again: all of one node, and every third of the rest.
            let gone =
                |(from, _, to): &Edge, id: u64| *from == 3 || *to == 3 || id.is_multiple_of(3);
            let done = store.write(|write| {
                let mut edges = edges.iter().zip(1..).filter(|(edge, id)| gone(edge, *id));
                edges.try_for_each(|(edge, id)| remove(layout, write, id, *edge))
            });
            done.unwrap();
            let read = store.read().unwrap();
            for node in 1..=5 {
                for (direction, other) in [
                    (Direction::Out, false),
                    (Direction::Out, true),
                    (Direction::In, false),
                    (Direction::In, true),
                ] {
                    let wanted: Vec<(u64, u64)> = edges
                        .iter()
                        .zip(1..)
                        .filter(|(edge, id)| !gone(edge, *id))
                        .filter_map(|((from, edge_type, to), id)| {
                            let (at, neighbor) = match direction {
                                Direction::Out => (from, to),
                                Direction::In => (to, from),
                            };
                            (*at == node && *edge_type == other).then_some((id, *neighbor))
                        })
                        .collect();
                    let end = End {
                        node,
                        direction,
                        other,
                    };
                    let mut found = Vec::new();
                    layout
                        .each(&read, &end, |edge, neighbor| found.push((edge, neighbor)))
                        .unwrap();
                    assert_eq!(found, wanted, "{layout:?}");
                    let count = layout.count(&read, &end).unwrap();
                    assert_eq!(count, wanted.len() as u64, "{layout:?}");
                }
            }
        }
    }
}

//! One path between two nodes, searched for from both ends (RFC-0011).

use std::collections::{HashMap, HashSet};

use manjo_core::{EdgeId, NodeId};
use manjo_graph::layout::Direction;
use manjo_mql::Code as Mql;

use super::{Arrival, Search};
use crate::error::{Error, Result};
use crate::path_request::{Hop, Request};

/// A pair from which the target can be reached, found from the target's side.
struct Ahead {
    /// How many hops are left.
    left: usize,
    /// The next edge and the pair after it, for a path that ends with a step, and for one
    /// that ends with `finish`. Of several edges it is the first.
    next: [Option<(EdgeId, Pair)>; 2],
}

/// A node, and the position at which a path is there.
type Pair = (NodeId, usize);

impl Search<'_> {
    /// Searches from the start and from the target, a whole depth at a time, and always
    /// goes on where fewer edges are. Returns where the path ends.
    ///
    /// It is the path that [`Search::run`] would find. The pairs on the side of the
    /// start are in the order of their paths, as there. So the first of them from which
    /// the target is near enough begins the right path, and the rest is the first edge of
    /// each pair on the side of the target.
    pub(super) fn meet(&mut self, request: &Request, target: NodeId) -> Result<Option<usize>> {
        let last = request.steps.len() - 1;
        self.arrivals.push(Arrival {
            node: request.start,
            place: last,
            depth: 0,
            by: None,
        });
        let mut known: HashSet<Pair> = HashSet::from([(request.start, last)]);
        let places = (0..=last).chain(request.finish.iter().map(|_| last + 1));
        let ends = places.filter(|place| request.ends[*place]);
        let mut upper: Vec<Pair> = ends.map(|place| (target, place)).collect();
        let seed = |pair: &Pair| {
            (
                *pair,
                Ahead {
                    left: 0,
                    next: [None, None],
                },
            )
        };
        let mut ahead: HashMap<Pair, Ahead> = upper.iter().map(seed).collect();

        let mut lower = vec![0];
        let (mut gone, mut left) = (0, 0);
        let mut costs = [None, None];
        loop {
            // Nothing to go on from, on either side: there is no path of any length.
            if upper.is_empty() || lower.iter().all(|at| self.arrivals[*at].place > last) {
                return Ok(None);
            }
            if gone + left == request.max_depth {
                self.complete = false;
                return Ok(None);
            }
            let place = gone % request.steps.len();
            let mut onward = vec![(&request.steps[place], place)];
            if place == 0 {
                onward.extend(request.finish.as_ref().map(|hop| (hop, last + 1)));
            }
            // The step that leads to a position, and the position before it.
            let backward = |place: usize| match &request.finish {
                Some(finish) if place > last => (finish, last),
                _ => (&request.steps[place], (place + last) % (last + 1)),
            };
            if costs[0].is_none() {
                let nodes = lower.iter().map(|at| self.arrivals[*at]);
                let nodes = nodes.filter(|at| at.place <= last);
                let hops = nodes.flat_map(|at| {
                    let hops = onward.iter();
                    hops.map(move |(hop, _)| (at.node, *hop, hop.direction))
                });
                costs[0] = Some(self.cost(hops)?);
            }
            if costs[1].is_none() {
                let hops = upper.iter().map(|(node, place)| {
                    let hop = backward(*place).0;
                    (*node, hop, hop.direction.reversed())
                });
                costs[1] = Some(self.cost(hops)?);
            }
            let [from_start, from_target] = costs.map(Option::unwrap_or_default);
            let most = self.options.examined_edges - self.examined;
            if from_start.min(from_target) > most {
                let many = |edges: u64| match edges > most.saturating_mul(10) {
                    true => format!("more than {}", most.saturating_mul(10)),
                    false => edges.to_string(),
                };
                let message = format!(
                    "the next step has {} edges from the start and {} edges from the target, and this search may look at {most} more of its {}; narrow the request",
                    many(from_start),
                    many(from_target),
                    self.options.examined_edges
                );
                return Err(Error::mql(Mql::BudgetExceeded, message));
            }

            if from_start <= from_target {
                costs[0] = None;
                gone += 1;
                let before = self.arrivals.len();
                for at in std::mem::take(&mut lower) {
                    let Arrival { node, place, .. } = self.arrivals[at];
                    if place > last {
                        continue;
                    }
                    for (hop, place) in &onward {
                        self.hop(request, node, hop, hop.direction, |search, edge, node| {
                            if known.insert((node, *place)) {
                                search.arrivals.push(Arrival {
                                    node,
                                    place: *place,
                                    depth: gone,
                                    by: Some((edge, at)),
                                });
                            }
                        })?;
                    }
                }
                lower = (before..self.arrivals.len()).collect();
            } else {
                costs[1] = None;
                left += 1;
                for pair in std::mem::take(&mut upper) {
                    let (hop, before) = backward(pair.1);
                    // How a path from here can end: with a step, or with `finish`.
                    let here = &ahead[&pair];
                    let can_end = match here.left {
                        0 => [pair.1 <= last, pair.1 > last],
                        _ => here.next.map(|next| next.is_some()),
                    };
                    let way = hop.direction.reversed();
                    self.hop(request, pair.0, hop, way, |_, edge, node| {
                        let found = ahead.entry((node, before)).or_insert_with(|| {
                            upper.push((node, before));
                            Ahead {
                                left,
                                next: [None, None],
                            }
                        });
                        if found.left != left {
                            return;
                        }
                        for (next, can) in found.next.iter_mut().zip(can_end) {
                            if can && next.is_none_or(|(first, _)| edge < first) {
                                *next = Some((edge, pair));
                            }
                        }
                    })?;
                }
            }

            // At equal depth a step comes before `finish`.
            for end in 0..2 {
                let meets = |at: &usize| {
                    let arrival = self.arrivals[*at];
                    ahead
                        .get(&(arrival.node, arrival.place))
                        .is_some_and(|found| {
                            let here = (arrival.place > last) == (end == 1);
                            found.left == left && (found.next[end].is_some() || left == 0 && here)
                        })
                };
                if let Some(at) = lower.iter().copied().find(meets) {
                    return Ok(Some(self.join(at, &ahead, end)));
                }
            }
        }
    }

    /// Adds the rest of the path, from an arrival to the target.
    fn join(&mut self, mut at: usize, ahead: &HashMap<Pair, Ahead>, end: usize) -> usize {
        loop {
            let Arrival {
                node, place, depth, ..
            } = self.arrivals[at];
            let Some((edge, (node, place))) = ahead[&(node, place)].next[end] else {
                return at;
            };
            self.arrivals.push(Arrival {
                node,
                place,
                depth: depth + 1,
                by: Some((edge, at)),
            });
            at = self.arrivals.len() - 1;
        }
    }

    /// How many edges these hops have together. It stops counting when they are far more
    /// than the search may still look at.
    fn cost<'h>(&self, hops: impl Iterator<Item = (NodeId, &'h Hop, Direction)>) -> Result<u64> {
        let most = (self.options.examined_edges - self.examined).saturating_mul(10);
        let mut edges = 0;
        for (n, (node, hop, way)) in hops.enumerate() {
            if n % 32 == 0 {
                self.in_time()?;
            }
            for of in &hop.types {
                edges += self.snapshot.degree_from(node, way, *of, None, most)?;
            }
            if edges > most {
                break;
            }
        }
        Ok(edges)
    }
}

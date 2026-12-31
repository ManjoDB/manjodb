//! Which entries are wrong, once it is known that some are. Each one is looked up.

use manjo_core::{EdgeId, NodeId};

use super::{Check, Kind};
use crate::ends;
use crate::graph::{Error, Result, sides};
use crate::layout::{EMPTY, EdgeRecord, Key, NodeRecord, decode_block};
use crate::schema::Rules;
use crate::store::Read;
use crate::sum;

/// Calls `each` with the sound entries of a family, until there are enough problems.
fn family<'a, R: Read>(
    check: &mut Check<'a, R>,
    family: u8,
    mut each: impl FnMut(&mut Check<'a, R>, Key, &[u8]) -> Result,
) -> Result {
    let read = check.read;
    for entry in read.range(&[family], Some(&[family + 1]))? {
        if check.is_full() {
            break;
        }
        let (key, value) = entry?;
        let bytes = key.as_ref();
        // Others were noted by the first pass.
        if let (Ok(key), Ok(value)) = (Key::decode(bytes), sum::unseal(bytes, value)) {
            each(check, key, value.as_ref())?;
        }
    }
    Ok(())
}

/// Notes a problem unless the key is there and has no content.
fn expect<R: Read>(check: &mut Check<'_, R>, kind: Kind, key: &Key, node: NodeId) -> Result {
    let what = match check.get(key)? {
        Some(Ok(found)) if found == EMPTY => return Ok(()),
        Some(_) => format!("{key:?} has the wrong value"),
        None => format!("{key:?} is missing"),
    };
    check.problem(kind, Some(node.into()), what);
    Ok(())
}

/// Holds each edge against the lists of its nodes, and each list against the edges.
pub(super) fn ends<R: Read>(check: &mut Check<'_, R>, rules: Option<&Rules>) -> Result {
    let before = check.report.problems.len();
    family(check, 4, |check, key, value| {
        let (Key::Edge(id), Ok(record)) = (key, EdgeRecord::decode(value)) else {
            return Ok(());
        };
        // An edge of a type that needs both nodes at once was looked at already.
        if rules.is_none_or(|rules| super::any_pair(rules, record.type_id)) {
            check.joins(id, &record, rules)?;
        }
        for (side, neighbor) in sides(&record) {
            let what = match ends::find(check.read, side, id) {
                Ok(Some(found)) if found == neighbor => continue,
                Ok(Some(found)) => format!("{side:?} has node {found} across edge {id}"),
                Ok(None) => format!("{side:?} lacks edge {id}"),
                Err(Error::Corrupt(what)) => what,
                Err(error) => return Err(error),
            };
            check.problem(Kind::Adjacency, Some(id.into()), what);
        }
        Ok(())
    })?;
    let mut last: Option<((NodeId, _, _), EdgeId)> = None;
    family(check, 5, |check, key, value| {
        let Key::Block {
            node,
            direction,
            type_id,
            ..
        } = key
        else {
            return Ok(());
        };
        for (edge, neighbor) in decode_block(value).unwrap_or_default() {
            let record = check.get(&Key::Edge(edge))?;
            let record = record.and_then(|bytes| EdgeRecord::decode(&bytes.ok()?).ok());
            let has = record.is_some_and(|record| {
                sides(&record).iter().any(|(side, across)| {
                    (side.node, side.direction, side.type_id, *across)
                        == (node, direction, type_id, neighbor)
                })
            });
            let list = (node, direction, type_id);
            let again = last == Some((list, edge));
            last = Some((list, edge));
            if !has || again {
                let what =
                    format!("the {direction:?} list of node {node} has edge {edge} too many");
                check.problem(Kind::Adjacency, Some(edge.into()), what);
            }
        }
        Ok(())
    })?;
    if check.report.problems.len() == before {
        let what = "the lists of edges are not those that the edges call for";
        check.problem(Kind::Adjacency, None, what.to_owned());
    }
    Ok(())
}

/// Holds each node against the list of its type, and each list against the nodes.
pub(super) fn members<R: Read>(check: &mut Check<'_, R>) -> Result {
    family(check, 3, |check, key, value| {
        if let (Key::Node(node), Ok(record)) = (key, NodeRecord::decode(value)) {
            let type_id = record.type_id;
            expect(
                check,
                Kind::Membership,
                &Key::Member { type_id, node },
                node,
            )?;
        }
        Ok(())
    })?;
    family(check, 6, |check, key, _| {
        let Key::Member { type_id, node } = key else {
            return Ok(());
        };
        let record = check.get(&Key::Node(node))?;
        let record = record.and_then(|bytes| NodeRecord::decode(&bytes.ok()?).ok());
        if record.is_none_or(|record| record.type_id != type_id) {
            let what = format!("node {node} is listed under type {}", type_id.get());
            check.problem(Kind::Membership, Some(node.into()), what);
        }
        Ok(())
    })
}

/// Holds each node against the indexes, and each index entry against its node.
pub(super) fn indexes<R: Read>(check: &mut Check<'_, R>, rules: &Rules) -> Result {
    family(check, 3, |check, key, value| {
        if let (Key::Node(node), Ok(record)) = (key, NodeRecord::decode(value)) {
            for (index, value, _) in rules.entries(&record) {
                expect(check, Kind::Index, &Key::Index { index, value, node }, node)?;
            }
        }
        Ok(())
    })?;
    family(check, 7, |check, key, _| {
        let Key::Index { index, value, node } = key else {
            return Ok(());
        };
        let record = check.get(&Key::Node(node))?;
        let record = record.and_then(|bytes| NodeRecord::decode(&bytes.ok()?).ok());
        let entries = record.map_or(Vec::new(), |record| rules.entries(&record));
        let has = entries
            .iter()
            .any(|(of, held, _)| *of == index && *held == value);
        if !has {
            let what = format!(
                "node {node} is in index {} and lacks the value",
                index.get()
            );
            check.problem(Kind::Index, Some(node.into()), what);
        }
        Ok(())
    })
}

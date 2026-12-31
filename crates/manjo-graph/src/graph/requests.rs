//! What a request became after a while, and how long that is known (RFC-0004 §6, §7).

use std::sync::PoisonError;

use super::{Graph, Receipt, Request, Result, State, number, receipt};
use crate::layout::{Key, LogEntry, encode_number};
use crate::store::{Read, Store, Write};
use crate::{Error, sum};

/// How much of the log one batch looks at, and holds in memory.
const LOG_BYTES: usize = 16 << 20;
/// How many commits pass between two looks at a log whose first entry is dated in the
/// future.
const PATIENCE: u64 = 100;

/// The time that no request ID has: the largest that would fit into one.
const NEVER: u64 = (1 << 48) - 1;

/// How long to keep things. All times are in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Windows {
    /// The time now, since 1970.
    pub now: i64,
    /// How long a receipt is kept, counted from the time in its ID.
    pub receipts: u64,
    /// How long a log entry is kept, counted from its commit.
    pub log: u64,
    /// The most receipts, and the most log entries, to remove at once.
    pub batch: usize,
}

/// The time in a request ID, in milliseconds since 1970.
pub fn made(id: &[u8; 16]) -> u64 {
    let time = id[..6].iter();
    time.fold(0, |time, byte| time << 8 | u64::from(*byte))
}

/// Whether nobody knows any more what became of a request. A floor of 0 means that
/// nothing was ever removed.
pub(crate) fn expired(id: &[u8; 16], floor: u64) -> bool {
    floor > 0 && made(id) <= floor
}

fn from(time: u64) -> Vec<u8> {
    let mut id = [0; 16];
    id[..6].copy_from_slice(&time.to_be_bytes()[2..]);
    Key::Receipt(id).encode()
}

/// The time of the first receipt from a time on.
fn first(read: &impl Read, time: u64) -> Result<Option<u64>> {
    let mut entries = read.range(&from(time), Some(&from(NEVER)))?;
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    match Key::decode(entry?.0.as_ref()) {
        Ok(Key::Receipt(id)) => Ok(Some(made(&id))),
        _ => Err(Error::Corrupt("a receipt".to_owned())),
    }
}

/// The time of the newest receipt, or `now` if there is one from then on. A store can
/// only be read forwards, so this halves the time in question until it is found.
fn newest(read: &impl Read, oldest: u64, now: u64) -> Result<u64> {
    if first(read, now)?.is_some() {
        return Ok(now);
    }
    let (mut there, mut none) = (oldest, now);
    while none - there > 1 {
        match first(read, there + (none - there) / 2)? {
            Some(time) => there = time,
            None => none = there + (none - there) / 2,
        }
    }
    Ok(there)
}

/// What has waited for long enough. Otherwise nearly every write would remove one
/// receipt, and make a commit of its own for it.
fn slack(window: u64) -> u64 {
    window / 24
}

/// Up to which time receipts are to go, if there are enough of them.
fn receipts_due(read: &impl Read, windows: &Windows) -> Result<Option<u64>> {
    // Whatever a clock says, it has to fit into an ID.
    let now = windows.now.max(0).cast_unsigned().min(NEVER);
    let Some(oldest) = first(read, 0)? else {
        return Ok(None);
    };
    if oldest > now.saturating_sub(windows.receipts) {
        return Ok(None);
    }
    let floor = number(read, "receipt_floor")?;
    // The earlier of the two: a clock that jumped ahead makes no receipt old.
    let cutoff = newest(read, oldest, now)?.saturating_sub(windows.receipts);
    let due = oldest <= floor || oldest.saturating_add(slack(windows.receipts)) <= cutoff;
    Ok(due.then_some(cutoff.max(floor)))
}

fn log_time(read: &impl Read, commit_seq: u64) -> Result<Option<(i64, usize)>> {
    let Some(bytes) = sum::get(read, &Key::Log(commit_seq).encode())? else {
        // Left out for a measurement.
        return Ok(None);
    };
    let time = LogEntry::time(bytes.as_ref());
    let time = time.map_err(|_| Error::Corrupt(format!("log entry {commit_seq}")))?;
    Ok(Some((time, bytes.as_ref().len())))
}

impl<S: Store> Graph<S> {
    /// Makes sure that a request never commits, unless it has already: then this is
    /// its receipt.
    ///
    /// # Errors
    ///
    /// [`Error::Expired`], [`Error::Conflict`] for the request of somebody else, or
    /// any error of the store.
    pub fn fence(&self, request: &Request) -> Result<Option<Receipt>> {
        self.store.write(|write| {
            if let Some(found) = known(write, request)? {
                return Ok((found.state == State::Committed).then_some(found));
            }
            let fence = Receipt {
                state: State::Fence,
                fingerprint: [0; 32],
                principal: request.principal.clone(),
                commit_seq: 0,
                time: request.time,
                body: Vec::new(),
            };
            sum::put(write, &Key::Receipt(request.id).encode(), &fence.encode())?;
            Ok(None)
        })
    }

    /// Removes the oldest receipts and log entries that are past their windows, at
    /// most a batch of each, in one commit. Does nothing until there are some worth
    /// it. Returns how many went.
    ///
    /// # Errors
    ///
    /// Any error of the store.
    pub fn prune(&self, windows: &Windows) -> Result<usize> {
        let read = self.store.read()?;
        let receipts = receipts_due(&read, windows)?;
        let log = self.log_due(&read, windows)?;
        drop(read);
        if receipts.is_none() && log.is_none() {
            return Ok(0);
        }
        self.store.write(|write| {
            let mut gone = Vec::new();
            if let Some(cutoff) = receipts {
                let old = write.range(&from(0), Some(&from(cutoff + 1)))?;
                for entry in old.take(windows.batch) {
                    gone.push(entry?.0.as_ref().to_vec());
                }
                // Whatever is left below it goes next time, and is refused already.
                sum::put(write, &super::meta("receipt_floor"), &encode_number(cutoff))?;
            }
            if let Some((floor, next)) = log {
                gone.extend((floor..next).map(|commit| Key::Log(commit).encode()));
                sum::put(write, &super::meta("log_floor"), &encode_number(next))?;
            }
            for key in &gone {
                write.delete(key)?;
            }
            Ok(gone.len())
        })
    }

    /// The first log entry, and the first that stays, if some are to go.
    fn log_due(&self, read: &impl Read, windows: &Windows) -> Result<Option<(u64, u64)>> {
        let window = i64::try_from(windows.log).unwrap_or(i64::MAX);
        let floor = number(read, "log_floor")?;
        let last = number(read, "commit_seq")?;
        if floor >= last {
            return Ok(None);
        }
        // An entry can be large, so the first one is read once and not at every write.
        let mut oldest = self.oldest.lock().unwrap_or_else(PoisonError::into_inner);
        let time = match *oldest {
            Some((known, time)) if known == floor => time,
            _ => match log_time(read, floor)? {
                Some((time, _)) => time,
                None => return Ok(None),
            },
        };
        *oldest = Some((floor, time));
        drop(oldest);
        let misdated = time > windows.now;
        if misdated && !last.is_multiple_of(PATIENCE)
            || !misdated && time > windows.now.saturating_sub(window)
        {
            return Ok(None);
        }
        let Some((newest, _)) = log_time(read, last)? else {
            return Ok(None);
        };
        let cutoff = newest.min(windows.now).saturating_sub(window);
        let slack = i64::try_from(slack(windows.log)).unwrap_or(i64::MAX);
        if !misdated && time.saturating_add(slack) > cutoff {
            return Ok(None);
        }
        // Everything before an old entry is older still, whatever its date says.
        let (mut next, mut bytes) = (floor, 0);
        let batch = floor.saturating_add(windows.batch as u64);
        for commit in floor..last.min(batch) {
            let Some((time, size)) = log_time(read, commit)? else {
                return Ok(None);
            };
            if time <= cutoff {
                next = commit + 1;
            }
            bytes += size;
            if bytes > LOG_BYTES {
                break;
            }
        }
        Ok((next > floor).then_some((floor, next)))
    }
}

/// What the database knows of a request, unless it is too old, or somebody else's.
pub(super) fn known(read: &impl Read, request: &Request) -> Result<Option<Receipt>> {
    if expired(&request.id, number(read, "receipt_floor")?) {
        return Err(Error::Expired);
    }
    match receipt(read, request.id)? {
        // Nobody learns what an ID of somebody else was used for.
        Some(found) if found.principal != request.principal => Err(Error::Conflict),
        found => Ok(found),
    }
}

/// The receipt of a request that has committed, or `None` if it may run.
pub(super) fn answer(read: &impl Read, request: &Request) -> Result<Option<Receipt>> {
    match known(read, request)? {
        Some(found) if found.state == State::Fence => Err(Error::Fenced),
        Some(found) if found.fingerprint != request.fingerprint => Err(Error::Conflict),
        found => Ok(found),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use manjo_core::Catalog;

    use super::*;
    use crate::check::inspect;
    use crate::graph::Identity;
    use crate::layout::Properties;
    use crate::store::Memory;

    /// The window of these tests, and the slack that follows from it.
    const WINDOW: u64 = 24_000;
    const SLACK: u64 = 1_000;

    fn graph() -> Graph<Memory> {
        let new = Identity {
            database: [1; 16],
            timeline: [2; 16],
        };
        let schema = r#"{"format": 1, "nodeTypes": {"T": {}}}"#;
        let catalog = Catalog::from_schema_document(schema).unwrap();
        let graph = Graph::open(Memory::default(), new).unwrap();
        graph.with_schema(&catalog).unwrap()
    }
    /// A request made at a time, which reaches the server at another.
    fn request(made: u64, n: u8, time: i64) -> Request {
        let mut id = [n; 16];
        id[..6].copy_from_slice(&made.to_be_bytes()[2..]);
        id[6] = 0x70;
        Request {
            id,
            fingerprint: [n; 32],
            principal: "me".to_owned(),
            time,
        }
    }
    fn send(graph: &Graph<Memory>, request: &Request) -> Result<Receipt> {
        graph.write(request, |tx| {
            let of = tx.catalog().node_type("T").unwrap().id;
            tx.add_node(of, Properties::new())?;
            Ok(Vec::new())
        })
    }
    fn windows(now: i64, batch: usize) -> Windows {
        Windows {
            now,
            receipts: WINDOW,
            log: WINDOW,
            batch,
        }
    }
    /// Both floors.
    fn floors(graph: &Graph<Memory>) -> [u64; 2] {
        let read = graph.store().read().unwrap();
        ["receipt_floor", "log_floor"].map(|name| number(&read, name).unwrap())
    }
    fn sound(graph: &Graph<Memory>) {
        assert_eq!(inspect(graph, true).unwrap().problems, Vec::<String>::new());
    }

    #[test]
    fn nothing_goes_before_there_is_enough_to_go() {
        let graph = graph();
        send(&graph, &request(1_000, 1, 1_000)).unwrap();
        let next = 1_000 + WINDOW + SLACK - 1;
        send(&graph, &request(next, 2, next as i64)).unwrap();
        // The schema was made at 0. Its log entry goes, and the first write's with it.
        assert_eq!(graph.prune(&windows(next as i64, 10)), Ok(2));
        assert_eq!(floors(&graph), [0, 3]);
        send(&graph, &request(next + 1, 3, next as i64 + 1)).unwrap();
        assert_eq!(graph.prune(&windows(next as i64 + 1, 10)), Ok(1));
        assert_eq!(floors(&graph), [1_000 + SLACK, 3]);
        sound(&graph);
        let again = send(&graph, &request(1_000, 1, 1_000));
        assert_eq!(again, Err(Error::Expired));
    }

    #[test]
    fn a_batch_is_all_that_goes_at_once() {
        let graph = graph();
        for n in 0..7 {
            send(&graph, &request(1_000 + u64::from(n), n, 1_000)).unwrap();
        }
        let now = 2 * WINDOW;
        send(&graph, &request(now, 9, now as i64)).unwrap();
        let mut gone = Vec::new();
        for _ in 0..4 {
            gone.push(graph.prune(&windows(now as i64, 3)).unwrap());
            // Refused at once, although its receipt may still be there.
            let last = graph.read().unwrap().known(&request(1_006, 6, 0));
            assert_eq!(last, Err(Error::Expired));
            sound(&graph);
        }
        // Seven receipts, and eight entries: that of the schema too.
        assert_eq!(gone, [6, 6, 3, 0]);
    }

    #[test]
    fn the_newest_receipt_is_found_wherever_it_is() {
        let mut seed = 7_u64;
        let mut roll = |sides: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % sides
        };
        for _ in 0..300 {
            let graph = graph();
            let times: BTreeSet<u64> = (0..=roll(12)).map(|_| 1 + roll(50)).collect();
            for (n, time) in times.iter().enumerate() {
                graph.fence(&request(*time, n as u8, 0)).unwrap();
            }
            let read = graph.store().read().unwrap();
            let oldest = *times.first().unwrap();
            for now in oldest..60 {
                let wanted = now.min(*times.last().unwrap());
                assert_eq!(newest(&read, oldest, now), Ok(wanted), "{times:?} {now}");
            }
        }
    }

    #[test]
    fn a_clock_that_was_wrong_neither_empties_the_log_nor_keeps_it_for_ever() {
        let graph = graph();
        let mut n = 0;
        let mut add = |time: i64| {
            n += 1;
            send(&graph, &request(1_000_000 + u64::from(n), n, time)).unwrap();
        };
        add(1_000);
        // Far ahead: nothing goes, because the newest entry is not older than it was.
        assert_eq!(graph.prune(&windows(i64::MAX, 1000)), Ok(0));
        // Two commits dated in the future, and then the clock is right again.
        add(900_000_000);
        add(900_000_000);
        for step in 0..150 {
            add(2_000 + step);
        }
        let now = 2_000 + 2 * WINDOW as i64;
        // Looked at again and again while more commits come.
        for step in 0..100 {
            add(now + step);
            graph.prune(&windows(now + step, 1000)).unwrap();
        }
        // All 154 old ones are gone, and none of the 100 new ones.
        assert_eq!(floors(&graph)[1], 155);
        sound(&graph);
    }

    #[test]
    fn a_fence_says_no_for_ever_and_only_to_its_owner() {
        let graph = graph();
        let one = request(5, 1, 0);
        assert_eq!(graph.fence(&one), Ok(None));
        assert_eq!(graph.fence(&one), Ok(None));
        assert_eq!(send(&graph, &one), Err(Error::Fenced));
        let other = Request {
            principal: "you".to_owned(),
            ..one
        };
        assert_eq!(graph.fence(&other), Err(Error::Conflict));
        assert_eq!(send(&graph, &other), Err(Error::Conflict));
        let two = request(6, 2, 0);
        let receipt = send(&graph, &two).unwrap();
        assert_eq!(graph.fence(&two), Ok(Some(receipt)));
        sound(&graph);
    }
}

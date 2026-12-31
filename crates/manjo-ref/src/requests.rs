//! When a request ID may be used (RFC-0004 §3), and what became of it (§6, §7).
//!
//! The oracle reads no clock: the caller says what time it is. Until it does,
//! no request is too old or too new.

use std::collections::BTreeSet;

use manjo_mql::{Code, Diagnostic, Span};

use crate::Receipt;
use crate::database::Database;
use crate::read::error;

/// How far ahead of the server a client's clock may run.
const AHEAD: u64 = 5 * 60 * 1000;
/// How long a receipt is kept.
pub(crate) const RETENTION: u64 = 24 * 60 * 60 * 1000;

/// What became of a write (RFC-0004 §6). A single-threaded oracle has no write
/// that is still `pending`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// It committed, and this is its receipt.
    Committed(Box<Receipt>),
    /// It did not, and is now fenced so that it never will.
    NotCommitted,
    /// The ID is invalid or too old to say.
    Unknown,
}

/// Lower case, or `None` if the text is not a UUIDv7.
fn canonical(text: &str) -> Option<String> {
    let text = text.to_ascii_lowercase();
    let shape = text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'7',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => b.is_ascii_hexdigit(),
        });
    shape.then_some(text)
}

/// The millisecond time a canonical ID starts with.
pub(crate) fn millis(id: &str) -> u64 {
    let hex: String = id.chars().filter(|c| *c != '-').take(12).collect();
    u64::from_str_radix(&hex, 16).unwrap_or(0)
}

impl Database {
    /// Sets the server clock, in milliseconds since 1970. Request IDs are then
    /// refused when they are too old or too far ahead.
    pub fn set_time(&mut self, now: u64) {
        self.now = Some(now);
    }

    /// The canonical form of an ID that may still be used.
    pub(crate) fn admit(&self, request_id: &str) -> Result<String, Diagnostic> {
        let refuse = |code, message: &str| Err(error(code, Span::default(), message));
        let Some(id) = canonical(request_id) else {
            return refuse(
                Code::InvalidRequestId,
                "a request ID is a UUID of version 7",
            );
        };
        let made = millis(&id);
        if self.now.is_some_and(|now| made > now.saturating_add(AHEAD)) {
            return refuse(
                Code::InvalidRequestId,
                "the request ID is dated in the future",
            );
        }
        let too_old = self
            .now
            .is_some_and(|now| made < now.saturating_sub(RETENTION));
        if too_old || self.receipt_floor.is_some_and(|floor| made <= floor) {
            let message = "this request ID has expired; check the data, then use a new one";
            return refuse(Code::RequestExpired, message);
        }
        Ok(id)
    }

    /// Asks whether a write committed. If it did not, a later copy of it is
    /// refused.
    pub fn lookup(&mut self, request_id: &str) -> Lookup {
        let Ok(id) = self.admit(request_id) else {
            return Lookup::Unknown;
        };
        if let Some((_, receipt)) = self.receipts.get(&id) {
            return Lookup::Committed(Box::new(receipt.clone()));
        }
        self.newest = self.newest.max(Some(millis(&id)));
        self.fences.insert(id);
        Lookup::NotCommitted
    }

    /// Notes a request that is no document, such as a migration. It has a receipt too,
    /// which nobody asks for. It can be the newest, and it gets old.
    pub fn note_request(&mut self, made: u64) {
        self.newest = self.newest.max(Some(made));
        let (high, low, n) = (made >> 16, made & 0xffff, self.fences.len());
        let id = format!("{high:08x}-{low:04x}-7fff-bfff-{n:012x}");
        self.fences.insert(id);
    }

    /// The time at or before which request IDs are refused.
    pub fn receipt_floor(&self) -> Option<u64> {
        self.receipt_floor
    }

    /// Removes up to `batch` of the oldest receipts and fences that are past retention,
    /// and returns how many. If there are any, all requests of their time are refused
    /// from now on. The cutoff follows the earlier of the clock and the newest receipt,
    /// so a clock that jumps ahead expires no real request.
    pub fn prune(&mut self, batch: usize) -> usize {
        let Some(newest) = self.newest else {
            return 0;
        };
        let now = self.now.unwrap_or(newest);
        let cutoff = now.min(newest).saturating_sub(RETENTION);
        // IDs are lower-case hex, so they sort by time.
        let kept: BTreeSet<&String> = self.receipts.keys().chain(&self.fences).collect();
        let expired = kept.into_iter().take_while(|id| millis(id) <= cutoff);
        let expired: Vec<String> = expired.take(batch).cloned().collect();
        for id in &expired {
            self.receipts.remove(id);
            self.fences.remove(id);
        }
        if !expired.is_empty() {
            self.receipt_floor = self.receipt_floor.max(Some(cutoff));
        }
        expired.len()
    }
}

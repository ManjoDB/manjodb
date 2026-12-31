//! The requests that are being handled now (RFC-0004 §4). Whoever sends one again
//! meanwhile waits for what becomes of the first, and not for a turn to write.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

type Id = [u8; 16];

#[derive(Debug, Default)]
pub(crate) struct Flights {
    /// The fingerprint of each request, by its ID.
    up: Mutex<HashMap<Id, [u8; 32]>>,
    landed: Condvar,
}

/// A request on its way. Dropping it lets the others go on, after a panic too.
#[derive(Debug)]
pub(crate) struct Flight<'f> {
    flights: &'f Flights,
    id: Id,
}

/// Why a request cannot go on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Held {
    /// The same one has not landed in time.
    Late,
    /// Another one with this ID is up.
    Other,
}

impl Flights {
    fn up(&self) -> MutexGuard<'_, HashMap<Id, [u8; 32]>> {
        self.up.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until no request with this ID is up, or gives up.
    fn landed(
        &self,
        id: &Id,
        until: Instant,
        waits: impl Fn(&[u8; 32]) -> bool,
    ) -> Result<MutexGuard<'_, HashMap<Id, [u8; 32]>>, Held> {
        let mut up = self.up();
        while let Some(fingerprint) = up.get(id) {
            if !waits(fingerprint) {
                return Err(Held::Other);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Held::Late);
            }
            let woken = self.landed.wait_timeout(up, left);
            up = woken.unwrap_or_else(PoisonError::into_inner).0;
        }
        Ok(up)
    }

    /// Starts a request, once an equal one that is up has landed.
    pub fn start(&self, id: Id, fingerprint: [u8; 32], until: Instant) -> Result<Flight<'_>, Held> {
        let mut up = self.landed(&id, until, |other| *other == fingerprint)?;
        up.insert(id, fingerprint);
        Ok(Flight { flights: self, id })
    }

    /// Waits until a request has landed. `false` if it does not in time.
    pub fn wait(&self, id: &Id, until: Instant) -> bool {
        self.landed(id, until, |_| true).is_ok()
    }

    /// Whether a request is up.
    pub fn has(&self, id: &Id) -> bool {
        self.up().contains_key(id)
    }
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        self.flights.up().remove(&self.id);
        self.flights.landed.notify_all();
    }
}

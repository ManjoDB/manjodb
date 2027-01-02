//! What one request may use, beside what every request may (RFC-0012 §5).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use manjo_graph::Request;

use crate::database::{Database, PRINCIPAL};
use crate::error::{Code, Error, Result};
use crate::queue::Turn;

/// Stops a request that runs on another thread. Copies stop the same one.
///
/// A read ends within a few thousand steps. A write ends, and changes nothing, unless it
/// has begun to commit.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    /// Stops it. That cannot be taken back.
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether it was stopped.
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Memory that several requests share (RFC-0012 §5). A search takes from it as it grows,
/// and gives all of it back when it ends.
#[derive(Clone, Debug)]
pub struct Memory(Arc<AtomicUsize>);

/// How much a search takes at a time.
const PORTION: usize = 1 << 20;

impl Memory {
    /// This many bytes, to begin with.
    pub fn new(bytes: usize) -> Self {
        Self(Arc::new(AtomicUsize::new(bytes)))
    }

    /// How many bytes nobody has taken.
    pub fn left(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

/// What one search has taken.
#[derive(Debug)]
pub(crate) struct Taken {
    from: Option<Memory>,
    bytes: usize,
}

impl Taken {
    /// Makes sure that it has this much.
    pub fn grow(&mut self, bytes: usize) -> Result {
        let Some(memory) = &self.from else {
            return Ok(());
        };
        while self.bytes < bytes {
            let taken = memory
                .0
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                    left.checked_sub(PORTION)
                });
            if taken.is_err() {
                let message = "other searches use the memory that there is";
                return Err(Error::new(Code::Overloaded, message));
            }
            self.bytes += PORTION;
        }
        Ok(())
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        if let Some(memory) = &self.from {
            memory.0.fetch_add(self.bytes, Ordering::Relaxed);
        }
    }
}

/// The bounds of one request. They can only be narrower than the
/// [`Options`](crate::Options) of the database.
#[derive(Clone, Debug, Default)]
pub struct Bounds {
    /// When it has to be finished. Waiting counts.
    pub until: Option<Instant>,
    /// How many edges it may look at.
    pub examined_edges: Option<u64>,
    /// Stops it from another thread.
    pub stop: Option<Stop>,
    /// Where a search along paths takes its memory. `None` is without a limit.
    pub memory: Option<Memory>,
    /// Who asks. A receipt belongs to whoever wrote, and the log names them. `None`
    /// is a program that uses the database itself, and is called `local`.
    pub principal: Option<String>,
}

/// A database as one request sees it. See [`Database::within`].
#[derive(Debug)]
pub struct Within<'d> {
    pub(crate) db: &'d Database,
    pub(crate) bounds: Bounds,
}

impl Database {
    /// The same database for one request, with bounds of its own.
    ///
    /// ```
    /// # use manjo_engine::{Bounds, Database, Error, Stop};
    /// # let db = Database::open_in_memory()?;
    /// # db.push(r#"{"format": 1, "nodeTypes": {"Service": {}}}"#, false)?;
    /// let stop = Stop::default();
    /// let bounds = Bounds { stop: Some(stop.clone()), ..Bounds::default() };
    /// // Another thread can do this at any time.
    /// stop.stop();
    /// let write = "write\n  add s: Service\nend";
    /// let stopped = db.within(bounds).dry_run(write, &[].into());
    /// assert_eq!(stopped.unwrap_err().code.name(), "cancelled");
    /// # Ok::<(), Error>(())
    /// ```
    pub fn within(&self, bounds: Bounds) -> Within<'_> {
        Within { db: self, bounds }
    }

    /// Without bounds of its own.
    pub(crate) fn freely(&self) -> Within<'_> {
        self.within(Bounds::default())
    }
}

impl<'d> Within<'d> {
    /// Watches the clock and the stop from now on, for at most this long.
    pub(crate) fn watch(&self, time: Duration) -> Watch {
        let until = after(time);
        Watch {
            until: self.bounds.until.map_or(until, |own| own.min(until)),
            stop: self.bounds.stop.clone(),
        }
    }

    pub(crate) fn memory(&self) -> Taken {
        Taken {
            from: self.bounds.memory.clone(),
            bytes: 0,
        }
    }

    /// Waits for a turn to write.
    pub(crate) fn turn(&self) -> Result<Turn<'d>> {
        let wait = self.db.options.writer_wait;
        let watch = self.watch(wait);
        self.db.queue.wait(&watch).ok_or_else(|| {
            if watch.is_stopped() {
                return cancelled();
            }
            let message = "other writes have taken longer than this one could wait";
            Error::new(Code::WriterBusy, message)
        })
    }

    pub(crate) fn request(&self, id: [u8; 16], fingerprint: [u8; 32]) -> Request {
        let principal = self.bounds.principal.as_deref().unwrap_or(PRINCIPAL);
        Request {
            id,
            fingerprint,
            principal: principal.to_owned(),
            time: self.db.options.clock.now(),
        }
    }

    /// How many edges it may look at, if others may look at `most`.
    pub(crate) fn edges(&self, most: u64) -> u64 {
        self.bounds.examined_edges.map_or(most, |own| own.min(most))
    }
}

/// Whether a request can go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Going {
    On,
    Late,
    Stopped,
}

/// The clock and the stop of one request.
#[derive(Clone, Debug)]
pub(crate) struct Watch {
    pub until: Instant,
    pub stop: Option<Stop>,
}

impl Watch {
    pub fn look(&self) -> Going {
        if self.is_stopped() {
            return Going::Stopped;
        }
        match Instant::now() >= self.until {
            true => Going::Late,
            false => Going::On,
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.as_ref().is_some_and(Stop::is_stopped)
    }

    /// How long to sleep before looking again, or `None` if the time is over. Whoever
    /// can be stopped looks up now and then, because nothing wakes them for that.
    pub fn nap(&self) -> Option<Duration> {
        let left = self.until.saturating_duration_since(Instant::now());
        let nap = match self.stop {
            Some(_) => left.min(Duration::from_millis(20)),
            None => left,
        };
        (!left.is_zero() && !self.is_stopped()).then_some(nap)
    }
}

/// The error of a request that was stopped.
pub(crate) fn cancelled() -> Error {
    Error::new(Code::Cancelled, "the request was cancelled")
}

/// The moment after this long. "For ever" has no moment, and is a year here.
pub(crate) fn after(wait: Duration) -> Instant {
    let year = Duration::from_secs(365 * 24 * 60 * 60);
    Instant::now() + wait.min(year)
}

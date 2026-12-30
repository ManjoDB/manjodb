//! The key-value store under the graph layer (plan §10.1): bytes to bytes, in
//! key order, with snapshots for readers and one writer at a time.
//!
//! The graph layer uses nothing else, so the library behind it can be replaced.

use std::fmt;

#[cfg(any(test, feature = "contract"))]
pub mod contract;
mod memory;

pub use memory::Memory;

/// The longest key a store has to take. The longest key of RFC-0001 is 493 bytes,
/// and some libraries take no more than this.
pub const KEY_BYTES: usize = 511;

/// Why a store could not do something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A key or value has a size the store does not take. Nothing was changed.
    Size(String),
    /// The disk or the store is full. The transaction cannot commit. Reads go
    /// on, and so do writes, once there is space.
    Full,
    /// Writes cannot go on after a full disk before older snapshots are dropped.
    /// Nothing was changed.
    Busy,
    /// Reading or writing failed. The transaction cannot commit.
    Io(String),
    /// The commit itself failed, so the write may or may not have happened.
    /// Reopen the store to find out.
    Uncertain(String),
    /// An earlier failure stopped the store. It must be reopened.
    Reopen,
    /// The stored bytes are damaged.
    Corrupt(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size(what) => f.write_str(what),
            Self::Full => f.write_str("the store is full"),
            Self::Busy => f.write_str("older snapshots hold up the store after a full disk"),
            Self::Io(what) => write!(f, "the storage failed: {what}"),
            Self::Uncertain(what) => write!(f, "the commit failed, and may have happened: {what}"),
            Self::Reopen => f.write_str("the store stopped after a failure; reopen it"),
            Self::Corrupt(what) => write!(f, "the stored data is damaged: {what}"),
        }
    }
}

impl std::error::Error for Error {}

/// The result of an operation on a store.
pub type Result<T = (), E = Error> = std::result::Result<T, E>;

/// Refuses a key that some store would not take, so that all behave alike.
///
/// # Errors
///
/// [`Error::Size`] for an empty key, or one over [`KEY_BYTES`].
pub fn check_key(key: &[u8]) -> Result {
    if key.is_empty() || key.len() > KEY_BYTES {
        let message = format!("a key has 1 to {KEY_BYTES} bytes, not {}", key.len());
        return Err(Error::Size(message));
    }
    Ok(())
}

/// Ordered bytes that can be read.
pub trait Read {
    /// Bytes in the store, borrowed where the library allows it.
    type Bytes<'t>: AsRef<[u8]>
    where
        Self: 't;
    /// The entries of a range.
    type Entries<'t>: Iterator<Item = Result<(Self::Bytes<'t>, Self::Bytes<'t>)>>
    where
        Self: 't;

    /// The value of a key.
    ///
    /// # Errors
    ///
    /// Any error but [`Error::Uncertain`].
    fn get(&self, key: &[u8]) -> Result<Option<Self::Bytes<'_>>>;

    /// The entries from one key up to, and not including, another, in ascending
    /// order of the key's bytes. Without `to`, it goes to the end. A range that
    /// ends before it starts is empty.
    ///
    /// # Errors
    ///
    /// Any error but [`Error::Uncertain`]. An entry can also be an error, and
    /// then nothing follows it.
    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Self::Entries<'_>>;
}

/// The one write transaction. It reads its own changes.
pub trait Write: Read {
    /// Sets the value of a key.
    ///
    /// # Errors
    ///
    /// [`Error::Size`] changes nothing. After any other error, the transaction
    /// must be given up: return the error from the closure.
    fn put(&mut self, key: &[u8], value: &[u8]) -> Result;

    /// Removes a key. Removing one that is not there does nothing.
    ///
    /// # Errors
    ///
    /// As for [`Write::put`].
    fn delete(&mut self, key: &[u8]) -> Result;
}

/// A store that can be shared between threads.
pub trait Store: Send + Sync {
    /// A snapshot.
    type Reader<'s>: Read
    where
        Self: 's;
    /// The write transaction.
    type Writer<'t>: Write;

    /// The latest committed state. It does not change while it is held, and it
    /// neither waits for a writer nor holds one up.
    ///
    /// # Errors
    ///
    /// Any error but [`Error::Uncertain`].
    fn read(&self) -> Result<Self::Reader<'_>>;

    /// Runs `work` in a write transaction, after any other writer has finished.
    ///
    /// `Ok` means that the changes are committed and will survive a crash or a
    /// power cut. If `work` fails or panics, nothing is changed. `work` must not
    /// call `write` again: it would wait for itself.
    ///
    /// # Errors
    ///
    /// The error of `work`, or of the store. Only [`Error::Uncertain`] leaves
    /// open whether the changes were committed.
    fn write<T, E: From<Error>>(
        &self,
        work: impl FnOnce(&mut Self::Writer<'_>) -> Result<T, E>,
    ) -> Result<T, E>;
}

impl<S: Store> Store for &S {
    type Reader<'s>
        = S::Reader<'s>
    where
        Self: 's;
    type Writer<'t> = S::Writer<'t>;

    fn read(&self) -> Result<Self::Reader<'_>> {
        (**self).read()
    }

    fn write<T, E: From<Error>>(
        &self,
        work: impl FnOnce(&mut Self::Writer<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        (**self).write(work)
    }
}

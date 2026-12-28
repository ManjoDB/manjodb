//! The store of `manjo-graph` on LMDB, in a folder.
//!
//! LMDB maps its file into memory and hands out slices of it, with no checksums.
//! So a damaged or meddled-with file is a danger to the whole process, and not
//! only a wrong answer. What this crate can rule out, it does; see
//! [`Lmdb::open`].

use std::fs::{File, TryLockError};
use std::io;
use std::ops::Bound;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use heed::types::Bytes;
use heed::{
    CommitOrAbort, Database, Env, EnvOpenOptions, MdbError, RoRange, RoTxn, RwTxn, WithoutTls,
};
use manjo_graph::store::{Error, KEY_BYTES, Read, Result, Store, Write, check_key};

/// Snapshots that can be held at once. LMDB's default is 126.
const READERS: u32 = 1024;
/// The name LMDB gives its file.
const DATA: &str = "data.mdb";
/// A limit must be a multiple of the page size, which is at most this.
const PAGE: usize = 64 * 1024;

type Table<'t> = Database<'t, Bytes, Bytes>;

/// A store in an LMDB folder.
#[derive(Debug)]
pub struct Lmdb {
    env: Env<WithoutTls>,
    /// Set when a commit failed. LMDB itself would go on.
    stopped: AtomicBool,
    /// Held until after `env` has closed: fields are dropped in order.
    _lock: File,
}

/// A snapshot of an [`Lmdb`].
pub struct Reader<'s> {
    transaction: RoTxn<'s, WithoutTls>,
    table: Table<'s>,
}

/// The write transaction of an [`Lmdb`].
pub struct Writer<'t> {
    transaction: RwTxn<'t>,
    table: Table<'t>,
}

/// The entries of a range.
pub struct Entries<'t>(Option<RoRange<'t, Bytes, Bytes>>);

impl<'t> Iterator for Entries<'t> {
    type Item = Result<(&'t [u8], &'t [u8])>;

    fn next(&mut self) -> Option<Self::Item> {
        let entry = self.0.as_mut()?.next()?;
        if entry.is_err() {
            self.0 = None;
        }
        Some(entry.map_err(failure))
    }
}

fn get<'t>(
    table: &Table<'_>,
    transaction: &'t RoTxn<'_, WithoutTls>,
    key: &[u8],
) -> Result<Option<&'t [u8]>> {
    // LMDB fails on a size it does not take. No such key is in the store.
    if check_key(key).is_err() {
        return Ok(None);
    }
    table.get(transaction, key).map_err(failure)
}

fn range<'t>(
    table: &Table<'_>,
    transaction: &'t RoTxn<'_, WithoutTls>,
    from: &[u8],
    to: Option<&[u8]>,
) -> Result<Entries<'t>> {
    if to.is_some_and(|to| to <= from) {
        return Ok(Entries(None));
    }
    // LMDB takes no bound of a size that a key cannot have. A longer one falls
    // just after its first bytes.
    let from = match from.get(..KEY_BYTES) {
        _ if from.is_empty() => Bound::Unbounded,
        Some(start) if from.len() > KEY_BYTES => Bound::Excluded(start),
        _ => Bound::Included(from),
    };
    let to = match to {
        None => Bound::Unbounded,
        Some(to) if to.len() > KEY_BYTES => Bound::Included(&to[..KEY_BYTES]),
        Some(to) => Bound::Excluded(to),
    };
    let entries = table.range(transaction, &(from, to)).map_err(failure)?;
    Ok(Entries(Some(entries)))
}

impl Read for Reader<'_> {
    type Bytes<'t>
        = &'t [u8]
    where
        Self: 't;
    type Entries<'t>
        = Entries<'t>
    where
        Self: 't;

    fn get(&self, key: &[u8]) -> Result<Option<&[u8]>> {
        get(&self.table, &self.transaction, key)
    }

    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Entries<'_>> {
        range(&self.table, &self.transaction, from, to)
    }
}

impl Read for Writer<'_> {
    type Bytes<'t>
        = &'t [u8]
    where
        Self: 't;
    type Entries<'t>
        = Entries<'t>
    where
        Self: 't;

    fn get(&self, key: &[u8]) -> Result<Option<&[u8]>> {
        get(&self.table, &self.transaction, key)
    }

    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Entries<'_>> {
        range(&self.table, &self.transaction, from, to)
    }
}

impl Write for Writer<'_> {
    fn put(&mut self, key: &[u8], value: &[u8]) -> Result {
        check_key(key)?;
        let done = self.table.put(&mut self.transaction, key, value);
        done.map_err(failure)
    }

    fn delete(&mut self, key: &[u8]) -> Result {
        if check_key(key).is_err() {
            return Ok(());
        }
        let done = self.table.delete(&mut self.transaction, key);
        done.map(drop).map_err(failure)
    }
}

impl Lmdb {
    /// Opens the store in this folder, or makes a new one, which may grow to
    /// `limit` bytes. The limit takes address space, not disk space. If the store
    /// is already larger, it stays as it is.
    ///
    /// Only this crate may touch the files while the store is open. A lock file
    /// keeps out other programs that use this crate, but nothing keeps out a
    /// program that ignores it.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if the files cannot be used or the store is open elsewhere,
    /// and [`Error::Corrupt`] if they are not an LMDB store.
    pub fn open(folder: impl AsRef<Path>, limit: usize) -> Result<Self> {
        let folder = folder.as_ref();
        let io = |error: io::Error| Error::Io(error.to_string());
        std::fs::create_dir_all(folder).map_err(io)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("manjo.lock"))
            .map_err(io)?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Error::Io("the store is already open".to_owned()),
            TryLockError::Error(error) => io(error),
        })?;

        make(folder, limit)?;
        let mut options = EnvOpenOptions::new().read_txn_without_tls();
        options.map_size(pages(limit)).max_readers(READERS);
        // SAFETY: the mapped file must not change except through LMDB. The lock
        // above keeps out every other user of this crate until `env` is closed,
        // and no flag that weakens LMDB's own locking is set. A program that
        // ignores the lock, or damage to the file, is outside what can be checked
        // here; the documentation says so.
        let env = unsafe { options.open(folder) }.map_err(failure)?;
        flush_names(folder).map_err(io)?;
        Ok(Self {
            env,
            stopped: AtomicBool::new(false),
            _lock: lock,
        })
    }

    /// Raises the limit to this many bytes. It needs the store to itself, so
    /// there can be no snapshot or write at the time:
    ///
    /// ```compile_fail,E0502
    /// use manjo_graph::store::{Read, Store};
    ///
    /// fn wrong(store: &mut manjo_store_lmdb::Lmdb) {
    ///     let snapshot = store.read().unwrap();
    ///     store.grow(1 << 30).unwrap();
    ///     let _ = snapshot.get(b"key");
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if the address space cannot be had. The store must then be
    /// reopened.
    pub fn grow(&mut self, limit: usize) -> Result {
        // SAFETY: no transaction may be open. Each one borrows `self`, and this
        // borrows it exclusively. `env` is never cloned or given out.
        let done = unsafe { self.env.resize(pages(limit)) };
        done.map_err(|error| {
            self.stopped.store(true, Ordering::SeqCst);
            failure(error)
        })
    }

    /// The one table LMDB always has. Its handle borrows `env`, so it cannot be
    /// kept beside it, and heed gives it out only through a transaction.
    fn table(&self) -> Result<Table<'_>> {
        let transaction = self.env.read_txn().map_err(failure)?;
        let opened = self
            .env
            .open_databases_and_commit(transaction, |opener, transaction| {
                let table = opener.open_database(transaction, None)?;
                Ok::<_, heed::Error>(CommitOrAbort::<_, ()>::Commit(table))
            });
        let table = opened.map_err(failure)?.unwrap_commit();
        table.ok_or_else(|| Error::Corrupt("the main table is missing".to_owned()))
    }

    fn running(&self) -> Result {
        match self.stopped.load(Ordering::SeqCst) {
            true => Err(Error::Reopen),
            false => Ok(()),
        }
    }
}

impl Store for Lmdb {
    type Reader<'s> = Reader<'s>;
    type Writer<'t> = Writer<'t>;

    fn read(&self) -> Result<Reader<'_>> {
        self.running()?;
        let table = self.table()?;
        let transaction = self.env.read_txn().map_err(failure)?;
        Ok(Reader { transaction, table })
    }

    fn write<T, E: From<Error>>(
        &self,
        work: impl FnOnce(&mut Writer<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let table = self.table()?;
        let transaction = self.env.write_txn().map_err(failure)?;
        // Checked once it is this writer's turn: the one before may have failed.
        self.running()?;
        let mut writer = Writer { transaction, table };
        // Dropping the transaction, on an error or a panic, gives it up.
        let result = work(&mut writer)?;
        writer.transaction.commit().map_err(|error| match error {
            // LMDB finds these out before it writes the first page.
            heed::Error::Mdb(MdbError::MapFull | MdbError::BadTxn) => failure(error),
            _ => {
                self.stopped.store(true, Ordering::SeqCst);
                Error::Uncertain(error.to_string())
            }
        })?;
        Ok(result)
    }
}

/// Makes the data file if there is none, whole or not at all.
///
/// LMDB starts a new file with one write. If only part of it reaches the disk,
/// which happens when the disk is full, LMDB refuses that file for ever. So the
/// file is made in a folder of its own, and moved when it is complete. The caller
/// holds the lock.
fn make(folder: &Path, limit: usize) -> Result {
    let io = |error: io::Error| Error::Io(error.to_string());
    let data = folder.join(DATA);
    if data.try_exists().map_err(io)? {
        return Ok(());
    }
    let new = folder.join("new");
    // What an earlier crash left.
    if new.try_exists().map_err(io)? {
        std::fs::remove_dir_all(&new).map_err(io)?;
    }
    std::fs::create_dir(&new).map_err(io)?;
    let mut options = EnvOpenOptions::new().read_txn_without_tls();
    options.map_size(pages(limit));
    // SAFETY: as in `Lmdb::open`. The caller holds the lock, and this folder was
    // made just now.
    let env = unsafe { options.open(&new) }.map_err(failure)?;
    drop(env);
    let made = File::options().write(true).open(new.join(DATA));
    made.and_then(|file| file.sync_all()).map_err(io)?;
    std::fs::rename(new.join(DATA), data).map_err(io)?;
    std::fs::remove_dir_all(&new).map_err(io)
}

/// Makes the names of the files, and of the folder itself, survive a power cut.
/// LMDB does not. Windows has no call for it, and its file systems keep a journal
/// of names.
fn flush_names(folder: &Path) -> io::Result<()> {
    if cfg!(unix) {
        let folder = folder.canonicalize()?;
        File::open(&folder)?.sync_all()?;
        if let Some(parent) = folder.parent() {
            File::open(parent)?.sync_all()?;
        }
    }
    Ok(())
}

fn pages(limit: usize) -> usize {
    limit.max(PAGE).div_ceil(PAGE).saturating_mul(PAGE)
}

fn failure(error: heed::Error) -> Error {
    match error {
        heed::Error::Mdb(MdbError::MapFull) => Error::Full,
        heed::Error::Io(io) if io.kind() == io::ErrorKind::StorageFull => Error::Full,
        heed::Error::Mdb(MdbError::Panic) => Error::Reopen,
        heed::Error::Mdb(
            MdbError::Corrupted
            | MdbError::PageNotFound
            | MdbError::Invalid
            | MdbError::VersionMismatch,
        ) => Error::Corrupt(error.to_string()),
        other => Error::Io(other.to_string()),
    }
}

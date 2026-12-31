//! The store of `manjo-graph` on redb, in one file.
//!
//! A program that goes on running can go on using it after a failure
//! (RFC-0004 §9):
//!
//! - **A full disk** refuses the write. Reads go on, and the next write works
//!   once there is space. Mostly redb never hears of it (see `disk`). If the disk
//!   fills up while redb commits, the file has to be opened again, which the
//!   store does by itself when no older snapshot is left. That reads the whole
//!   file, and reads and writes wait for it.
//! - **A failed flush or an uncertain commit** stops writes until the program
//!   opens the store again.
//! - **A panic inside redb,** which damaged pages can cause, is reported as
//!   damage, and stops writes. This needs a program that unwinds on a panic. The
//!   program's panic hook still sees it, and by default prints it.

mod disk;

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::fs::{File, TryLockError};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, TryLockError as Taken};

use manjo_graph::store::{Error, Read, Result, Store, Write, check_key};
use redb::backends::InMemoryBackend;
use redb::{
    AccessGuard, BackendError, CommitError, Database, DatabaseError, ReadOnlyTable,
    ReadableDatabase, ReadableTable, StorageBackend, StorageError, Table, TableDefinition,
    TableError, TransactionError, WriteTransaction,
};

use disk::Disk;

type Bytes = &'static [u8];

/// Everything is in one table: the graph layer's keys start with their family.
const TABLE: TableDefinition<Bytes, Bytes> = TableDefinition::new("manjo");

/// How many bytes of a file to keep in memory, if nobody says. It is what redb does by
/// itself.
pub const CACHE: usize = 1 << 30;

/// A store in a redb file.
pub struct Redb {
    /// Opens the file again.
    open: Box<dyn Fn() -> Result<Disk> + Send + Sync>,
    /// `None` after it could not be opened again.
    now: RwLock<Option<Arc<Opened>>>,
    writing: Mutex<()>,
    /// How many bytes of the file to keep in memory.
    cache: usize,
    quick_repair: bool,
}

/// redb, from one opening of the file to the next.
struct Opened {
    /// Only `None` while it is dropped.
    database: Option<Database>,
    disk: Disk,
    /// The worst that has happened: one of the constants below.
    state: AtomicU8,
}

/// Nothing has happened.
const WELL: u8 = 0;
/// The disk was full, and redb may refuse all work since.
const FULL: u8 = 1;
/// No more writes until the program opens the store again.
const STOPPED: u8 = 2;

/// A snapshot of a [`Redb`].
pub struct Reader {
    table: ReadOnlyTable<Bytes, Bytes>,
    // After the table, which is dropped first.
    opened: Arc<Opened>,
}

/// The write transaction of a [`Redb`].
pub struct Writer<'t> {
    table: Table<'t, Bytes, Bytes>,
    opened: &'t Opened,
    failed: RefCell<Option<Error>>,
}

/// A key or value, in redb's page cache.
pub struct Guard<'t>(AccessGuard<'t, Bytes>);

/// The entries of a range.
pub struct Entries<'t> {
    range: Option<redb::Range<'t, Bytes, Bytes>>,
    watch: Watch<'t>,
}

/// Where a failure is written down.
#[derive(Clone, Copy)]
struct Watch<'t> {
    opened: &'t Opened,
    /// For a writer: its first failure is its answer from then on.
    failed: Option<&'t RefCell<Option<Error>>>,
}

impl Watch<'_> {
    /// Does something in redb. A panic is an answer like any other.
    fn call<T>(self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        if let Some(failed) = self.failed.and_then(|failed| failed.borrow().clone()) {
            return Err(failed);
        }
        let done = guarded(work).and_then(|done| match self.failed {
            Some(_) if self.opened.disk.is_short() => Err(Error::Full),
            _ => Ok(done),
        });
        done.map_err(|error| {
            let error = self.opened.note(error);
            if let (Some(failed), false) = (self.failed, matches!(error, Error::Size(_))) {
                *failed.borrow_mut() = Some(error.clone());
            }
            error
        })
    }
}

fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|panic| Err(panicked(&*panic)))
}

fn panicked(panic: &(dyn Any + Send)) -> Error {
    let text = panic.downcast_ref::<String>().map(String::as_str);
    let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
    Error::Corrupt(format!("redb panicked: {}", text.unwrap_or("no message")))
}

impl<'t> Guard<'t> {
    /// Looks at the bytes once here, where a panic is caught.
    fn new(guard: AccessGuard<'t, Bytes>) -> Self {
        guard.value();
        Self(guard)
    }
}

impl AsRef<[u8]> for Guard<'_> {
    fn as_ref(&self) -> &[u8] {
        self.0.value()
    }
}

impl<'t> Iterator for Entries<'t> {
    type Item = Result<(Guard<'t>, Guard<'t>)>;

    fn next(&mut self) -> Option<Self::Item> {
        let range = self.range.as_mut()?;
        let entry = self.watch.call(|| match range.next() {
            None => Ok(None),
            Some(Ok((key, value))) => Ok(Some((Guard::new(key), Guard::new(value)))),
            Some(Err(error)) => Err(storage(error)),
        });
        if !matches!(entry, Ok(Some(_))) {
            self.range = None;
        }
        entry.transpose()
    }
}

fn get<'t>(
    table: &'t impl ReadableTable<Bytes, Bytes>,
    watch: Watch<'t>,
    key: &[u8],
) -> Result<Option<Guard<'t>>> {
    watch.call(|| Ok(table.get(key).map_err(storage)?.map(Guard::new)))
}

fn range<'t>(
    table: &'t impl ReadableTable<Bytes, Bytes>,
    watch: Watch<'t>,
    from: &[u8],
    to: Option<&[u8]>,
) -> Result<Entries<'t>> {
    let range = watch.call(|| {
        let range = match to {
            Some(to) if to <= from => return Ok(None),
            Some(to) => table.range(from..to),
            None => table.range(from..),
        };
        range.map(Some).map_err(storage)
    })?;
    Ok(Entries { range, watch })
}

impl Reader {
    fn watch(&self) -> Watch<'_> {
        Watch {
            opened: &self.opened,
            failed: None,
        }
    }
}

impl Read for Reader {
    type Bytes<'t> = Guard<'t>;
    type Entries<'t> = Entries<'t>;

    fn get(&self, key: &[u8]) -> Result<Option<Guard<'_>>> {
        get(&self.table, self.watch(), key)
    }

    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Entries<'_>> {
        range(&self.table, self.watch(), from, to)
    }
}

impl Writer<'_> {
    fn watch(&self) -> Watch<'_> {
        Watch {
            opened: self.opened,
            failed: Some(&self.failed),
        }
    }
}

impl Read for Writer<'_> {
    type Bytes<'t>
        = Guard<'t>
    where
        Self: 't;
    type Entries<'t>
        = Entries<'t>
    where
        Self: 't;

    fn get(&self, key: &[u8]) -> Result<Option<Guard<'_>>> {
        get(&self.table, self.watch(), key)
    }

    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Entries<'_>> {
        range(&self.table, self.watch(), from, to)
    }
}

impl Write for Writer<'_> {
    fn put(&mut self, key: &[u8], value: &[u8]) -> Result {
        check_key(key)?;
        let watch = Watch {
            opened: self.opened,
            failed: Some(&self.failed),
        };
        let table = &mut self.table;
        watch.call(|| table.insert(key, value).map(drop).map_err(storage))
    }

    fn delete(&mut self, key: &[u8]) -> Result {
        let watch = Watch {
            opened: self.opened,
            failed: Some(&self.failed),
        };
        let table = &mut self.table;
        watch.call(|| table.remove(key).map(drop).map_err(storage))
    }
}

impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader").finish_non_exhaustive()
    }
}

impl fmt::Debug for Redb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redb").finish_non_exhaustive()
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // Closing writes a little. On damaged pages, it can panic too.
        let _ = guarded(|| {
            drop(self.database.take());
            Ok(())
        });
    }
}

/// What came of the caller's part of a write.
enum Ended<T, E> {
    Done(T),
    Refused(E),
    Panicked(Box<dyn Any + Send>),
}

impl Opened {
    fn new(disk: Disk, cache: usize) -> Result<Self> {
        let on = disk.clone();
        let database = guarded(|| {
            let mut builder = Database::builder();
            let database = builder.set_cache_size(cache).create_with_backend(on);
            database.map_err(database_error)
        })?;
        let opened = Self {
            database: Some(database),
            disk,
            state: AtomicU8::new(WELL),
        };
        // A reader cannot open a table that no writer has made.
        let made = guarded(|| {
            let snapshot = opened.database().begin_read().map_err(transaction)?;
            match snapshot.open_table(TABLE) {
                Ok(_) => Ok(true),
                Err(TableError::TableDoesNotExist(_)) => Ok(false),
                Err(error) => Err(table(error)),
            }
        })?;
        if !made {
            opened.write(|_| Ok::<_, Error>(()), false)?;
        }
        Ok(opened)
    }

    fn database(&self) -> &Database {
        self.database.as_ref().expect("it is there until dropped")
    }

    /// Remembers a failure that has consequences.
    fn note(&self, error: Error) -> Error {
        let (error, state) = match error {
            // redb passes on what the disk said, and no flush is tried again.
            Error::Full if self.disk.flush_failed() => (
                Error::Io("a flush failed: the disk is full".to_owned()),
                STOPPED,
            ),
            Error::Full => (error, FULL),
            Error::Uncertain(_) | Error::Corrupt(_) => (error, STOPPED),
            // After any other failure, redb itself refuses.
            _ => (error, WELL),
        };
        self.state.fetch_max(state, Ordering::SeqCst);
        error
    }

    /// Whether redb refuses all work after a full disk. Only the one who has the
    /// writer's turn may ask.
    fn refuses(&self) -> bool {
        if self.state.load(Ordering::SeqCst) != FULL {
            return false;
        }
        let begun = guarded(|| self.database().begin_write().map(drop).map_err(transaction));
        if begun.is_ok() {
            // Unless something worse has happened meanwhile.
            let _ = self
                .state
                .compare_exchange(FULL, WELL, Ordering::SeqCst, Ordering::SeqCst);
        }
        begun == Err(Error::Reopen)
    }

    fn read(self: Arc<Self>) -> Result<Reader> {
        let table = guarded(|| {
            let snapshot = self.database().begin_read().map_err(transaction)?;
            snapshot.open_table(TABLE).map_err(table)
        });
        match table {
            Ok(table) => Ok(Reader {
                table,
                opened: self,
            }),
            Err(error) => Err(self.note(error)),
        }
    }

    fn write<T, E: From<Error>>(
        &self,
        work: impl FnOnce(&mut Writer<'_>) -> Result<T, E>,
        quick_repair: bool,
    ) -> Result<T, E> {
        let ended = guarded(|| {
            let mut changes = self.database().begin_write().map_err(transaction)?;
            changes.set_quick_repair(quick_repair);
            let mut writer = Writer {
                table: changes.open_table(TABLE).map_err(table)?,
                opened: self,
                failed: RefCell::new(None),
            };
            // Caught here, so that redb can give the transaction up in order.
            let ended = catch_unwind(AssertUnwindSafe(|| work(&mut writer)));
            let failed = writer.failed.take();
            drop(writer);
            let done = match ended {
                Err(panic) => return Ok(Ended::Panicked(panic)),
                Ok(Err(error)) => return Ok(Ended::Refused(error)),
                Ok(Ok(done)) => done,
            };
            if let Some(failed) = failed {
                return Err(failed);
            }
            if self.disk.is_short() {
                return Err(Error::Full);
            }
            self.commit(changes)?;
            Ok(Ended::Done(done))
        });
        match ended {
            Ok(Ended::Done(done)) => Ok(done),
            Ok(Ended::Refused(error)) => Err(error),
            Ok(Ended::Panicked(panic)) => resume_unwind(panic),
            Err(error) => Err(self.note(error).into()),
        }
    }

    fn commit(&self, changes: WriteTransaction) -> Result {
        let before = self.disk.headers();
        let done = catch_unwind(AssertUnwindSafe(|| changes.commit()));
        let (error, what) = match done {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(error)) => {
                let what = error.to_string();
                let error = match error {
                    CommitError::Storage(error) => storage(error),
                    _ => Error::Io(what.clone()),
                };
                (error, what)
            }
            Err(panic) => {
                let error = panicked(&*panic);
                let what = error.to_string();
                (error, what)
            }
        };
        // A commit happens when its header is written.
        match self.disk.headers() == before {
            true => Err(error),
            false => Err(Error::Uncertain(what)),
        }
    }
}

impl Redb {
    /// Opens the store in this file, or makes a new one. After a crash, redb
    /// repairs the file first, which reads all of it.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if the file cannot be used, is open elsewhere, or is not a
    /// redb file, and [`Error::Corrupt`] if it is damaged and that was noticed.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(path, CACHE)
    }

    /// The same, keeping about this many bytes of the file in memory.
    ///
    /// # Errors
    ///
    /// As for [`Redb::open`].
    pub fn open_with(path: impl AsRef<Path>, cache: usize) -> Result<Self> {
        let path = path.as_ref().to_owned();
        make(&path)?;
        // At every opening: an earlier one may have been killed before this.
        flush_folder(&path).map_err(io_error)?;
        let open = Box::new(move || {
            let file = File::options().read(true).write(true).open(&path);
            let file = file.map_err(io_error)?;
            // redb would make a new store in it.
            if file.metadata().map_err(io_error)?.len() == 0 {
                return Err(Error::Corrupt("the file is empty".to_owned()));
            }
            Disk::file(file).map_err(io_error)
        });
        Self::new(open, cache)
    }

    /// Lets each commit save what a repair after a crash would have to work out, so that
    /// opening is quick then and reads nothing. To measure what that costs. Whether an
    /// error means that a commit did not happen is not known in this mode.
    #[doc(hidden)]
    #[must_use]
    pub fn with_quick_repair(mut self) -> Self {
        self.quick_repair = true;
        self
    }

    /// A store that is gone when it is dropped.
    ///
    /// # Errors
    ///
    /// None that a program could do something about.
    pub fn in_memory() -> Result<Self> {
        let memory = Arc::new(InMemoryBackend::new());
        Self::on(move || Ok(Shared(Arc::clone(&memory))))
    }

    /// Opens the store in storage of the caller's own, so that tests can make
    /// it fail. `storage` gives the same storage each time.
    ///
    /// # Errors
    ///
    /// As for [`Redb::open`].
    pub fn on<B: StorageBackend>(
        storage: impl Fn() -> Result<B> + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::new(Box::new(move || storage().map(Disk::storage)), CACHE)
    }

    fn new(open: Box<dyn Fn() -> Result<Disk> + Send + Sync>, cache: usize) -> Result<Self> {
        let opened = Opened::new(open()?, cache)?;
        Ok(Self {
            open,
            cache,
            quick_repair: false,
            now: RwLock::new(Some(Arc::new(opened))),
            writing: Mutex::new(()),
        })
    }

    /// redb, opened again if that failed before.
    fn opened(&self) -> Result<Arc<Opened>> {
        let now = self.now.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(opened) = now.as_ref() {
            return Ok(Arc::clone(opened));
        }
        drop(now);
        self.open_again(|_| true)
    }

    /// Closes the file and opens it again, unless it is open and `keep` says to
    /// leave it. Everyone waits.
    fn open_again(&self, keep: impl FnOnce(&Opened) -> bool) -> Result<Arc<Opened>> {
        let mut now = self.now.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(opened) = now.take() {
            if keep(&opened) {
                return Ok(Arc::clone(now.insert(opened)));
            }
            // A snapshot holds the file open.
            if let Err(opened) = Arc::try_unwrap(opened).map(drop) {
                *now = Some(opened);
                return Err(Error::Busy);
            }
        }
        let opened = Arc::new(Opened::new((self.open)()?, self.cache)?);
        Ok(Arc::clone(now.insert(opened)))
    }
}

/// Memory that is still there when the store opens it again.
#[derive(Debug)]
struct Shared(Arc<InMemoryBackend>);

type Answer<T = ()> = std::result::Result<T, BackendError>;

impl StorageBackend for Shared {
    fn len(&self) -> Answer<u64> {
        self.0.len()
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Answer {
        self.0.read(offset, out)
    }

    fn set_len(&self, len: u64) -> Answer {
        self.0.set_len(len)
    }

    fn sync_data(&self) -> Answer {
        self.0.sync_data()
    }

    fn write(&self, offset: u64, data: &[u8]) -> Answer {
        self.0.write(offset, data)
    }
}

fn io_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::StorageFull => Error::Full,
        _ => Error::Io(error.to_string()),
    }
}

/// Makes the file if there is none, whole or not at all.
///
/// redb marks a file as its own last, so a crash while it makes one leaves a
/// file that it then refuses for ever. So the file is made under another name,
/// and gets its own only when it is complete.
fn make(path: &Path) -> Result {
    if path.try_exists().map_err(io_error)? {
        return Ok(());
    }
    let beside = |ending: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(ending);
        PathBuf::from(name)
    };
    // One program at a time. The lock file stays: removing it could let two in.
    let mut options = File::options();
    let lock = options.create(true).truncate(false).write(true);
    let lock = lock.open(beside(".lock")).map_err(io_error)?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => Error::Io("the store is already open".to_owned()),
        TryLockError::Error(error) => io_error(error),
    })?;
    // Another program may have made it since.
    if path.try_exists().map_err(io_error)? {
        return Ok(());
    }
    let new = beside(".new");
    // It also removes what an earlier crash left.
    let mut options = File::options();
    let file = options.read(true).write(true).create(true).truncate(true);
    let file = file.open(&new).map_err(io_error)?;
    let mut opened = Opened::new(Disk::file(file).map_err(io_error)?, CACHE)?;
    let database = opened.database.take().expect("it was just opened");
    guarded(|| database.close().map_err(database_error))?;
    // The file has to be closed before it can get its name on Windows.
    drop(opened);
    std::fs::rename(&new, path).map_err(io_error)
}

/// Makes a new name in the folder survive a power cut. Windows has no call for
/// it, and its file systems keep a journal of names.
fn flush_folder(path: &Path) -> io::Result<()> {
    if cfg!(unix) {
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        File::open(folder.unwrap_or(Path::new(".")))?.sync_all()?;
    }
    Ok(())
}

impl Store for Redb {
    type Reader<'s> = Reader;
    type Writer<'t> = Writer<'t>;

    fn read(&self) -> Result<Reader> {
        let mut opened = self.opened()?;
        if opened.state.load(Ordering::SeqCst) == FULL {
            // A writer that has its turn sees to this itself.
            let turn = match self.writing.try_lock() {
                Ok(turn) => Some(turn),
                Err(Taken::Poisoned(turn)) => Some(turn.into_inner()),
                Err(Taken::WouldBlock) => None,
            };
            if turn.is_some() && opened.refuses() {
                drop(opened);
                opened = match self.open_again(|_| false) {
                    // What redb holds in memory can still be read.
                    Err(Error::Busy) => self.opened()?,
                    done => done?,
                };
            }
        }
        opened.read()
    }

    fn write<T, E: From<Error>>(
        &self,
        work: impl FnOnce(&mut Writer<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let _turn = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut opened = self.opened()?;
        if opened.refuses() {
            drop(opened);
            opened = self.open_again(|_| false)?;
        }
        if opened.state.load(Ordering::SeqCst) == STOPPED {
            return Err(Error::Reopen.into());
        }
        opened.disk.make_room()?;
        opened.write(work, self.quick_repair)
    }
}

fn storage(error: StorageError) -> Error {
    match error {
        StorageError::Io(io) if io.kind() == io::ErrorKind::StorageFull => Error::Full,
        StorageError::PreviousIo => Error::Reopen,
        StorageError::Corrupted(what) => Error::Corrupt(what),
        StorageError::ValueTooLarge(_) => Error::Size(error.to_string()),
        other => Error::Io(other.to_string()),
    }
}

fn database_error(error: DatabaseError) -> Error {
    match error {
        DatabaseError::Storage(error) => storage(error),
        other => Error::Io(other.to_string()),
    }
}

fn transaction(error: TransactionError) -> Error {
    match error {
        TransactionError::Storage(error) => storage(error),
        other => Error::Io(other.to_string()),
    }
}

fn table(error: TableError) -> Error {
    match error {
        TableError::Storage(error) => storage(error),
        other => Error::Corrupt(other.to_string()),
    }
}

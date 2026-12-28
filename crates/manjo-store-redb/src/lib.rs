//! The store of `manjo-graph` on redb, in one file.

use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use manjo_graph::store::{Error, Read, Result, Store, Write, check_key};
use redb::{
    AccessGuard, CommitError, Database, DatabaseError, ReadOnlyTable, ReadableDatabase,
    ReadableTable, StorageBackend, StorageError, Table, TableDefinition, TableError,
    TransactionError,
};

type Bytes = &'static [u8];

/// Everything is in one table: the graph layer's keys start with their family.
const TABLE: TableDefinition<Bytes, Bytes> = TableDefinition::new("manjo");

/// A store in a redb file.
#[derive(Debug)]
pub struct Redb {
    database: Database,
}

/// A snapshot of a [`Redb`].
pub struct Reader(ReadOnlyTable<Bytes, Bytes>);

/// The write transaction of a [`Redb`].
pub struct Writer<'t>(Table<'t, Bytes, Bytes>);

/// A key or value, in redb's page cache.
pub struct Guard<'t>(AccessGuard<'t, Bytes>);

/// The entries of a range.
pub struct Entries<'t>(Option<redb::Range<'t, Bytes, Bytes>>);

impl AsRef<[u8]> for Guard<'_> {
    fn as_ref(&self) -> &[u8] {
        self.0.value()
    }
}

impl<'t> Iterator for Entries<'t> {
    type Item = Result<(Guard<'t>, Guard<'t>)>;

    fn next(&mut self) -> Option<Self::Item> {
        let entry = self.0.as_mut()?.next()?;
        if entry.is_err() {
            self.0 = None;
        }
        let guarded = entry.map(|(key, value)| (Guard(key), Guard(value)));
        Some(guarded.map_err(storage))
    }
}

fn get<'t>(table: &'t impl ReadableTable<Bytes, Bytes>, key: &[u8]) -> Result<Option<Guard<'t>>> {
    let found = table.get(key).map_err(storage)?;
    Ok(found.map(Guard))
}

fn range<'t>(
    table: &'t impl ReadableTable<Bytes, Bytes>,
    from: &[u8],
    to: Option<&[u8]>,
) -> Result<Entries<'t>> {
    let range = match to {
        Some(to) if to <= from => return Ok(Entries(None)),
        Some(to) => table.range(from..to),
        None => table.range(from..),
    };
    Ok(Entries(Some(range.map_err(storage)?)))
}

impl Read for Reader {
    type Bytes<'t> = Guard<'t>;
    type Entries<'t> = Entries<'t>;

    fn get(&self, key: &[u8]) -> Result<Option<Guard<'_>>> {
        get(&self.0, key)
    }

    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Entries<'_>> {
        range(&self.0, from, to)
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
        get(&self.0, key)
    }

    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Entries<'_>> {
        range(&self.0, from, to)
    }
}

impl Write for Writer<'_> {
    fn put(&mut self, key: &[u8], value: &[u8]) -> Result {
        check_key(key)?;
        self.0.insert(key, value).map(drop).map_err(storage)
    }

    fn delete(&mut self, key: &[u8]) -> Result {
        self.0.remove(key).map(drop).map_err(storage)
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
        let path = path.as_ref();
        make(path)?;
        // At every opening: an earlier one may have been killed before this.
        flush_folder(path).map_err(|error| Error::Io(error.to_string()))?;
        Self::new(Database::open(path))
    }

    /// Opens the store in storage of the caller's own, so that tests can make
    /// it fail.
    ///
    /// # Errors
    ///
    /// As for [`Redb::open`].
    pub fn on(storage: impl StorageBackend) -> Result<Self> {
        Self::new(Database::builder().create_with_backend(storage))
    }

    fn new(opened: std::result::Result<Database, DatabaseError>) -> Result<Self> {
        let database = opened.map_err(database_error)?;
        let store = Self { database };
        // A reader cannot open a table that no writer has made.
        let snapshot = store.database.begin_read().map_err(transaction)?;
        match snapshot.open_table(TABLE) {
            Ok(_) => {}
            Err(TableError::TableDoesNotExist(_)) => store.write(|_| Ok::<_, Error>(()))?,
            Err(error) => return Err(table(error)),
        }
        Ok(store)
    }
}

/// Makes the file if there is none, whole or not at all.
///
/// redb marks a file as its own last, so a crash while it makes one leaves a
/// file that it then refuses for ever. So the file is made under another name,
/// and gets its own only when it is complete.
fn make(path: &Path) -> Result {
    let io = |error: io::Error| Error::Io(error.to_string());
    if path.try_exists().map_err(io)? {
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
    let lock = lock.open(beside(".lock")).map_err(io)?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => Error::Io("the store is already open".to_owned()),
        TryLockError::Error(error) => io(error),
    })?;
    // Another program may have made it since.
    if path.try_exists().map_err(io)? {
        return Ok(());
    }
    let new = beside(".new");
    // What an earlier crash left.
    File::create(&new).map_err(io)?;
    let database = Redb::new(Database::create(&new))?.database;
    database.close().map_err(database_error)?;
    std::fs::rename(&new, path).map_err(io)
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
        let transaction = self.database.begin_read().map_err(transaction)?;
        transaction.open_table(TABLE).map(Reader).map_err(table)
    }

    fn write<T, E: From<Error>>(
        &self,
        work: impl FnOnce(&mut Writer<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let changes = self.database.begin_write().map_err(transaction)?;
        // Dropping the transaction, on an error or a panic, gives it up.
        let result = work(&mut Writer(changes.open_table(TABLE).map_err(table)?))?;
        changes.commit().map_err(|error| match error {
            // redb refused before it wrote anything.
            CommitError::TransactionPoisoned => Error::Io(error.to_string()),
            _ => Error::Uncertain(error.to_string()),
        })?;
        Ok(result)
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

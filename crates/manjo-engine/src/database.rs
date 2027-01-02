//! Opening a database, and what belongs to all of it.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use manjo_core::{Catalog, Migration, Value};
use manjo_graph::check::{Depth, Problem, Report};
use manjo_graph::{Graph, Identity, Limits, Request, Windows, unrecorded_id};
use manjo_store_redb::{CACHE, Redb};

use crate::error::{Code, Error, Result};
use crate::flight::Flights;
use crate::queue::{Queue, Turn};
use crate::snapshot::Snapshot;
use crate::transaction::Transaction;

/// The file with the data.
pub(crate) const DATA: &str = "data.redb";
/// The file that is to take its place, until it is complete.
const REBUILDING: &str = "rebuilding.redb";
/// The file that says that a program uses the folder.
const LOCK: &str = "manjo.lock";
/// Who writes, as long as there are no users.
const PRINCIPAL: &str = "local";
/// The cache of each file while a database is rebuilt. More hardly helps, because the
/// old file is read from beginning to end.
const REBUILDING_CACHE: usize = 256 << 20;
/// The most receipts, and the most log entries, that one commit removes.
const BATCH: usize = 1000;

/// Tells the time, in milliseconds since 1970.
#[derive(Clone)]
pub struct Clock(Arc<dyn Fn() -> i64 + Send + Sync>);

impl Clock {
    /// A clock of the caller's own, so that tests can set it.
    pub fn new(now: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self(Arc::new(now))
    }

    pub(crate) fn now(&self) -> i64 {
        (self.0)()
    }
}

impl Default for Clock {
    /// The clock of the system.
    fn default() -> Self {
        Self::new(|| {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            let since = since.map_or(0, |since| since.as_millis());
            i64::try_from(since).unwrap_or(i64::MAX)
        })
    }
}

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Clock({})", self.now())
    }
}

/// The values for the parameters of a document, by name without `$`. `None` is a
/// `null`, which no parameter can be.
pub type Parameters = BTreeMap<String, Option<Value>>;

/// How a database behaves (plan §9.8).
#[derive(Clone, Debug)]
pub struct Options {
    /// How long a write waits for its turn.
    pub writer_wait: Duration,
    /// How long a write document may run.
    pub write_time: Duration,
    /// How many objects a write document may create, change, or remove.
    pub changed_objects: usize,
    /// How long a read may run.
    pub read_time: Duration,
    /// How many edges a read may look at, whether or not they match.
    pub examined_edges: u64,
    /// The same for a `reach` with `nearest`, which counts all that it reaches
    /// (RFC-0011 §3). Each of them takes about 100 bytes of memory meanwhile.
    pub counted_edges: u64,
    /// How large the rows of a read may be, as compact JSON.
    pub output_bytes: usize,
    /// About how many bytes of the file to keep in memory. It is no limit on what the
    /// program takes in all.
    pub cache_bytes: usize,
    /// How long a request ID may be used, and its receipt is kept, counted from the
    /// time in the ID. An older ID is refused, because nobody knows any more whether
    /// it was used.
    pub receipts_kept: Duration,
    /// How long the log says what a commit changed.
    pub log_kept: Duration,
    /// Where the time comes from.
    pub clock: Clock,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            writer_wait: Duration::from_secs(5),
            write_time: Duration::from_secs(5),
            changed_objects: 10_000,
            read_time: Duration::from_secs(10),
            examined_edges: 100_000,
            counted_edges: 10_000_000,
            output_bytes: 10 << 20,
            cache_bytes: CACHE,
            receipts_kept: Duration::from_secs(24 * 60 * 60),
            log_kept: Duration::from_secs(24 * 60 * 60),
            clock: Clock::default(),
        }
    }
}

/// A database. All threads of a program can use one at the same time.
#[derive(Debug)]
pub struct Database {
    // Dropped before the lock, which says that nobody uses the files.
    pub(crate) graph: Graph<Redb>,
    pub(crate) queue: Queue,
    pub(crate) flights: Flights,
    pub(crate) options: Options,
    lock: Option<Lock>,
}

/// Keeps other programs out of a folder.
#[derive(Debug)]
pub(crate) struct Lock {
    file: File,
    folder: PathBuf,
}

impl Drop for Lock {
    /// On Linux a program that is just being started has a copy of the file for a
    /// moment. Closing ours would leave the folder locked as long.
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

impl Database {
    /// Opens the database in this folder, or makes one in a folder that is empty or
    /// not there. After a crash, the first opening reads all of the data.
    ///
    /// ```
    /// # use manjo_engine::{Database, Error};
    /// # let folder = std::env::temp_dir().join(format!("manjo-example-{}", std::process::id()));
    /// let db = Database::open(&folder)?;
    /// db.push(r#"{"format": 1, "nodeTypes": {"Service": {}}}"#, false)?;
    /// // Nobody else can have it open.
    /// assert_eq!(Database::open(&folder).unwrap_err().code.name(), "storage_failed");
    /// drop(db);
    ///
    /// let db = Database::open(&folder)?;
    /// assert!(db.snapshot()?.catalog().node_type("Service").is_some());
    /// # drop(db);
    /// # std::fs::remove_dir_all(&folder).unwrap();
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// `storage_failed` if another program has it open, or if the folder holds
    /// something else, and `corrupt` for damage that was noticed.
    pub fn open(folder: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(folder, Options::default())
    }

    /// The same, with other options.
    ///
    /// # Errors
    ///
    /// As for [`Database::open`].
    pub fn open_with(folder: impl AsRef<Path>, options: Options) -> Result<Self> {
        let folder = folder.as_ref();
        let lock = prepare(folder, &[]).map_err(Error::of_read)?;
        let store = Redb::open_with(folder.join(DATA), options.cache_bytes);
        let store = store.map_err(|error| Error::from(error).of_read())?;
        Self::new(store, Some(lock), options)
    }

    /// A database that is gone when it is dropped. It keeps **nothing** on a disk.
    ///
    /// # Errors
    ///
    /// None that a program could do something about.
    pub fn open_in_memory() -> Result<Self> {
        Self::on(Redb::in_memory()?, Options::default())
    }

    /// A database on a store that is open already. For tests that make it fail.
    ///
    /// # Errors
    ///
    /// As for [`Database::open`].
    #[doc(hidden)]
    pub fn on(store: Redb, options: Options) -> Result<Self> {
        Self::new(store, None, options)
    }

    /// What it stands on. For tests that look at every byte.
    #[doc(hidden)]
    pub fn store(&self) -> &Redb {
        self.graph.store()
    }

    fn new(store: Redb, lock: Option<Lock>, options: Options) -> Result<Self> {
        let new = Identity {
            database: random()?,
            timeline: random()?,
        };
        let graph = Graph::open(store, new).map_err(|error| Error::from(error).of_read())?;
        Ok(Self {
            graph,
            queue: Queue::default(),
            flights: Flights::default(),
            options,
            lock,
        })
    }

    /// Where it is, unless it is in memory.
    pub(crate) fn folder(&self) -> Option<&Path> {
        self.lock.as_ref().map(|lock| lock.folder.as_path())
    }

    /// The state of the last commit. It does not change while it is held.
    ///
    /// # Errors
    ///
    /// `storage_failed` or `corrupt`.
    pub fn snapshot(&self) -> Result<Snapshot> {
        let read = self.graph.read();
        read.map(Snapshot::new)
            .map_err(|error| Error::from(error).of_read())
    }

    /// Reads one state of the database.
    ///
    /// ```
    /// # use manjo_engine::{Database, Error, Value};
    /// # let schema = r#"{"format": 1, "nodeTypes": {"Service": {"properties": {
    /// #     "name": {"kind": "string", "unique": true}}}},
    /// #   "relationshipTypes": {"CALLS": {"endpoints": [{"from": "Service", "to": "Service"}]}}}"#;
    /// # let db = Database::open_in_memory()?;
    /// # db.push(schema, false)?;
    /// db.write("write\n  add s: Service\n  set s.name = \"shop\"\nend", &[].into())?;
    /// let names = db.read(|snapshot| {
    ///     let mut names = Vec::new();
    ///     for id in snapshot.nodes("Service")? {
    ///         let node = snapshot.node(id?)?.expect("it was just listed");
    ///         names.push(node.properties["name"].clone());
    ///     }
    ///     Ok(names)
    /// })?;
    /// assert_eq!(names, [Value::String("shop".into())]);
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// The error of `work`, or as for [`Database::snapshot`].
    pub fn read<T>(&self, work: impl FnOnce(&Snapshot) -> Result<T>) -> Result<T> {
        work(&self.snapshot()?)
    }

    /// Runs `work` in one write, which commits if it returns `Ok`. Nobody else
    /// writes meanwhile, so it should be quick. It must not write to the database
    /// in any other way: that would wait for itself, and give up.
    ///
    /// Such a write has no receipt. If its outcome is unknown, only the data can
    /// tell.
    ///
    /// ```
    /// # use manjo_engine::{Database, Error, Value};
    /// # let schema = r#"{"format": 1, "nodeTypes": {"Service": {"properties": {
    /// #     "name": {"kind": "string", "unique": true}}}},
    /// #   "relationshipTypes": {"CALLS": {"endpoints": [{"from": "Service", "to": "Service"}]}}}"#;
    /// # let db = Database::open_in_memory()?;
    /// # db.push(schema, false)?;
    /// let (shop, billing) = db.write_tx(|tx| {
    ///     let shop = tx.add_node("Service", [("name", Value::String("shop".into()))])?;
    ///     let billing = tx.add_node("Service", [("name", Value::String("billing".into()))])?;
    ///     tx.add_edge("CALLS", shop, billing, [])?;
    ///     Ok((shop, billing))
    /// })?;
    /// // If the work fails, or breaks a rule of the schema, nothing is kept.
    /// let failed = db.write_tx(|tx| tx.add_node("Service", [("name", Value::String("shop".into()))]));
    /// assert_eq!(failed.unwrap_err().code.name(), "unique_violation");
    /// assert_eq!(db.snapshot()?.nodes("Service")?.count(), 2);
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// The error of `work`, `writer_busy`, or what the data does wrong in the end.
    pub fn write_tx<T>(
        &self,
        work: impl FnOnce(&mut Transaction<'_, '_, '_>) -> Result<T>,
    ) -> Result<T> {
        let _turn = self.turn()?;
        let request = Request {
            id: unrecorded_id(random()?),
            ..self.request([0; 16], [0; 32])
        };
        let done: Result<_> = self.graph.write_unrecorded(&request, |tx| {
            let mut transaction = Transaction::new(tx);
            let done = work(&mut transaction)?;
            // Here, where the names in the error are those of this write.
            transaction.check()?;
            Ok(done)
        });
        let (done, _) = done?;
        self.tidy();
        Ok(done)
    }

    /// Applies a migration file. `false` means that it was applied before, and
    /// nothing happened.
    ///
    /// # Errors
    ///
    /// The first rule that it breaks. Nothing is changed.
    pub fn migrate(&self, file: &str) -> Result<bool> {
        let digest = Migration::parse(file)?.digest();
        let _turn = self.turn()?;
        let request = self.request(self.request_id()?, digest);
        let done = self.graph.migrate(file, &request, Limits::default())?;
        self.tidy();
        Ok(done.is_some())
    }

    /// Makes the schema equivalent to this document, without a migration file. That
    /// is for development: migration files written before no longer apply. `false`
    /// means that nothing had to change.
    ///
    /// # Errors
    ///
    /// As for [`Database::migrate`]. What would lose data needs
    /// `accept_data_loss`.
    pub fn push(&self, document: &str, accept_data_loss: bool) -> Result<bool> {
        let desired = Catalog::from_schema_document(document)?;
        let _turn = self.turn()?;
        let request = self.request(self.request_id()?, [0; 32]);
        let limits = Limits::default();
        let done = self
            .graph
            .push(&desired, accept_data_loss, &request, limits)?;
        self.tidy();
        Ok(done.is_some())
    }

    /// Reads everything and describes what is wrong. A sound database gives an
    /// empty list.
    ///
    /// # Errors
    ///
    /// When the store cannot be read. What is stored in it never causes one.
    pub fn check(&self) -> Result<Vec<String>> {
        let report = self.inspect(Depth::Full)?;
        Ok(report.problems.iter().map(Problem::to_string).collect())
    }

    /// Checks the database, all of it or a sample, and says what was found, what can
    /// be made again, and what was not checked. Writes go on meanwhile. The memory it
    /// takes does not grow with the data.
    ///
    /// # Errors
    ///
    /// As for [`Database::check`].
    pub fn inspect(&self, depth: Depth) -> Result<Report> {
        let found = manjo_graph::check::inspect(&self.graph, depth);
        found.map_err(|error| Error::from(error).of_read())
    }

    /// Makes the lists of edges, the lists of nodes, and the indexes of a database
    /// again from its records, if something is wrong with them. No program may have it
    /// open. The old file stays in the folder, under the name that is returned; `None`
    /// means that there was nothing to do.
    ///
    /// # Errors
    ///
    /// `corrupt` if anything else is wrong: a backup has to be restored then. Nothing is
    /// changed. Otherwise as for [`Database::open`].
    pub fn rebuild(folder: impl AsRef<Path>) -> Result<Option<PathBuf>> {
        let folder = folder.as_ref();
        let read = |error: manjo_graph::Error| Error::from(error).of_read();
        let io = |error: std::io::Error| {
            let message = format!("{}: {error}", folder.display());
            Error::new(Code::StorageFailed, message).of_read()
        };
        let data = folder.join(DATA);
        if !data.is_file() {
            let message = format!("{} holds no database", folder.display());
            return Err(Error::new(Code::StorageFailed, message).of_read());
        }
        let _lock = prepare(folder, &[]).map_err(Error::of_read)?;
        let kept = {
            let damaged = Redb::open_with(&data, REBUILDING_CACHE)
                .map_err(|error| Error::from(error).of_read())?;
            let new = Identity {
                database: [0; 16],
                timeline: [0; 16],
            };
            let graph = Graph::open(damaged, new).map_err(read)?;
            let report = manjo_graph::check::inspect(&graph, Depth::Full).map_err(read)?;
            if report.is_sound() {
                return Ok(None);
            }
            if !report.can_be_rebuilt() {
                let other = report.problems.iter().find(|p| !p.kind.is_derived());
                let first = other.map_or("there is too much wrong".to_owned(), Problem::to_string);
                let message = format!("only a backup can help: {first}");
                return Err(Error::new(Code::Corrupt, message).of_read());
            }
            let half = folder.join(REBUILDING);
            // What an attempt that was interrupted has left.
            match std::fs::remove_file(&half) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(io(error));
                }
                _ => {}
            }
            {
                let store = Redb::open_with(&half, REBUILDING_CACHE)
                    .map_err(|error| Error::from(error).of_read())?;
                manjo_graph::rebuild(graph.store(), &store).map_err(read)?;
                let whole = Graph::open(store, new).map_err(read)?;
                let report = manjo_graph::check::inspect(&whole, Depth::Full).map_err(read)?;
                if let Some(first) = report.problems.first() {
                    let message = format!("the new one is no better: {first}");
                    return Err(Error::new(Code::Corrupt, message).of_read());
                }
            }
            drop(graph);
            // A second name for the old file. The new one then takes over the first.
            let mut number = 1;
            loop {
                let kept = folder.join(format!("data.damaged-{number}.redb"));
                match std::fs::hard_link(&data, &kept) {
                    Ok(()) => break kept,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
                    Err(error) => return Err(io(error)),
                }
            }
        };
        std::fs::rename(folder.join(REBUILDING), &data).map_err(io)?;
        // Of no use any more, and nobody else can want it: this folder is ours.
        let _ = std::fs::remove_file(folder.join(format!("{REBUILDING}.lock")));
        Ok(Some(kept))
    }

    /// When a commit happened, in milliseconds since 1970, or `None` if there is no
    /// such commit in the log, or no longer.
    ///
    /// # Errors
    ///
    /// `storage_failed` or `corrupt`.
    pub fn commit_time(&self, commit_seq: u64) -> Result<Option<i64>> {
        let entry = self.graph.read().and_then(|read| read.log(commit_seq));
        let entry = entry.map_err(|error| Error::from(error).of_read())?;
        Ok(entry.map(|entry| entry.time))
    }

    /// Removes old receipts and log entries, if there are some worth a commit. To be
    /// called after a write, and before the next one gets its turn.
    pub(crate) fn tidy(&self) {
        let millis = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        // The write is committed, whatever comes of this. A store that has failed says
        // so to whoever uses it next, and what is left goes after the next write.
        let _ = self.graph.prune(&Windows {
            now: self.options.clock.now(),
            receipts: millis(self.options.receipts_kept),
            log: millis(self.options.log_kept),
            batch: BATCH,
        });
    }

    /// Waits for a turn to write.
    pub(crate) fn turn(&self) -> Result<Turn<'_>> {
        let wait = self.options.writer_wait;
        self.queue.wait(wait).ok_or_else(|| {
            let message = format!("other writes have taken longer than {wait:?}");
            Error::new(Code::WriterBusy, message)
        })
    }

    pub(crate) fn request(&self, id: [u8; 16], fingerprint: [u8; 32]) -> Request {
        Request {
            id,
            fingerprint,
            principal: PRINCIPAL.to_owned(),
            time: self.options.clock.now(),
        }
    }

    /// A new request ID: a UUIDv7, which starts with the time. If the clock was set
    /// back so far that this has expired, it starts with the first time that has not.
    pub(crate) fn request_id(&self) -> Result<[u8; 16]> {
        let mut id = random()?;
        let floor = self.graph.read().and_then(|read| read.receipt_floor());
        let floor = floor.map_err(|error| Error::from(error).of_read())?;
        let now = self.options.clock.now().max(0).cast_unsigned();
        let now = now.max(floor + 1);
        id[..6].copy_from_slice(&now.to_be_bytes()[2..]);
        id[6] = 0x70 | id[6] & 0x0f;
        id[8] = 0x80 | id[8] & 0x3f;
        Ok(id)
    }
}

pub(crate) fn random() -> Result<[u8; 16]> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        let mut error = Error::new(Code::Internal, format!("no random numbers: {error}"));
        error.outcome = crate::Outcome::NotCommitted;
        error
    })?;
    Ok(bytes)
}

/// Makes the folder, and keeps other programs out of it.
pub(crate) fn prepare(folder: &Path, half: &[&str]) -> Result<Lock> {
    let failed = |message: String| Error::new(Code::StorageFailed, message);
    let shown = folder.display();
    let io = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::StorageFull => Error::from(manjo_graph::store::Error::Full),
        _ => failed(format!("{shown}: {error}")),
    };
    std::fs::create_dir_all(folder).map_err(io)?;
    if !folder.join(DATA).try_exists().map_err(io)? {
        // What an opening that was interrupted can leave behind.
        let own = [LOCK, "data.redb.lock", "data.redb.new"];
        for entry in std::fs::read_dir(folder).map_err(io)? {
            let name = entry.map_err(io)?.file_name();
            if !own.iter().chain(half).any(|own| *own == name) {
                let name = name.display();
                let message = format!("{shown} is no database, and holds other files, like {name}");
                return Err(failed(message));
            }
        }
    }
    let mut file = File::options();
    let file = file.create(true).truncate(false).write(true);
    let file = file.open(folder.join(LOCK)).map_err(io)?;
    match file.try_lock() {
        Ok(()) => Ok(Lock {
            file,
            folder: folder.to_owned(),
        }),
        Err(TryLockError::WouldBlock) => Err(failed(format!("another program has {shown} open"))),
        Err(TryLockError::Error(error)) => Err(io(error)),
    }
}

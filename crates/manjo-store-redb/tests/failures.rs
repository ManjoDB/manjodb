//! What the store does when the storage under redb fails, and how a program that
//! goes on running can go on using it (RFC-0004 §9). `manjo-faults` does the same
//! with real files.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use manjo_graph::store::{Error, Read, Result, Store, Write};
use manjo_store_redb::Redb;
use redb::backends::InMemoryBackend;
use redb::{BackendError, StorageBackend};

const ALL: Ordering = Ordering::SeqCst;
const MANY: u64 = u64::MAX;

type Answer<T = ()> = std::result::Result<T, BackendError>;

/// Storage in memory that can be told to fail.
#[derive(Debug, Clone)]
struct Disk {
    storage: Arc<InMemoryBackend>,
    /// How often it was opened.
    opened: Arc<AtomicU32>,
    /// What a failing flush answers.
    flush: Arc<std::sync::Mutex<Option<io::ErrorKind>>>,
    /// The longest the file can get.
    room: Arc<AtomicU64>,
    /// How many more calls that change the file succeed, before the disk is full.
    calls: Arc<AtomicU64>,
    /// Growing the file panics, as redb does on some damaged pages.
    grow_panics: Arc<AtomicBool>,
    /// So does flushing it.
    flush_panics: Arc<AtomicBool>,
}

impl Default for Disk {
    fn default() -> Self {
        Self {
            storage: Arc::default(),
            opened: Arc::default(),
            flush: Arc::default(),
            room: Arc::new(MANY.into()),
            calls: Arc::new(MANY.into()),
            grow_panics: Arc::default(),
            flush_panics: Arc::default(),
        }
    }
}

impl Disk {
    fn store(&self) -> Result<Redb> {
        let disk = self.clone();
        Redb::on(move || {
            disk.opened.fetch_add(1, ALL);
            Ok(disk.clone())
        })
    }

    fn change(&self) -> Answer {
        let left = self.calls.try_update(ALL, ALL, |calls| match calls {
            MANY => Some(MANY),
            calls => calls.checked_sub(1),
        });
        left.map(drop).map_err(|_| full())
    }

    fn free(&self) {
        self.calls.store(MANY, ALL);
        self.room.store(MANY, ALL);
    }
}

fn full() -> BackendError {
    io::Error::from(io::ErrorKind::StorageFull).into()
}

impl StorageBackend for Disk {
    fn len(&self) -> Answer<u64> {
        self.storage.len()
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> Answer {
        self.storage.read(offset, out)
    }
    fn set_len(&self, len: u64) -> Answer {
        assert!(!self.grow_panics.load(ALL), "a damaged page");
        if len > self.storage.len()? {
            self.change()?;
            if len > self.room.load(ALL) {
                return Err(full());
            }
        }
        self.storage.set_len(len)
    }
    fn sync_data(&self) -> Answer {
        assert!(!self.flush_panics.load(ALL), "a damaged page");
        match *self.flush.lock().unwrap() {
            Some(kind) => Err(io::Error::from(kind).into()),
            None => self.storage.sync_data(),
        }
    }
    fn write(&self, offset: u64, data: &[u8]) -> Answer {
        self.change()?;
        self.storage.write(offset, data)
    }
}

fn put(store: &Redb, key: &[u8], value: &[u8]) -> Result {
    store.write(|write| write.put(key, value))
}

fn has(store: &Redb, key: &[u8]) -> bool {
    store.read().unwrap().get(key).unwrap().is_some()
}

const LARGE: usize = 50 << 20;

#[test]
fn a_failed_flush_is_uncertain_and_stops_the_store() {
    // A full disk can also show itself only when it is flushed. No flush is
    // tried again, whatever it says.
    for kind in [io::ErrorKind::Other, io::ErrorKind::StorageFull] {
        let disk = Disk::default();
        let store = disk.store().unwrap();
        put(&store, b"before", b"1").unwrap();
        *disk.flush.lock().unwrap() = Some(kind);
        let failed = put(&store, b"during", b"1").unwrap_err();
        assert!(matches!(failed, Error::Uncertain(_)), "{failed:?}");

        // The disk works again, and the store still refuses.
        *disk.flush.lock().unwrap() = None;
        for _ in 0..2 {
            assert_eq!(put(&store, b"after", b"1"), Err(Error::Reopen));
        }
        assert_eq!(disk.opened.load(ALL), 1, "it does not reopen by itself");
        drop(store);
        let store = disk.store().unwrap();
        assert!(has(&store, b"before"), "what was committed is still there");
        assert!(!has(&store, b"after"));
        put(&store, b"after", b"1").unwrap();
    }
}

#[test]
fn a_flush_that_fails_while_the_file_grows_stops_the_store() {
    let disk = Disk::default();
    let store = disk.store().unwrap();
    *disk.flush.lock().unwrap() = Some(io::ErrorKind::StorageFull);
    put(&store, b"large", &vec![1; LARGE]).unwrap_err();
    *disk.flush.lock().unwrap() = None;
    assert_eq!(put(&store, b"after", b"1"), Err(Error::Reopen));
}

#[test]
fn a_full_disk_refuses_the_write_and_nothing_else() {
    let disk = Disk::default();
    let store = disk.store().unwrap();
    put(&store, b"before", b"1").unwrap();
    let snapshot = store.read().unwrap();
    disk.room.store(disk.storage.len().unwrap(), ALL);
    for _ in 0..3 {
        assert_eq!(put(&store, b"large", &vec![1; LARGE]), Err(Error::Full));
        assert!(has(&store, b"before") && !has(&store, b"large"));
    }
    // What fits is written, though the disk is as full as before.
    put(&store, b"small", b"1").unwrap();
    assert!(has(&store, b"small"));

    disk.free();
    put(&store, b"large", &vec![1; LARGE]).unwrap();
    assert!(has(&store, b"large"));
    assert!(snapshot.get(b"before").unwrap().is_some());
    assert!(snapshot.get(b"small").unwrap().is_none());
    assert_eq!(disk.opened.load(ALL), 1, "it was never reopened");
    drop((snapshot, store));
    let store = disk.store().unwrap();
    assert!(has(&store, b"before") && has(&store, b"small") && has(&store, b"large"));
}

#[test]
fn a_failure_that_the_work_ignores_is_not_committed() {
    let disk = Disk::default();
    let store = disk.store().unwrap();
    disk.room.store(disk.storage.len().unwrap(), ALL);
    let done = store.write(|write| {
        write.put(b"small", b"1")?;
        let _ = write.put(b"large", &vec![1; LARGE]);
        // The first answer is the reason, and it stays.
        assert_eq!(write.put(b"other", b"1"), Err(Error::Full));
        Ok::<_, Error>(())
    });
    assert_eq!(done, Err(Error::Full));
    assert!(!has(&store, b"small"));
    disk.free();
    put(&store, b"small", b"1").unwrap();
}

/// The disk is full from some call on, though the file has its length. No more
/// is known than that the write may have happened.
#[test]
fn a_disk_that_fails_during_a_commit_is_uncertain_or_refused() {
    let mut uncertain = 0;
    for calls in 0..20 {
        let disk = Disk::default();
        let store = disk.store().unwrap();
        put(&store, b"before", b"1").unwrap();
        disk.calls.store(calls, ALL);
        let done =
            store.write(|write| (0..10_u8).try_for_each(|n| write.put(&[n], &vec![n; 100_000])));
        disk.free();
        match &done {
            Ok(()) | Err(Error::Full) => put(&store, b"after", b"1").unwrap(),
            Err(Error::Uncertain(_)) => {
                uncertain += 1;
                assert_eq!(put(&store, b"after", b"1"), Err(Error::Reopen));
            }
            Err(other) => panic!("after {calls} calls: {other:?}"),
        }
        drop(store);
        let store = disk.store().unwrap();
        assert!(has(&store, b"before"));
        match done {
            Ok(()) => assert!(has(&store, &[0]) && has(&store, &[9])),
            Err(Error::Full) => assert!(!has(&store, &[0])),
            Err(_) => assert_eq!(has(&store, &[0]), has(&store, &[9]), "all or nothing"),
        }
    }
    assert!(uncertain > 0);
}

/// Makes commits of one size until the disk is full. Returns how many there are.
fn fill(disk: &Disk, store: &Redb, size: usize) -> u32 {
    disk.room.store(disk.storage.len().unwrap(), ALL);
    for n in 0..100_000_u32 {
        match put(store, &n.to_be_bytes(), &vec![1; size]) {
            Ok(()) => {}
            Err(Error::Full) => return n,
            Err(other) => panic!("commit {n} of {size} bytes: {other:?}"),
        }
    }
    panic!("the disk is never full");
}

fn count(store: &Redb) -> u32 {
    let read = store.read().unwrap();
    let entries = read.range(&[], None).unwrap();
    entries.map(|entry| drop(entry.unwrap())).count() as u32
}

const SIZES: [usize; 12] = [
    10, 100, 700, 1500, 3000, 4000, 5000, 9000, 20_000, 40_000, 70_000, 130_000,
];

#[test]
fn a_disk_that_fills_up_slowly_does_not_stop_the_program() {
    let mut reopened = 0;
    for size in SIZES {
        let disk = Disk::default();
        let store = disk.store().unwrap();
        let made = fill(&disk, &store, size);
        // Trying again changes nothing.
        assert_eq!(put(&store, b"large", &vec![1; LARGE]), Err(Error::Full));
        assert_eq!(count(&store), made, "{size} bytes");
        disk.free();
        put(&store, b"large", &vec![1; LARGE]).unwrap();
        assert_eq!(count(&store), made + 1, "{size} bytes");
        reopened += u32::from(disk.opened.load(ALL) > 1);
        drop(store);
        assert_eq!(count(&disk.store().unwrap()), made + 1, "{size} bytes");
    }
    assert!(
        reopened > 0,
        "the disk was never full only while committing"
    );
}

#[test]
fn an_old_snapshot_can_hold_up_writes_after_a_full_disk() {
    let mut busy = 0;
    for size in SIZES {
        let disk = Disk::default();
        let store = disk.store().unwrap();
        put(&store, b"before", b"1").unwrap();
        let snapshot = store.read().unwrap();
        let made = fill(&disk, &store, size) + 1;
        disk.free();
        let mut again = put(&store, b"after", b"1");
        if again == Err(Error::Busy) {
            busy += 1;
            assert_eq!(put(&store, b"after", b"1"), Err(Error::Busy));
            assert_eq!(disk.opened.load(ALL), 1);
            drop(snapshot);
            again = put(&store, b"after", b"1");
        }
        assert_eq!(again, Ok(()), "{size} bytes");
        assert_eq!(count(&store), made + 1, "{size} bytes");
    }
    assert!(busy > 0);
}

#[test]
fn reads_need_no_write_to_go_on_after_a_full_disk() {
    let mut reopened = 0;
    for size in SIZES {
        let disk = Disk::default();
        let store = disk.store().unwrap();
        let made = fill(&disk, &store, size);
        // The disk is still full.
        assert_eq!(count(&store), made, "{size} bytes");
        reopened += u32::from(disk.opened.load(ALL) > 1);
    }
    assert!(reopened > 0);
}

#[test]
fn a_panic_inside_redb_is_damage_and_stops_writes() {
    let disk = Disk::default();
    let store = disk.store().unwrap();
    put(&store, b"before", b"1").unwrap();
    disk.grow_panics.store(true, ALL);
    let failed = put(&store, b"large", &vec![1; LARGE]).unwrap_err();
    assert!(matches!(failed, Error::Corrupt(_)), "{failed:?}");
    disk.grow_panics.store(false, ALL);
    assert_eq!(put(&store, b"after", b"1"), Err(Error::Reopen));
    drop(store);
    let store = disk.store().unwrap();
    assert!(has(&store, b"before") && !has(&store, b"large"));
    put(&store, b"after", b"1").unwrap();
}

#[test]
fn a_panic_during_the_commit_leaves_it_open_whether_it_happened() {
    let disk = Disk::default();
    let store = disk.store().unwrap();
    disk.flush_panics.store(true, ALL);
    let failed = put(&store, b"during", b"1").unwrap_err();
    assert!(matches!(failed, Error::Uncertain(_)), "{failed:?}");
    disk.flush_panics.store(false, ALL);
    assert_eq!(put(&store, b"after", b"1"), Err(Error::Reopen));
}

#[test]
fn a_panic_while_opening_is_damage() {
    let disk = Disk::default();
    disk.grow_panics.store(true, ALL);
    let failed = disk.store().unwrap_err();
    assert!(matches!(failed, Error::Corrupt(_)), "{failed:?}");
}

#[test]
fn a_panic_of_the_work_is_the_callers_own() {
    let disk = Disk::default();
    let store = disk.store().unwrap();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        store.write::<(), Error>(|_| std::panic::panic_any("mine"))
    }));
    assert_eq!(panic.unwrap_err().downcast_ref(), Some(&"mine"));
    put(&store, b"after", b"1").unwrap();
}

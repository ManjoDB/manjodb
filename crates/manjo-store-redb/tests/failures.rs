//! What the adapter reports when the storage under redb fails. The full fault
//! tests are a later step (T7 in rfcs/m3-implementation-plan.md).

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use manjo_graph::store::{Error, Read, Result, Store, Write};
use manjo_store_redb::Redb;
use redb::backends::InMemoryBackend;
use redb::{BackendError, StorageBackend};

/// Storage in memory that can be told to fail.
#[derive(Debug, Default, Clone)]
struct Failing {
    storage: Arc<InMemoryBackend>,
    flushes: Arc<AtomicBool>,
    space: Arc<AtomicBool>,
}

impl Failing {
    fn grow(&self) -> std::result::Result<(), BackendError> {
        match self.space.load(Ordering::SeqCst) {
            true => Err(io::Error::from(io::ErrorKind::StorageFull).into()),
            false => Ok(()),
        }
    }
}

impl StorageBackend for Failing {
    fn len(&self) -> std::result::Result<u64, BackendError> {
        self.storage.len()
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> std::result::Result<(), BackendError> {
        self.storage.read(offset, out)
    }
    fn set_len(&self, len: u64) -> std::result::Result<(), BackendError> {
        self.grow()?;
        self.storage.set_len(len)
    }
    fn sync_data(&self) -> std::result::Result<(), BackendError> {
        match self.flushes.load(Ordering::SeqCst) {
            true => Err(io::Error::other("the flush failed").into()),
            false => self.storage.sync_data(),
        }
    }
    fn write(&self, offset: u64, data: &[u8]) -> std::result::Result<(), BackendError> {
        self.grow()?;
        self.storage.write(offset, data)
    }
}

fn put(store: &Redb, key: &[u8], value: &[u8]) -> Result {
    store.write(|write| write.put(key, value))
}
fn has(store: &Redb, key: &[u8]) -> bool {
    store.read().unwrap().get(key).unwrap().is_some()
}

#[test]
fn a_failed_flush_is_uncertain_and_stops_the_store() {
    let disk = Failing::default();
    let store = Redb::on(disk.clone()).unwrap();
    put(&store, b"before", b"1").unwrap();
    disk.flushes.store(true, Ordering::SeqCst);
    let failed = put(&store, b"during", b"1").unwrap_err();
    assert!(matches!(failed, Error::Uncertain(_)), "{failed:?}");

    // The disk works again, and the store still refuses: a flush is not retried.
    disk.flushes.store(false, Ordering::SeqCst);
    assert_eq!(put(&store, b"after", b"1"), Err(Error::Reopen));
    drop(store);
    let store = Redb::on(disk).unwrap();
    assert!(has(&store, b"before"), "what was committed is still there");
    assert!(!has(&store, b"after"));
    put(&store, b"after", b"1").unwrap();
}

#[test]
fn a_full_disk_loses_nothing_that_was_committed() {
    let disk = Failing::default();
    let store = Redb::on(disk.clone()).unwrap();
    put(&store, b"before", b"1").unwrap();
    disk.space.store(true, Ordering::SeqCst);
    let failed = put(&store, b"large", &vec![1; 50 << 20]).unwrap_err();
    assert!(
        matches!(failed, Error::Full | Error::Uncertain(_)),
        "{failed:?}"
    );
    disk.space.store(false, Ordering::SeqCst);
    drop(store);
    let store = Redb::on(disk).unwrap();
    assert!(has(&store, b"before"));
}

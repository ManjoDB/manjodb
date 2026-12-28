//! The contract of `manjo-graph`, on files, and what is LMDB's own.

use std::cell::Cell;
use std::path::PathBuf;

use manjo_graph::store::{Error, Read, Result, Store, Write, contract};
use manjo_store_lmdb::Lmdb;

const MIB: usize = 1 << 20;

/// A folder of its own, where nothing exists yet.
fn fresh(name: &str) -> PathBuf {
    // The tests of every crate share this folder, and run at the same time.
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let folder = folder.join(env!("CARGO_PKG_NAME")).join(name);
    let _ = std::fs::remove_dir_all(&folder);
    folder
}
fn put(store: &Lmdb, key: &[u8], value: &[u8]) -> Result {
    store.write(|write| write.put(key, value))
}
fn count(store: &Lmdb) -> usize {
    store.read().unwrap().range(&[], None).unwrap().count()
}

#[test]
fn it_keeps_the_contract() {
    let made = Cell::new(0);
    contract::all(|| {
        made.set(made.get() + 1);
        Lmdb::open(fresh(&format!("contract-{}", made.get())), 64 * MIB).unwrap()
    });
}

#[test]
fn it_keeps_the_contract_across_restarts() {
    let folder = fresh("reopening");
    contract::reopening(|| Lmdb::open(&folder, 64 * MIB).unwrap());
}

#[test]
fn a_file_that_is_not_a_store_is_refused_and_left_alone() {
    let folder = fresh("foreign");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("data.mdb");
    let foreign = b"these bytes belong to somebody else, and are longer than a header".repeat(100);
    std::fs::write(&file, &foreign).unwrap();
    let error = Lmdb::open(&folder, MIB).unwrap_err();
    assert!(matches!(error, Error::Io(_) | Error::Corrupt(_)), "{error}");
    assert_eq!(std::fs::read(&file).unwrap(), foreign);
}

#[test]
fn a_store_is_open_only_once() {
    let folder = fresh("twice");
    let first = Lmdb::open(&folder, MIB).unwrap();
    let error = Lmdb::open(&folder, MIB).unwrap_err();
    assert!(
        matches!(&error, Error::Io(what) if what.contains("open")),
        "{error}"
    );
    put(&first, b"still", b"works").unwrap();
    drop(first);
    assert_eq!(count(&Lmdb::open(&folder, MIB).unwrap()), 1);
}

#[test]
fn a_full_store_keeps_what_it_has_and_can_grow() {
    let folder = fresh("full");
    let mut store = Lmdb::open(&folder, MIB).unwrap();
    let mut kept = 0_usize;
    let full = loop {
        match put(&store, &kept.to_be_bytes(), &[1; 5000]) {
            Ok(()) => kept += 1,
            Err(error) => break error,
        }
    };
    assert_eq!(full, Error::Full);
    assert!(kept > 50, "only {kept} fitted");
    assert_eq!(count(&store), kept);
    // Being full does not stop the store: it can still be read, and written to
    // once there is room.
    assert_eq!(put(&store, b"more", &[1; 100_000]), Err(Error::Full));
    store.grow(4 * MIB).unwrap();
    put(&store, b"more", &[1; 100_000]).unwrap();
    assert_eq!(count(&store), kept + 1);
    drop(store);
    // A smaller limit than the data needs does not cut anything off.
    let store = Lmdb::open(&folder, MIB).unwrap();
    assert_eq!(count(&store), kept + 1);
}

#[test]
fn a_large_limit_costs_no_disk_space() {
    let folder = fresh("large");
    let store = Lmdb::open(&folder, 16 << 30).unwrap();
    put(&store, b"a", b"1").unwrap();
    let size = std::fs::metadata(folder.join("data.mdb")).unwrap().len();
    assert!(size < MIB as u64, "{size} bytes");
}

/// Not a test of its own: the other program of the test below.
#[test]
#[ignore = "run by another test"]
fn try_to_open() {
    let path = std::env::var("MANJO_TEST_STORE").unwrap();
    let opened = Lmdb::open(path, MIB);
    println!("opened: {}", opened.is_ok());
}

#[test]
fn another_program_is_kept_out() {
    let path = fresh("two-programs");
    let other = || {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "try_to_open", "--ignored", "--nocapture"]);
        let output = command.env("MANJO_TEST_STORE", &path).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let store = Lmdb::open(&path, MIB).unwrap();
    let refused = other();
    assert!(refused.contains("opened: false"), "{refused}");
    drop(store);
    let let_in = other();
    assert!(let_in.contains("opened: true"), "{let_in}");
}

#[test]
fn running_full_is_never_uncertain() {
    // Overwriting near the limit runs out of room at every stage, and also in
    // the commit, where LMDB writes its list of free pages.
    for size in [40, 900, 2000, 4000, 9000] {
        let store = Lmdb::open(fresh(&format!("full-{size}")), 256 * 1024).unwrap();
        let mut full = 0;
        let mut kept = std::collections::BTreeMap::new();
        for round in 0..600_u32 {
            let key = (round * 7919 % 211).to_be_bytes();
            let value = vec![round as u8; size + round as usize % 97];
            match put(&store, &key, &value) {
                Ok(()) => drop(kept.insert(key.to_vec(), value)),
                Err(error) => {
                    assert_eq!(error, Error::Full, "size {size}, round {round}");
                    full += 1;
                }
            }
            if round % 5 == 4 && kept.len() > 20 {
                let (first, _) = kept.pop_first().unwrap();
                match store.write(|write| write.delete(&first)) {
                    Ok(()) => {}
                    // Removing needs room too, for the changed pages.
                    Err(error) => {
                        assert_eq!(error, Error::Full, "size {size}, round {round}");
                        let value = store.read().unwrap().get(&first).unwrap().unwrap().to_vec();
                        kept.insert(first, value);
                    }
                }
            }
        }
        assert!(full > 0 || size < 900, "size {size} never filled the store");
        assert_eq!(count(&store), kept.len(), "size {size}");
    }
}

#[test]
fn a_store_that_was_never_finished_does_not_get_in_the_way() {
    // A full disk or a crash can leave part of LMDB's first write.
    let folder = fresh("unfinished");
    let unfinished = folder.join("new");
    std::fs::create_dir_all(&unfinished).unwrap();
    std::fs::write(unfinished.join("data.mdb"), vec![0; 4096]).unwrap();
    let store = Lmdb::open(&folder, MIB).unwrap();
    put(&store, b"a", b"1").unwrap();
    assert!(!unfinished.exists());
    drop(store);
    assert_eq!(count(&Lmdb::open(&folder, MIB).unwrap()), 1);
}

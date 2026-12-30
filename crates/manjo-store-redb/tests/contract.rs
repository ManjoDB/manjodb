//! The contract of `manjo-graph`, on files.

use std::cell::Cell;
use std::path::PathBuf;

use manjo_graph::store::{Error, Read, Store, Write, contract};
use manjo_store_redb::Redb;

/// A path in a folder of its own, where nothing exists yet.
fn fresh(name: &str) -> PathBuf {
    // The tests of every crate share this folder, and run at the same time.
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let folder = folder.join(env!("CARGO_PKG_NAME")).join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder.join("data.redb")
}

#[test]
fn it_keeps_the_contract() {
    let made = Cell::new(0);
    contract::all(|| {
        made.set(made.get() + 1);
        Redb::open(fresh(&format!("contract-{}", made.get()))).unwrap()
    });
}

#[test]
fn it_keeps_the_contract_across_restarts() {
    let path = fresh("reopening");
    contract::reopening(|| Redb::open(&path).unwrap());
}

#[test]
fn a_file_that_is_not_a_store_is_refused_and_left_alone() {
    let path = fresh("foreign");
    let foreign = b"these bytes belong to somebody else, and are longer than a header".repeat(100);
    std::fs::write(&path, &foreign).unwrap();
    let error = Redb::open(&path).unwrap_err();
    assert!(matches!(error, Error::Io(_) | Error::Corrupt(_)), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), foreign);
}

#[test]
fn a_store_is_open_only_once() {
    let path = fresh("twice");
    let first = Redb::open(&path).unwrap();
    let error = Redb::open(&path).unwrap_err();
    assert!(
        matches!(&error, Error::Io(what) if what.contains("open")),
        "{error}"
    );
    first.write(|write| write.put(b"still", b"works")).unwrap();
    assert!(first.read().unwrap().get(b"still").unwrap().is_some());
}

/// Not a test of its own: the other program of the test below.
#[test]
#[ignore = "run by another test"]
fn try_to_open() {
    let path = std::env::var("MANJO_TEST_STORE").unwrap();
    let opened = Redb::open(path);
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
    let store = Redb::open(&path).unwrap();
    let refused = other();
    assert!(refused.contains("opened: false"), "{refused}");
    drop(store);
    let let_in = other();
    assert!(let_in.contains("opened: true"), "{let_in}");
}

#[test]
fn a_store_that_was_never_finished_does_not_get_in_the_way() {
    // redb marks a file as its own last. A crash before that leaves one like this,
    // which redb refuses for ever.
    let path = fresh("unfinished");
    let unfinished = path.with_extension("redb.new");
    std::fs::write(&unfinished, vec![0; 73_728]).unwrap();
    let store = Redb::open(&path).unwrap();
    store.write(|write| write.put(b"a", b"1")).unwrap();
    assert!(!unfinished.exists());
    drop(store);
    assert!(
        Redb::open(&path)
            .unwrap()
            .read()
            .unwrap()
            .get(b"a")
            .unwrap()
            .is_some()
    );
}

#[test]
fn an_empty_file_is_not_taken_for_a_new_store() {
    // Something cut it off. Starting over would hide that everything is gone.
    let path = fresh("empty");
    std::fs::write(&path, b"").unwrap();
    let error = Redb::open(&path).unwrap_err();
    assert!(matches!(error, Error::Corrupt(_)), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), b"");
}

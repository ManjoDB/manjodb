//! What every store must do, as tests that any implementation can run. Each
//! function panics when the store breaks the contract.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;

use super::{Error, KEY_BYTES, Read, Result, Store, Write};

type Pairs = Vec<(Vec<u8>, Vec<u8>)>;

fn value(read: &impl Read, key: &[u8]) -> Option<Vec<u8>> {
    read.get(key).unwrap().map(|bytes| bytes.as_ref().to_vec())
}
fn pairs(read: &impl Read, from: &[u8], to: Option<&[u8]>) -> Pairs {
    let entries = read.range(from, to).unwrap();
    let entries = entries.map(|entry| {
        let (key, value) = entry.unwrap();
        (key.as_ref().to_vec(), value.as_ref().to_vec())
    });
    entries.collect()
}
fn everything(read: &impl Read) -> Pairs {
    pairs(read, &[], None)
}
fn put<S: Store>(store: &S, key: &[u8], value: &[u8]) {
    store.write(|write| write.put(key, value)).unwrap();
}

/// Runs every check on new, empty stores.
pub fn all<S: Store>(new: impl Fn() -> S) {
    order_and_ranges(&new());
    sizes(&new());
    keys_that_cannot_exist(&new());
    a_writer_reads_its_own_changes(&new());
    a_failed_write_changes_nothing(&new());
    a_panic_in_a_write_changes_nothing(&new());
    snapshots_do_not_move(&new());
    readers_and_a_writer_do_not_wait(&new());
    writers_take_turns(&new());
    for seed in 1..=20 {
        random_history(&new(), seed);
    }
}

/// Runs the checks that close a store and open it again. `open` opens the same
/// store each time, which is empty at first.
pub fn reopening<S: Store>(open: impl Fn() -> S) {
    let mut dice = Dice(99);
    let mut model = BTreeMap::new();
    for _ in 0..10 {
        let store = open();
        assert_eq!(
            everything(&store.read().unwrap()),
            listed(&model),
            "after opening"
        );
        for _ in 0..5 {
            step(&store, &mut model, &mut dice);
        }
        // A write that fails just before closing leaves nothing behind.
        let given_up: Result = store.write(|write| {
            write.put(b"given up", b"x")?;
            Err(Error::Full)
        });
        assert_eq!(given_up, Err(Error::Full));
    }
    assert_eq!(everything(&open().read().unwrap()), listed(&model));
}

fn order_and_ranges<S: Store>(store: &S) {
    assert_eq!(
        everything(&store.read().unwrap()),
        [],
        "a new store is empty"
    );
    // In byte order, which is neither the order of insertion nor of length.
    let keys: [&[u8]; 8] = [
        &[0],
        &[0, 0],
        &[0, 1],
        b"a",
        b"a\0",
        b"ab",
        b"b",
        &[255, 255],
    ];
    let written = store.write(|write| {
        for index in [3, 7, 0, 5, 1, 6, 4, 2] {
            write.put(keys[index], &[index as u8])?;
        }
        Ok::<_, Error>(())
    });
    written.unwrap();
    let all: Pairs = (0..8).map(|i| (keys[i].to_vec(), vec![i as u8])).collect();
    let read = store.read().unwrap();
    assert_eq!(everything(&read), all);
    assert_eq!(
        pairs(&read, b"a", Some(b"b")),
        all[3..6],
        "the end is left out"
    );
    assert_eq!(pairs(&read, b"a\0", None), all[4..], "the start is not");
    assert_eq!(
        pairs(&read, b"aa", Some(b"zz")),
        all[5..7],
        "bounds need not exist"
    );
    assert_eq!(pairs(&read, b"a", Some(b"a")), []);
    assert_eq!(
        pairs(&read, b"b", Some(b"a")),
        [],
        "a range that ends too early"
    );
    assert_eq!(value(&read, b"ab"), Some(vec![5]));
    assert_eq!(value(&read, b"abc"), None);
}

fn sizes<S: Store>(store: &S) {
    let longest = vec![7; KEY_BYTES];
    let large: Vec<u8> = (0..1 << 20).map(|i: u32| (i % 251) as u8).collect();
    put(store, &longest, &large);
    put(store, b"empty", b"");
    let refused = store.write(|write| {
        assert!(matches!(write.put(b"", b"x"), Err(Error::Size(_))));
        let over = vec![7; KEY_BYTES + 1];
        assert!(matches!(write.put(&over, b"x"), Err(Error::Size(_))));
        // A refused key does not spoil the transaction.
        write.put(b"after", b"y")
    });
    refused.unwrap();
    let read = store.read().unwrap();
    assert_eq!(value(&read, &longest), Some(large));
    assert_eq!(value(&read, b"empty"), Some(vec![]), "empty is not missing");
    assert_eq!(value(&read, b"after"), Some(b"y".to_vec()));
    assert_eq!(everything(&read).len(), 3);
}

/// Asking for a key of a size no store takes finds nothing. It is not an error.
fn keys_that_cannot_exist<S: Store>(store: &S) {
    let longest = vec![7; KEY_BYTES];
    let over = vec![7; KEY_BYTES + 1];
    let keys: [&[u8]; 4] = [b"\x06", &longest, b"\x07\x08", b"\x08"];
    let written = store.write(|write| {
        for key in keys {
            write.put(key, b"x")?;
        }
        write.delete(b"")?;
        write.delete(&over)?;
        assert_eq!(value(write, &over), None);
        Ok::<_, Error>(())
    });
    written.unwrap();
    let read = store.read().unwrap();
    assert_eq!(value(&read, b""), None);
    assert_eq!(value(&read, &over), None);
    // As a bound, it still has its place in the order: just after its first bytes.
    let found = |from, to| pairs(&read, from, to).into_iter().map(|(key, _)| key);
    assert!(found(&[], Some(&over)).eq(keys[..2].iter().map(|k| k.to_vec())));
    assert!(found(&over, None).eq(keys[2..].iter().map(|k| k.to_vec())));
    assert_eq!(pairs(&read, &over, Some(&over)), []);
    assert_eq!(pairs(&read, &[], Some(&[])), []);
}

fn a_writer_reads_its_own_changes<S: Store>(store: &S) {
    put(store, b"a", b"old");
    put(store, b"b", b"old");
    let done = store.write(|write| {
        write.put(b"a", b"new")?;
        write.delete(b"b")?;
        write.delete(b"never there")?;
        write.put(b"c", b"new")?;
        assert_eq!(value(write, b"a"), Some(b"new".to_vec()));
        assert_eq!(value(write, b"b"), None);
        let keys: Vec<_> = everything(write).into_iter().map(|(key, _)| key).collect();
        assert_eq!(keys, [b"a", b"c"]);
        // Nobody else sees them yet.
        let outside = store.read()?;
        assert_eq!(value(&outside, b"a"), Some(b"old".to_vec()));
        assert_eq!(value(&outside, b"c"), None);
        Ok::<_, Error>(everything(write).len())
    });
    assert_eq!(done, Ok(2), "the closure's value comes back");
}

fn a_failed_write_changes_nothing<S: Store>(store: &S) {
    put(store, b"a", b"1");
    #[derive(Debug, PartialEq)]
    struct Mine;
    impl From<Error> for Mine {
        fn from(error: Error) -> Self {
            panic!("the store failed: {error}")
        }
    }
    let failed: Result<(), Mine> = store.write(|write| {
        write.put(b"a", b"2")?;
        write.put(b"b", b"2")?;
        Err(Mine)
    });
    assert_eq!(failed, Err(Mine), "the closure's own error comes back");
    assert_eq!(
        everything(&store.read().unwrap()),
        [(b"a".to_vec(), b"1".to_vec())]
    );
    put(store, b"c", b"3");
}

fn a_panic_in_a_write_changes_nothing<S: Store>(store: &S) {
    put(store, b"a", b"1");
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        let _: Result = store.write(|write| {
            write.delete(b"a")?;
            // Quietly: this does not print a message.
            std::panic::resume_unwind(Box::new("stop"))
        });
    }));
    assert!(panicked.is_err());
    assert_eq!(value(&store.read().unwrap(), b"a"), Some(b"1".to_vec()));
    put(store, b"b", b"2");
    assert_eq!(
        everything(&store.read().unwrap()).len(),
        2,
        "and the store still works"
    );
}

fn snapshots_do_not_move<S: Store>(store: &S) {
    let mut held = Vec::new();
    for round in 0..50_u8 {
        held.push((round, store.read().unwrap()));
        let written = store.write(|write| {
            write.put(b"round", &[round])?;
            write.put(&[1, round], &vec![round; 3000])?;
            match round.checked_sub(1) {
                Some(before) => write.delete(&[1, before]),
                None => Ok(()),
            }
        });
        written.unwrap();
    }
    for (round, read) in &held {
        let expected: Pairs = match round.checked_sub(1) {
            None => vec![],
            Some(last) => vec![
                (vec![1, last], vec![last; 3000]),
                (b"round".to_vec(), vec![last]),
            ],
        };
        assert_eq!(everything(read), expected, "the snapshot of round {round}");
    }
}

fn readers_and_a_writer_do_not_wait<S: Store>(store: &S) {
    put(store, b"n", &[0]);
    let (to_reader, from_writer) = mpsc::channel();
    let (to_writer, from_reader) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let wait = || from_writer.recv().unwrap();
            wait();
            // The writer is in the middle of its transaction.
            let during = store.read().unwrap();
            assert_eq!(value(&during, b"n"), Some(vec![0]));
            to_writer.send(()).unwrap();
            wait();
            // It has committed, although this snapshot is still held.
            assert_eq!(value(&during, b"n"), Some(vec![0]));
            assert_eq!(value(&store.read().unwrap(), b"n"), Some(vec![1]));
        });
        let written = store.write(|write| {
            write.put(b"n", &[1])?;
            to_reader.send(()).unwrap();
            from_reader.recv().unwrap();
            Ok::<_, Error>(())
        });
        written.unwrap();
        to_reader.send(()).unwrap();
    });
}

fn writers_take_turns<S: Store>(store: &S) {
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..25 {
                    let written = store.write(|write| {
                        let count = value(write, b"count").map_or(0, |bytes| bytes[0]);
                        write.put(b"count", &[count + 1])
                    });
                    written.unwrap();
                }
            });
        }
    });
    let count = value(&store.read().unwrap(), b"count");
    assert_eq!(count, Some(vec![100]), "no update is lost");
}

/// A small generator, so that a failure can be repeated.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
    /// Few enough keys that they meet, and some that are prefixes of others.
    fn key(&mut self) -> Vec<u8> {
        (0..=self.roll(3))
            .map(|_| self.roll(4) as u8 * 85)
            .collect()
    }
}

type Model = BTreeMap<Vec<u8>, Vec<u8>>;

fn listed(model: &Model) -> Pairs {
    model.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// One write of up to 30 changes, committed or given up, on the store and the model.
fn step<S: Store>(store: &S, model: &mut Model, dice: &mut Dice) {
    let mut next = model.clone();
    let keep = dice.roll(4) > 0;
    let done = store.write(|write| {
        for _ in 0..dice.roll(30) {
            let key = dice.key();
            if dice.roll(3) == 0 {
                write.delete(&key)?;
                next.remove(&key);
            } else {
                let size = [0, 10, 500, 9000][dice.roll(4) as usize];
                let value = vec![dice.roll(256) as u8; size];
                write.put(&key, &value)?;
                next.insert(key, value);
            }
        }
        assert_eq!(everything(write), listed(&next), "inside the write");
        if keep { Ok(()) } else { Err(Error::Full) }
    });
    assert_eq!(done.is_ok(), keep);
    if keep {
        *model = next;
    }
}

fn random_history<S: Store>(store: &S, seed: u64) {
    let mut dice = Dice(seed * 0x9e37_79b9);
    let mut model = Model::new();
    for _ in 0..30 {
        step(store, &mut model, &mut dice);
        let read = store.read().unwrap();
        assert_eq!(everything(&read), listed(&model), "seed {seed}");
        let (from, to) = (dice.key(), dice.key());
        let within = listed(&model)
            .into_iter()
            .filter(|(k, _)| *k >= from && *k < to);
        assert_eq!(
            pairs(&read, &from, Some(&to)),
            within.collect::<Pairs>(),
            "seed {seed}"
        );
        let key = dice.key();
        assert_eq!(value(&read, &key), model.get(&key).cloned(), "seed {seed}");
    }
}

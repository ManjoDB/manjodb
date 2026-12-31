//! `check` on random databases with random damage, and rebuilding what can be.

use std::collections::BTreeMap;

use manjo_core::{Catalog, CatalogId, EdgeId, NodeId, Value};
use manjo_graph::check::{Depth, Kind, Report, check, inspect};
use manjo_graph::layout::{Key, Properties, PropertyKey};
use manjo_graph::store::{Memory, Read as _, Store as _, Write as _};
use manjo_graph::sum::{seal, unseal};
use manjo_graph::{Graph, Identity, Request, rebuild};

const NEW: Identity = Identity {
    database: [1; 16],
    timeline: [2; 16],
};
/// `ANY` joins each of its sources with each of its targets, and `SOME` does not.
const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {
    "A": {"properties": {"key": {"kind": "int", "unique": true}, "size": {"kind": "int", "index": true, "optional": true}}},
    "B": {"undeclared": "allow"},
    "C": {}},
  "relationshipTypes": {
    "ANY": {"endpoints": [{"from": "A", "to": "B"}, {"from": "A", "to": "A"}], "undeclared": "allow"},
    "SOME": {"endpoints": [{"from": "A", "to": "B"}, {"from": "B", "to": "C"}]}}}"#;

const SEED: u64 = 0x9e37_79b9_7f4a_7c15;

type Entries = BTreeMap<Vec<u8>, Vec<u8>>;

/// A small generator, so that a failure can be repeated.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }
    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.roll(from.len())]
    }
}

fn entries(graph: &Graph<Memory>) -> Entries {
    let read = graph.store().read().unwrap();
    let all = read.range(&[], None).unwrap().map(|entry| {
        let (key, value) = entry.unwrap();
        (key.to_vec(), value.to_vec())
    });
    all.collect()
}
fn store(entries: &Entries) -> Memory {
    let store = Memory::default();
    let put = store.write(|write| {
        let mut all = entries.iter();
        all.try_for_each(|(key, value)| write.put(key, value))
    });
    put.unwrap();
    store
}
fn open(entries: &Entries) -> Graph<Memory> {
    Graph::open(store(entries), NEW).unwrap()
}
fn full(graph: &Graph<Memory>) -> Report {
    inspect(graph, Depth::Full).unwrap()
}

/// Some commits of nodes, edges, changes, and removals. Some lists are long enough for
/// several blocks.
fn random(dice: &mut Dice, commits: usize) -> Graph<Memory> {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let graph = Graph::open(Memory::default(), NEW).unwrap();
    let graph = graph.with_schema(&catalog).unwrap();
    let node_type = |name: &str| catalog.node_type(name).unwrap().id;
    let (a, b, c) = (node_type("A"), node_type("B"), node_type("C"));
    let any = catalog.relationship_type("ANY").unwrap().id;
    let some = catalog.relationship_type("SOME").unwrap().id;
    let property = |name: &str| catalog.node_type("A").unwrap().properties[name].id;
    let (key, size) = (property("key"), property("size"));
    let mut nodes: Vec<(NodeId, CatalogId)> = Vec::new();
    let mut edges: Vec<EdgeId> = Vec::new();
    for n in 0..commits {
        let request = Request {
            id: [n as u8 + 1; 16],
            fingerprint: [0; 32],
            principal: "me".to_owned(),
            time: 0,
        };
        let done = graph.write(&request, |tx| {
            for _ in 0..1 + dice.roll(6) {
                let of = *dice.pick(&[a, a, b, c]);
                let mut properties = Properties::new();
                if of == a {
                    let unique = Value::Int(nodes.len() as i64);
                    properties.insert(PropertyKey::Declared(key), unique);
                    if dice.roll(2) == 0 {
                        let value = Value::Int(dice.roll(3) as i64);
                        properties.insert(PropertyKey::Declared(size), value);
                    }
                }
                nodes.push((tx.add_node(of, properties)?, of));
            }
            let many = if dice.roll(8) == 0 { 300 } else { 5 };
            let hub = *dice.pick(&nodes);
            for _ in 0..dice.roll(many) {
                let (from, to) = match dice.roll(2) {
                    0 => (hub, *dice.pick(&nodes)),
                    _ => (*dice.pick(&nodes), *dice.pick(&nodes)),
                };
                let of = match (from.1, to.1) {
                    (f, t) if f == a && t == b => *dice.pick(&[any, some]),
                    (f, t) if f == a && t == a => any,
                    (f, t) if f == b && t == c => some,
                    _ => continue,
                };
                edges.push(tx.add_edge(of, from.0, to.0, Properties::new())?);
            }
            for _ in 0..dice.roll(4).min(edges.len()) {
                let gone = edges.swap_remove(dice.roll(edges.len()));
                tx.remove_edge(gone)?;
            }
            Ok(Vec::new())
        });
        done.unwrap();
    }
    graph
}

/// Changes one entry of the families 2 to 7, with a right checksum. Returns its key.
fn damage(dice: &mut Dice, entries: &mut Entries) -> Vec<u8> {
    let family = 2 + dice.roll(6) as u8;
    let of: Vec<Vec<u8>> = entries
        .keys()
        .filter(|key| key[0] == family)
        .cloned()
        .collect();
    if of.is_empty() {
        return damage(dice, entries);
    }
    let one = dice.pick(&of).clone();
    let other = dice.pick(&of).clone();
    let value = |key: &[u8], entries: &Entries| {
        let sound = unseal(key, &entries[key][..]).unwrap();
        sound.as_ref().to_vec()
    };
    match dice.roll(4) {
        0 => drop(entries.remove(&one)),
        // The content of another entry.
        1 => {
            let content = value(&other, entries);
            entries.insert(one.clone(), seal(&one, &content));
        }
        // The same content once more, under a key nearby.
        2 => {
            let content = value(&one, entries);
            let mut key = one.clone();
            let at = key.len() - 1;
            key[at] = key[at].wrapping_add(1 + dice.roll(3) as u8);
            if !entries.contains_key(&key) {
                entries.insert(key.clone(), seal(&key, &content));
            }
            return key;
        }
        // One bit of its content.
        _ => {
            let mut content = value(&one, entries);
            let at = dice.roll(content.len());
            content[at] ^= 1 << dice.roll(8);
            entries.insert(one.clone(), seal(&one, &content));
        }
    }
    one
}

#[test]
fn random_damage_is_noticed_and_what_is_derived_can_be_made_again() {
    let mut dice = Dice(SEED);
    let (mut rebuilt, mut refused) = (0, 0);
    // More with `CHECK_ROUNDS=400 cargo test --release`.
    let rounds = std::env::var("CHECK_ROUNDS").ok();
    let rounds = rounds.map_or(12, |rounds| rounds.parse().unwrap());
    for round in 0..rounds {
        let commits = 3 + dice.roll(20);
        let graph = random(&mut dice, commits);
        let whole = entries(&graph);
        let report = full(&graph);
        assert!(report.is_sound() && report.more == 0, "{report:?}");
        assert!(inspect(&graph, Depth::Quick).unwrap().is_sound());
        for _ in 0..60 {
            let mut broken = whole.clone();
            let key = damage(&mut dice, &mut broken);
            if broken == whole {
                continue;
            }
            let graph = open(&broken);
            let report = full(&graph);
            let shown = format!("round {round}, {:?}: {report:?}", Key::decode(&key));
            assert!(!report.is_sound(), "{shown}");
            let derived = (5..=7).contains(&key[0]);
            assert_eq!(report.can_be_rebuilt(), derived, "{shown}");
            let to = Memory::default();
            if !derived {
                refused += 1;
                continue;
            }
            rebuild(graph.store(), &to).unwrap();
            let again = Graph::open(to, NEW).unwrap();
            assert!(full(&again).is_sound(), "{shown}\n{:?}", full(&again));
            // Nothing else has changed.
            let records = |all: &Entries| -> Entries {
                let all = all.iter().filter(|(key, _)| !(5..=7).contains(&key[0]));
                all.map(|(k, v)| (k.clone(), v.clone())).collect()
            };
            assert_eq!(records(&entries(&again)), records(&whole), "{shown}");
            rebuilt += 1;
        }
    }
    assert!(
        rebuilt > 20 * rounds && refused > 20 * rounds,
        "{rebuilt} and {refused}"
    );
}

/// Damage that adds up to the right number of entries, or looks right from one side.
#[test]
fn damage_that_evens_out_is_noticed() {
    let mut dice = Dice(SEED);
    for _ in 0..12 {
        let graph = random(&mut dice, 12);
        let whole = entries(&graph);
        for family in 5..=7 {
            let mut broken = whole.clone();
            for _ in 0..2 {
                let of: Vec<Vec<u8>> = broken.keys().filter(|k| k[0] == family).cloned().collect();
                if of.len() < 2 {
                    continue;
                }
                let (one, other) = (dice.pick(&of).clone(), dice.pick(&of).clone());
                let content = |key: &[u8]| unseal(key, &broken[key][..]).unwrap().as_ref().to_vec();
                let (first, second) = (content(&one), content(&other));
                broken.insert(one.clone(), seal(&one, &second));
                broken.insert(other.clone(), seal(&other, &first));
            }
            let report = full(&open(&broken));
            assert_eq!(report.is_sound(), broken == whole, "{family}: {report:?}");
            assert!(report.can_be_rebuilt(), "{report:?}");
        }
    }
}

#[test]
fn a_wrong_checksum_is_of_the_kind_of_its_entry() {
    let graph = random(&mut Dice(SEED), 10);
    let whole = entries(&graph);
    let kinds = [
        (1, Kind::Metadata),
        (2, Kind::Catalog),
        (3, Kind::Node),
        (4, Kind::Edge),
        (5, Kind::Adjacency),
        (6, Kind::Membership),
        (7, Kind::Index),
        (9, Kind::Receipt),
        (10, Kind::Log),
    ];
    for (family, kind) in kinds {
        let mut broken = whole.clone();
        // The last one: the first of the metadata is in use before the check.
        let key = broken.keys().rfind(|key| key[0] == family);
        let key = key.unwrap_or_else(|| panic!("{kind:?}")).clone();
        let value = broken.get_mut(&key).unwrap();
        let at = value.len() - 1;
        value[at] ^= 1;
        let report = full(&open(&broken));
        let found = report.problems.iter().any(|problem| problem.kind == kind);
        assert!(found, "{kind:?}: {report:?}");
        assert_eq!(report.can_be_rebuilt(), kind.is_derived(), "{report:?}");
    }
}

#[test]
fn many_problems_are_counted_and_not_listed() {
    let graph = random(&mut Dice(SEED), 60);
    let mut broken = entries(&graph);
    let members = broken.keys().filter(|key| key[0] == 6).count();
    assert!(members > 120, "{members}");
    broken.retain(|key, _| key[0] != 6);
    let report = full(&open(&broken));
    assert_eq!(report.problems.len(), 100);
    assert!(report.problems.iter().all(|p| p.kind == Kind::Membership));
    // Hundreds of times the same: it can still be made again.
    assert!(report.can_be_rebuilt());
    let quick = inspect(&open(&broken), Depth::Quick).unwrap();
    assert!(!quick.is_sound() && !quick.unchecked.is_empty());
}

/// What a crash of the machine cannot do, and a mistake in this code could.
#[test]
fn the_text_of_a_problem_names_the_object() {
    let graph = random(&mut Dice(SEED), 10);
    let mut broken = entries(&graph);
    let key = broken.keys().rfind(|key| key[0] == 6).unwrap().clone();
    broken.remove(&key);
    let Ok(Key::Member { node, .. }) = Key::decode(&key) else {
        panic!("{key:?}")
    };
    let report = full(&open(&broken));
    assert_eq!(report.problems.len(), 1, "{report:?}");
    assert_eq!(report.problems[0].element, Some(node.into()));
    assert_eq!(check(&open(&broken), true).unwrap().len(), 1);
}

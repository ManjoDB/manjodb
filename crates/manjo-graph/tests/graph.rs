//! The graph on a store in memory.

use std::collections::{BTreeMap, BTreeSet};

use manjo_core::{Catalog, CatalogId, Change, EdgeId, Kind, NodeId, Part, Step, Target, Value};
use manjo_graph::check::check;
use manjo_graph::layout::{
    BLOCK, CatalogRecord, Direction, Key, MigrationRecord, Properties, PropertyKey, Sort, State,
    encode_block, encode_next_catalog_id, encode_number,
};
use manjo_graph::store::{Memory, Read, Store, Write};
use manjo_graph::sum::seal;
use manjo_graph::{
    Effect, Element, Error, Graph, Identity, Limits, Request, Transaction, unrecorded_id,
};

const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {
    "Person": {"undeclared": "allow", "properties": {
      "key": {"kind": "string", "unique": true, "optional": true},
      "age": {"kind": "int", "index": true, "optional": true},
      "note": {"kind": "string", "optional": true}}},
    "Place": {}},
  "relationshipTypes": {
    "KNOWS": {"endpoints": [{"from": "Person", "to": "Person"}]},
    "LIVES_IN": {"endpoints": [{"from": "Person", "to": "Place"}]}}}"#;

const NEW: Identity = Identity {
    database: [1; 16],
    timeline: [2; 16],
};

type Db = Graph<Memory>;

struct Names {
    person: CatalogId,
    place: CatalogId,
    knows: CatalogId,
    lives: CatalogId,
    key: PropertyKey,
    age: PropertyKey,
    note: PropertyKey,
    key_index: CatalogId,
}

fn names(catalog: &Catalog) -> Names {
    let person = catalog.node_type("Person").unwrap();
    let property = |name| PropertyKey::Declared(person.properties[name].id);
    Names {
        person: person.id,
        place: catalog.node_type("Place").unwrap().id,
        knows: catalog.relationship_type("KNOWS").unwrap().id,
        lives: catalog.relationship_type("LIVES_IN").unwrap().id,
        key: property("key"),
        age: property("age"),
        note: property("note"),
        key_index: person.properties["key"].index.unwrap(),
    }
}
fn database() -> (Db, Names) {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let db = Graph::open(Memory::default(), NEW).unwrap();
    // This is commit 1.
    (db.with_schema(&catalog).unwrap(), names(&catalog))
}
fn request(n: u64) -> Request {
    let mut id = [0; 16];
    id[8..].copy_from_slice(&n.to_be_bytes());
    Request {
        id,
        fingerprint: [n as u8; 32],
        principal: "tester".to_owned(),
        time: 1000 + n as i64,
    }
}
fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}
fn node(id: u64) -> NodeId {
    NodeId::new(id).unwrap()
}
fn edge(id: u64) -> EdgeId {
    EdgeId::new(id).unwrap()
}
fn sound(db: &Db) {
    assert_eq!(check(db, true).unwrap(), Vec::<String>::new());
}
fn neighbors(db: &Db, at: u64, direction: Direction, type_id: CatalogId) -> Vec<(u64, u64)> {
    let read = db.read().unwrap();
    let found = read.neighbors(node(at), direction, type_id).unwrap();
    let found = found.map(|n| n.unwrap()).map(|(e, n)| (e.get(), n.get()));
    found.collect()
}

#[test]
fn a_new_database_is_empty_and_sound() {
    let (db, _) = database();
    sound(&db);
    assert_eq!(db.read().unwrap().commit_seq().unwrap(), 1);
}

#[test]
fn what_is_committed_reads_back() {
    let (db, n) = database();
    let receipt = db
        .write(&request(1), |tx| {
            let ann = tx.add_node(n.person, [(n.age.clone(), Value::Int(50))].into())?;
            let ben = tx.add_node(n.person, Properties::new())?;
            let home = tx.add_node(n.place, Properties::new())?;
            assert_eq!([ann, ben, home], [node(1), node(2), node(3)]);
            tx.add_edge(n.knows, ann, ben, Properties::new())?;
            tx.add_edge(n.lives, ann, home, Properties::new())?;
            tx.add_edge(n.knows, ann, ben, Properties::new())?;
            tx.add_edge(n.knows, ann, ann, Properties::new())?;
            Ok(b"done".to_vec())
        })
        .unwrap();
    assert_eq!((receipt.commit_seq, receipt.state), (2, State::Committed));
    sound(&db);
    // By edge ID, one type at a time. A self-loop is seen from both sides.
    assert_eq!(
        neighbors(&db, 1, Direction::Out, n.knows),
        [(1, 2), (3, 2), (4, 1)]
    );
    assert_eq!(neighbors(&db, 1, Direction::In, n.knows), [(4, 1)]);
    assert_eq!(neighbors(&db, 2, Direction::In, n.knows), [(1, 1), (3, 1)]);
    assert_eq!(neighbors(&db, 3, Direction::In, n.lives), [(2, 1)]);
    let read = db.read().unwrap();
    let people: Vec<_> = read
        .members(n.person)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(people, [node(1), node(2)]);
    let ann = read.node(node(1)).unwrap().unwrap();
    assert_eq!(ann.properties[&n.age], Value::Int(50));
    assert!(read.node(node(4)).unwrap().is_none());
    assert_eq!(read.receipt(&request(1).id).unwrap().unwrap(), receipt);
    let entry = read.log(2).unwrap().unwrap();
    assert_eq!((entry.request, entry.changes.len()), (request(1).id, 7));
}

#[test]
fn a_repeated_request_is_not_run_again() {
    let (db, n) = database();
    let add = |tx: &mut Transaction<'_, _>| {
        tx.add_node(n.person, Properties::new())?;
        Ok(vec![7])
    };
    let first = db.write(&request(1), add).unwrap();
    let second = db.write(&request(1), |_| panic!("it ran again")).unwrap();
    assert_eq!(first, second);
    let mut other = request(1);
    other.fingerprint = [99; 32];
    assert_eq!(db.write(&other, add), Err(Error::Conflict));
    let mut other = request(1);
    other.principal = "somebody else".to_owned();
    assert_eq!(db.write(&other, add), Err(Error::Conflict));
    assert_eq!(db.read().unwrap().members(n.person).unwrap().count(), 1);
}

#[test]
fn a_write_can_leave_no_receipt() {
    let (db, n) = database();
    let mut unrecorded = request(1);
    unrecorded.id = unrecorded_id([0xff; 16]);
    let done = db.write_unrecorded(&unrecorded, |tx| tx.add_node(n.place, Properties::new()));
    assert_eq!(done, Ok((node(1), 2)));
    let read = db.read().unwrap();
    assert_eq!(read.receipt(&unrecorded.id), Ok(None));
    assert_eq!(read.log(2).unwrap().unwrap().request, unrecorded.id);
    // `check` misses the receipt of a request, and not of this.
    sound(&db);
}

#[test]
fn a_write_says_what_it_has_done_so_far() {
    let (db, n) = database();
    db.write(&request(1), |tx| {
        for _ in 0..3 {
            tx.add_node(n.person, Properties::new())?;
        }
        tx.add_edge(n.knows, node(1), node(2), Properties::new())?;
        assert_eq!(tx.effects()?.len(), 4);
        Ok(vec![])
    })
    .unwrap();
    let age = |years| Some(Value::Int(years));
    let done = db.write(&request(2), |tx| {
        tx.set(Element::Node(node(1)), n.age.clone(), age(1))?;
        tx.set(Element::Node(node(2)), n.age.clone(), age(1))?;
        tx.set(Element::Node(node(2)), n.age.clone(), None)?;
        tx.remove_node(node(3), false)?;
        tx.remove_edge(edge(1))?;
        let new = tx.add_node(n.place, Properties::new())?;
        let short = tx.add_node(n.place, Properties::new())?;
        tx.remove_node(short, false)?;
        let wanted = [
            (Element::Node(node(1)), n.person, Effect::Updated),
            (Element::Node(node(3)), n.person, Effect::Removed),
            (Element::Node(new), n.place, Effect::Created),
            (Element::Edge(edge(1)), n.knows, Effect::Removed),
        ];
        assert_eq!(tx.effects()?, wanted);
        // The limit counts all six objects.
        tx.allow_objects(6);
        tx.set(Element::Node(node(1)), n.age.clone(), age(2))?;
        let more = tx.add_node(n.place, Properties::new());
        assert_eq!(more, Err(Error::TooManyObjects));
        Err(Error::Conflict)
    });
    assert_eq!(done, Err(Error::Conflict));
}

#[test]
fn a_failed_write_leaves_no_trace_and_uses_no_id() {
    let (db, n) = database();
    let failed = db.write(&request(1), |tx| {
        tx.add_node(n.person, Properties::new())?;
        Err(Error::Conflict)
    });
    assert_eq!(failed, Err(Error::Conflict));
    assert!(
        db.read()
            .unwrap()
            .receipt(&request(1).id)
            .unwrap()
            .is_none()
    );
    let done = db.write(&request(1), |tx| {
        assert_eq!(tx.add_node(n.person, Properties::new())?, node(1));
        Ok(vec![])
    });
    assert_eq!(done.unwrap().commit_seq, 2);
    sound(&db);
}

#[test]
fn a_write_that_changes_nothing_has_a_receipt_and_no_log_entry() {
    let (db, n) = database();
    let age = |years| Some(Value::Int(years));
    db.write(&request(1), |tx| {
        tx.add_node(n.person, [(n.age.clone(), Value::Int(1))].into())?;
        Ok(vec![])
    })
    .unwrap();
    let receipt = db.write(&request(2), |tx| {
        // There and back, and an object that did not outlive the write.
        tx.set(Element::Node(node(1)), n.age.clone(), age(2))?;
        tx.set(Element::Node(node(1)), n.age.clone(), age(1))?;
        let short = tx.add_node(n.place, Properties::new())?;
        tx.remove_node(short, false)?;
        Ok(vec![])
    });
    assert_eq!(receipt.unwrap().commit_seq, 2);
    let read = db.read().unwrap();
    assert_eq!(read.commit_seq().unwrap(), 2);
    assert!(read.log(3).unwrap().is_none());
    sound(&db);
    // Its ID was used, and is not used again.
    let next = db.write(&request(3), |tx| {
        assert_eq!(tx.add_node(n.place, Properties::new())?, node(3));
        Ok(vec![])
    });
    assert_eq!(next.unwrap().commit_seq, 3);
}

#[test]
fn edges_need_ends_that_exist_and_fit() {
    let (db, n) = database();
    db.write(&request(1), |tx| {
        let ann = tx.add_node(n.person, Properties::new())?;
        let home = tx.add_node(n.place, Properties::new())?;
        let none = Properties::new;
        let missing = Error::NotFound(Element::Node(node(9)));
        assert_eq!(
            tx.add_edge(n.knows, ann, node(9), none()),
            Err(missing.clone())
        );
        assert_eq!(tx.add_edge(n.knows, node(9), ann, none()), Err(missing));
        assert_eq!(
            tx.add_edge(n.lives, home, ann, none()),
            Err(Error::NotAllowed)
        );
        assert_eq!(
            tx.add_edge(n.person, ann, ann, none()),
            Err(Error::NotAllowed)
        );
        assert_eq!(tx.add_node(n.knows, none()), Err(Error::NotAllowed));
        Ok(vec![])
    })
    .unwrap();
    sound(&db);
}

#[test]
fn a_node_with_edges_is_removed_only_with_them() {
    let (db, n) = database();
    db.write(&request(1), |tx| {
        let [a, b] = [(); 2].map(|()| tx.add_node(n.person, Properties::new()).unwrap());
        for (from, to) in [(a, b), (b, a), (a, a), (b, b)] {
            tx.add_edge(n.knows, from, to, Properties::new())?;
        }
        Ok(vec![])
    })
    .unwrap();
    let refused = db.write(&request(2), |tx| {
        tx.remove_node(node(1), false)?;
        Ok(vec![])
    });
    assert_eq!(refused, Err(Error::HasEdges(node(1))));
    db.write(&request(3), |tx| {
        tx.remove_node(node(1), true)?;
        assert_eq!(
            tx.remove_edge(edge(1)),
            Err(Error::NotFound(Element::Edge(edge(1))))
        );
        Ok(vec![])
    })
    .unwrap();
    assert_eq!(neighbors(&db, 2, Direction::Out, n.knows), [(4, 2)]);
    let read = db.read().unwrap();
    assert_eq!(
        read.log(3).unwrap().unwrap().changes.len(),
        4,
        "a node and three edges"
    );
    sound(&db);
}

#[test]
fn unique_values_are_checked_at_the_end() {
    let (db, n) = database();
    let keyed = |value: &str| Properties::from([(n.key.clone(), text(value))]);
    db.write(&request(1), |tx| {
        tx.add_node(n.person, keyed("a"))?;
        tx.add_node(n.person, keyed("b"))?;
        // Nodes without the property do not clash.
        tx.add_node(n.person, Properties::new())?;
        tx.add_node(n.person, Properties::new())?;
        Ok(vec![])
    })
    .unwrap();
    let find = |value: &str| {
        let PropertyKey::Declared(index) = n.key else {
            unreachable!()
        };
        db.read().unwrap().find(index, &text(value)).unwrap()
    };
    assert_eq!((find("a"), find("c")), (Some(node(1)), None));
    let swap = |tx: &mut Transaction<'_, _>| {
        tx.set(Element::Node(node(1)), n.key.clone(), Some(text("b")))?;
        tx.set(Element::Node(node(2)), n.key.clone(), Some(text("a")))?;
        Ok(vec![])
    };
    db.write(&request(2), swap).unwrap();
    assert_eq!((find("a"), find("b")), (Some(node(2)), Some(node(1))));
    let clash = db.write(&request(3), |tx| {
        tx.add_node(n.person, keyed("a"))?;
        Ok(vec![])
    });
    assert!(matches!(clash, Err(Error::NotUnique { .. })), "{clash:?}");
    // An index that is not unique takes the same value twice.
    db.write(&request(4), |tx| {
        for _ in 0..2 {
            tx.add_node(n.person, [(n.age.clone(), Value::Int(5))].into())?;
        }
        Ok(vec![])
    })
    .unwrap();
    let long = db.write(&request(5), |tx| {
        tx.add_node(n.person, keyed(&"x".repeat(479)))?;
        Ok(vec![])
    });
    assert_eq!(long, Err(Error::TooLong));
    sound(&db);
}

#[test]
fn a_database_is_opened_again_as_it_was_left() {
    let (db, n) = database();
    db.write(&request(1), |tx| {
        tx.add_node(n.person, Properties::new())?;
        Ok(vec![])
    })
    .unwrap();
    let before = Catalog::from_schema_document(SCHEMA).unwrap();
    let store = db.into_store();
    // Its own IDs stay, and nobody has to know its schema.
    let other = Identity {
        database: [8; 16],
        timeline: [9; 16],
    };
    let db = Graph::open(store, other).unwrap();
    assert_eq!(db.read().unwrap().catalog(), &before);
    let name = |name: &str| Key::Meta(name.to_owned()).encode();
    let read = db.store().read().unwrap();
    let id = read.get(&name("timeline_id")).unwrap().unwrap();
    assert_eq!(id[..17], [&[1][..], &[2; 16]].concat());
    sound(&db);
    drop(read);
    // A prototype, which held no schema, and a version of the future.
    let store = db.into_store();
    for format in [0, 9] {
        let bytes = [1, 0, 0, 0, format];
        store
            .write(|write| write.put(&name("format"), &bytes))
            .unwrap();
        let refused = Graph::open(&store, NEW);
        assert_eq!(refused.err(), Some(Error::Format(format.into())));
    }
}

/// A change of the schema.
fn migrate(db: &Db, n: u64, changes: &[Change]) -> manjo_graph::Result<u64> {
    let receipt = db.write(&request(n), |tx| {
        tx.change_schema(&steps(changes), Limits::default())?;
        Ok(vec![])
    })?;
    Ok(receipt.commit_seq)
}
fn steps(changes: &[Change]) -> Vec<Step> {
    let steps = changes.iter().map(|change| Step {
        change: change.clone(),
        accept_data_loss: false,
    });
    steps.collect()
}
fn new_type(name: &str) -> Change {
    Change::CreateNodeType {
        name: name.to_owned(),
        allows_undeclared: false,
    }
}

#[test]
fn a_new_database_has_no_schema() {
    let db = Graph::open(Memory::default(), NEW).unwrap();
    sound(&db);
    let read = db.read().unwrap();
    assert_eq!((read.epoch(), read.commit_seq().unwrap()), (0, 0));
    assert_eq!(read.catalog(), &Catalog::default());
    assert_eq!(read.catalog().next_id(), 1);
    let refused = db.write(&request(1), |tx| {
        tx.add_node(CatalogId::new(1).unwrap(), Properties::new())?;
        Ok(vec![])
    });
    assert_eq!(refused, Err(Error::NotAllowed));
}

#[test]
fn every_schema_of_the_corpus_is_stored() {
    for text in [
        SCHEMA,
        include_str!("../../../spec/corpus/reference/schema.json"),
        include_str!("../../../spec/corpus/schemas/d1-dependency-impact.json"),
        include_str!("../../../spec/corpus/schemas/d2-data-lineage.json"),
    ] {
        let catalog = Catalog::from_schema_document(text).unwrap();
        let db = Graph::open(Memory::default(), NEW).unwrap();
        let db = db.with_schema(&catalog).unwrap();
        sound(&db);
        let db = Graph::open(db.into_store(), NEW).unwrap();
        let read = db.read().unwrap();
        assert_eq!((read.catalog(), read.epoch()), (&catalog, 1));
        assert_eq!(read.catalog().next_id(), catalog.next_id());
        drop(read);
        // The same schema again is no change, and another one is refused.
        let db = db.with_schema(&catalog).unwrap();
        assert_eq!(db.read().unwrap().commit_seq().unwrap(), 1);
        let other = r#"{"format": 1, "nodeTypes": {"Other": {}}}"#;
        let other = Catalog::from_schema_document(other).unwrap();
        assert_eq!(db.with_schema(&other).err(), Some(Error::Conflict));
    }
}

#[test]
fn a_snapshot_keeps_the_schema_it_had() {
    let (db, n) = database();
    let before = db.read().unwrap();
    assert_eq!(migrate(&db, 1, &[new_type("Team")]), Ok(2));
    let between = db.read().unwrap();
    let rename = Change::RenameType {
        from: Target::Node("Team".to_owned()),
        to: "Group".to_owned(),
    };
    assert_eq!(migrate(&db, 2, &[rename, new_type("Team")]), Ok(3));
    let after = db.read().unwrap();
    let names = |read: &manjo_graph::Snapshot<_>| {
        let types = read.catalog().node_types();
        let types: Vec<_> = types.map(|(name, t)| (name.to_owned(), t.id)).collect();
        (read.epoch(), types)
    };
    let of = |pairs: &[(&str, CatalogId)]| -> Vec<_> {
        let pairs = pairs.iter();
        pairs.map(|(name, id)| ((*name).to_owned(), *id)).collect()
    };
    let new = |more| CatalogId::new(before.catalog().next_id() + more).unwrap();
    let old = [("Person", n.person), ("Place", n.place)];
    // Twice: what the store says is the same as what was remembered.
    for _ in 0..2 {
        assert_eq!(names(&before), (1, of(&old)));
        let team = [old[0], old[1], ("Team", new(0))];
        assert_eq!(names(&between), (2, of(&team)));
        let both = [("Group", new(0)), old[0], old[1], ("Team", new(1))];
        assert_eq!(names(&after), (3, of(&both)));
        assert_eq!(
            names(&Graph::open(db.store(), NEW).unwrap().read().unwrap()),
            names(&after)
        );
    }
    let read = db.read().unwrap();
    let entry = read.log(3).unwrap().unwrap();
    assert_eq!((entry.catalog_epoch, entry.changes.len()), (3, 2));
    sound(&db);
}

#[test]
fn a_schema_is_read_from_the_store_only_once() {
    let (db, n) = database();
    let key = Key::Catalog {
        sort: Sort::NodeType,
        id: n.person,
    };
    let gone = db.store().write(|write| write.delete(&key.encode()));
    gone.unwrap();
    assert_eq!(db.read().unwrap().catalog().node_types().count(), 2);
    let again = Graph::open(db.store(), NEW).unwrap().read();
    assert!(matches!(again, Err(Error::Corrupt(_))));
}

#[test]
fn a_schema_change_that_fails_changes_nothing() {
    let (db, n) = database();
    let failed = db.write(&request(1), |tx| {
        tx.change_schema(&steps(&[new_type("Team")]), Limits::default())?;
        let team = tx.catalog().node_type("Team").unwrap().id;
        // It counts at once for this write.
        tx.add_node(team, Properties::new())?;
        Err(Error::Conflict)
    });
    assert_eq!(failed, Err(Error::Conflict));
    let read = db.read().unwrap();
    assert_eq!(read.epoch(), 1);
    assert!(read.catalog().node_type("Team").is_none());
    sound(&db);
    // The next one takes the same epoch and the same ID, and is another.
    migrate(&db, 2, &[new_type("Group")]).unwrap();
    let read = db.read().unwrap();
    assert_eq!(read.epoch(), 2);
    assert!(read.catalog().node_type("Group").is_some());
    assert!(read.catalog().node_type("Team").is_none());
    sound(&db);
    // The same schema is no change.
    let same = db.write(&request(4), |tx| {
        tx.change_schema(&[], Limits::default())?;
        tx.add_node(n.place, Properties::new())?;
        Ok(vec![])
    });
    assert_eq!(same.unwrap().commit_seq, 3);
    assert_eq!(db.read().unwrap().epoch(), 2);
    sound(&db);
}

#[test]
fn what_is_dropped_from_the_schema_is_gone_from_the_store() {
    let (db, _) = database();
    let edges = |name: &str| Target::Relationship(name.to_owned());
    let changes = [
        Change::DropIndex {
            on: Target::Node("Person".to_owned()),
            name: "age".to_owned(),
        },
        Change::DropType(edges("LIVES_IN")),
        Change::DropType(Target::Node("Place".to_owned())),
    ];
    migrate(&db, 1, &changes).unwrap();
    let read = db.read().unwrap();
    // The index, a pair, and two types.
    assert_eq!(read.log(2).unwrap().unwrap().changes.len(), 4);
    let stored = db.store().read().unwrap();
    let objects = stored.range(&[2], Some(&[3])).unwrap().count();
    assert_eq!(objects, read.catalog().to_parts().len());
    let person = read.catalog().node_type("Person").unwrap();
    let age = person.properties["age"].id;
    assert_eq!(read.find(age, &Value::Int(1)), Err(Error::NotAllowed));
    sound(&db);
}

/// Changes the store behind the graph's back.
fn damaged(change: impl FnOnce(&Names, &mut dyn FnMut(Key, Option<Vec<u8>>))) -> Vec<String> {
    let (db, n) = database();
    db.write(&request(1), |tx| {
        let ann = tx.add_node(
            n.person,
            [(n.key.clone(), text("a")), (n.age.clone(), Value::Int(1))].into(),
        )?;
        let ben = tx.add_node(n.person, [(n.key.clone(), text("b"))].into())?;
        tx.add_edge(n.knows, ann, ben, Properties::new())?;
        Ok(vec![])
    })
    .unwrap();
    sound(&db);
    db.store()
        .write(|write| {
            change(&n, &mut |key, value| match value {
                // With a good checksum, so that the rest of `check` is tested too.
                Some(value) => {
                    let key = key.encode();
                    write.put(&key, &seal(&key, &value)).unwrap();
                }
                None => write.delete(&key.encode()).unwrap(),
            });
            Ok::<_, manjo_graph::store::Error>(())
        })
        .unwrap();
    check(&db, true).unwrap()
}

#[test]
fn check_notices_every_kind_of_damage() {
    // The open block, which holds the end of edge 1.
    let end = |n: &Names, at, direction| Key::Block {
        node: node(at),
        direction,
        type_id: n.knows,
        last: None,
    };
    let block = |edge_id, neighbor| Some(encode_block(&[(edge(edge_id), node(neighbor))]));
    let meta = |name: &str| Key::Meta(name.to_owned());
    type Change<'a> = Box<dyn FnOnce(&Names, &mut dyn FnMut(Key, Option<Vec<u8>>)) + 'a>;
    let cases: Vec<(&str, Change)> = vec![
        (
            "an edge without its node",
            Box::new(|_, set| set(Key::Node(node(2)), None)),
        ),
        (
            "an end is missing",
            Box::new(|n, set| set(end(n, 1, Direction::Out), None)),
        ),
        (
            "the other end is missing",
            Box::new(|n, set| set(end(n, 2, Direction::In), None)),
        ),
        (
            "an end names the wrong node",
            Box::new(|n, set| {
                set(end(n, 1, Direction::Out), block(1, 1));
            }),
        ),
        (
            "an end has moved to another edge",
            Box::new(|n, set| {
                // As many as before, so counting them is not enough.
                set(end(n, 1, Direction::Out), block(5, 2));
            }),
        ),
        (
            "a block is under the wrong key",
            Box::new(|n, set| {
                set(end(n, 1, Direction::Out), None);
                let at_two = Key::Block {
                    node: node(1),
                    direction: Direction::Out,
                    type_id: n.lives,
                    last: None,
                };
                set(at_two, block(1, 2));
            }),
        ),
        (
            "an end without its edge",
            Box::new(|_, set| set(Key::Edge(edge(1)), None)),
        ),
        (
            "a node is not listed under its type",
            Box::new(|n, set| {
                set(
                    Key::Member {
                        type_id: n.person,
                        node: node(1),
                    },
                    None,
                );
            }),
        ),
        (
            "a node is listed twice",
            Box::new(|n, set| {
                set(
                    Key::Member {
                        type_id: n.place,
                        node: node(1),
                    },
                    Some(vec![1]),
                );
            }),
        ),
        (
            "an index entry is missing",
            Box::new(|n, set| {
                let index = n.key_index;
                set(
                    Key::Index {
                        index,
                        value: b"a\0\0".to_vec(),
                        node: node(1),
                    },
                    None,
                );
            }),
        ),
        (
            "an index entry too many",
            Box::new(|n, set| {
                let index = n.key_index;
                set(
                    Key::Index {
                        index,
                        value: b"a\0\0".to_vec(),
                        node: node(2),
                    },
                    Some(vec![1]),
                );
            }),
        ),
        (
            "a counter is behind",
            Box::new(|_, set| set(meta("next_node_id"), Some(encode_number(2)))),
        ),
        (
            "the edge counter is behind",
            Box::new(|_, set| set(meta("next_edge_id"), Some(encode_number(1)))),
        ),
        (
            "a counter is gone",
            Box::new(|_, set| set(meta("next_edge_id"), None)),
        ),
        (
            "the commit number is behind",
            Box::new(|_, set| set(meta("commit_seq"), Some(encode_number(1)))),
        ),
        (
            "the commit number is ahead",
            Box::new(|_, set| set(meta("commit_seq"), Some(encode_number(3)))),
        ),
        (
            "a receipt is gone",
            Box::new(|_, set| set(Key::Receipt(request(1).id), None)),
        ),
        (
            "a log entry is gone",
            Box::new(|_, set| set(Key::Log(2), None)),
        ),
        (
            "a record is not a record",
            Box::new(|_, set| set(Key::Node(node(1)), Some(vec![9, 9]))),
        ),
        (
            "a record is not what was logged",
            Box::new(|n, set| {
                let changed = manjo_graph::layout::EdgeRecord {
                    type_id: n.knows,
                    from: node(1),
                    to: node(2),
                    properties: [(PropertyKey::Undeclared("x".to_owned()), Value::Int(1))].into(),
                };
                set(Key::Edge(edge(1)), Some(changed.encode()));
            }),
        ),
    ];
    let object = |sort, raw| Key::Catalog {
        sort,
        id: CatalogId::new(raw).unwrap(),
    };
    let part = |part: Part| Some(CatalogRecord::Part(part).encode());
    let next = Catalog::from_schema_document(SCHEMA).unwrap().next_id();
    // One object of each sort goes missing, and all others hang on it or on the log.
    let schema = Catalog::from_schema_document(SCHEMA).unwrap().to_parts();
    let mut cases = cases;
    for (id, one) in schema {
        let gone = object(CatalogRecord::Part(one).sort(), id.get());
        cases.push((
            "an object of the catalog is gone",
            Box::new(move |_, set| set(gone, None)),
        ));
    }
    let more: Vec<(&str, Change)> = vec![
        (
            "a type that was never logged",
            Box::new(|_, set| {
                let new = Part::NodeType {
                    name: "Extra".to_owned(),
                    allows_undeclared: false,
                };
                set(object(Sort::NodeType, next), part(new));
                let after = encode_next_catalog_id(next + 1);
                set(meta("next_catalog_id"), Some(after));
            }),
        ),
        (
            "a property of a type that is not there",
            Box::new(|_, set| {
                let new = Part::Property {
                    owner: CatalogId::new(next).unwrap(),
                    name: "x".to_owned(),
                    kind: Kind::Int,
                    optional: true,
                };
                set(object(Sort::Property, next + 1), part(new));
                let after = encode_next_catalog_id(next + 2);
                set(meta("next_catalog_id"), Some(after));
            }),
        ),
        (
            "two objects with one ID",
            Box::new(|n, set| {
                let new = Part::Index {
                    property: n.person,
                    unique: false,
                };
                set(object(Sort::Index, n.person.get()), part(new));
            }),
        ),
        (
            "a migration of the future",
            Box::new(|_, set| {
                let new = MigrationRecord {
                    number: 1,
                    checksum: [1; 32],
                    epoch: 2,
                };
                let new = CatalogRecord::Migration(new).encode();
                set(object(Sort::Migration, next), Some(new));
                let after = encode_next_catalog_id(next + 1);
                set(meta("next_catalog_id"), Some(after));
            }),
        ),
        (
            "the catalog counter is behind",
            Box::new(|_, set| {
                let behind = encode_next_catalog_id(next - 1);
                set(meta("next_catalog_id"), Some(behind));
            }),
        ),
        (
            "the epoch is behind",
            Box::new(|_, set| set(meta("catalog_epoch"), Some(encode_number(0)))),
        ),
        (
            "the epoch is ahead",
            Box::new(|_, set| set(meta("catalog_epoch"), Some(encode_number(2)))),
        ),
        (
            "the timeline is gone",
            Box::new(|_, set| set(meta("timeline_id"), Some(vec![1]))),
        ),
    ];
    cases.extend(more);
    for (name, change) in cases {
        let problems = damaged(change);
        assert!(!problems.is_empty(), "{name} was not noticed");
    }
}

/// Reads all that queries can read.
fn walk<S: Store>(db: &Graph<S>, n: &Names) -> manjo_graph::Result<()> {
    let read = db.read()?;
    read.commit_seq()?;
    for node in read.nodes()? {
        let (id, _) = node?;
        for direction in Direction::BOTH {
            for entry in read.neighbors(id, direction, n.knows)? {
                entry?;
            }
        }
    }
    for edge in read.edges()? {
        edge?;
    }
    for member in read.members(n.person)? {
        member?;
    }
    for (key, value) in [
        (&n.key, text("a")),
        (&n.key, text("b")),
        (&n.age, Value::Int(1)),
    ] {
        let PropertyKey::Declared(index) = key else {
            unreachable!()
        };
        read.find(*index, &value)?;
    }
    read.receipt(&request(1).id)?;
    read.log(1)?;
    read.log(2)?;
    read.receipt(&[0xff; 16])?;
    Ok(())
}

#[test]
fn a_changed_bit_in_any_value_is_never_read_as_data() {
    let (db, n) = database();
    db.write(&request(1), |tx| {
        let ann = tx.add_node(
            n.person,
            [(n.key.clone(), text("a")), (n.age.clone(), Value::Int(1))].into(),
        )?;
        let ben = tx.add_node(n.person, [(n.key.clone(), text("b"))].into())?;
        tx.add_edge(n.knows, ann, ben, Properties::new())?;
        Ok(vec![1, 2, 3])
    })
    .unwrap();
    walk(&db, &n).unwrap();
    let snapshot = db.store().read().unwrap();
    let entries = snapshot.range(&[], None).unwrap();
    let entries: Vec<_> = entries
        .map(|entry| entry.map(|(k, v)| (k.to_vec(), v.to_vec())).unwrap())
        .collect();
    let set = |key: &[u8], value: &[u8]| db.store().write(|write| write.put(key, value)).unwrap();
    for (key, value) in &entries {
        let Ok(name) = Key::decode(key) else {
            unreachable!()
        };
        if name == Key::Meta("format".to_owned()) {
            continue;
        }
        for bit in 0..value.len() * 8 {
            let mut changed = value.clone();
            changed[bit / 8] ^= 1 << (bit % 8);
            set(key, &changed);
            assert!(!check(&db, true).unwrap().is_empty(), "{name:?}, bit {bit}");
            // Reads do not look at the counters that only writers use.
            let only_writers = ["next_node_id", "next_edge_id", "log_floor", "receipt_floor"];
            let never = ["database_uuid", "timeline_id"];
            let read_by_queries = !matches!(&name, Key::Meta(name)
                if only_writers.contains(&name.as_str()) || never.contains(&name.as_str()));
            if read_by_queries {
                // Opened again, because a schema is read only once.
                let read = Graph::open(db.store(), NEW).and_then(|db| walk(&db, &n));
                assert!(
                    matches!(read, Err(Error::Corrupt(_))),
                    "{name:?}, bit {bit}"
                );
            }
        }
        set(key, value);
    }
    sound(&db);
}

#[test]
fn long_lists_are_kept_in_blocks() {
    let (db, n) = database();
    let mut requests = 1..;
    let mut write = |work: &mut dyn FnMut(&mut Transaction<'_, _>) -> Result<(), Error>| {
        let done = db.write(&request(requests.next().unwrap()), |tx| {
            work(tx)?;
            Ok(vec![])
        });
        done.unwrap();
        sound(&db);
    };
    write(&mut |tx| {
        for _ in 0..3 {
            tx.add_node(n.person, Properties::new())?;
        }
        Ok(())
    });
    let mut model: Vec<(u64, u64)> = Vec::new();
    let mut next = 1;
    let same = |model: &Vec<(u64, u64)>| {
        assert_eq!(neighbors(&db, 1, Direction::Out, n.knows), *model);
        let into_two = model.iter().filter(|(_, to)| *to == 2);
        let into_two: Vec<_> = into_two.map(|(edge, _)| (*edge, 1)).collect();
        assert_eq!(neighbors(&db, 2, Direction::In, n.knows), into_two);
    };
    // Around the size of one block, and then well past it, in one write each.
    let size = BLOCK as u64;
    for count in [size - 1, 1, 1, size - 1, 2 * size + 7] {
        write(&mut |tx| {
            for _ in 0..count {
                let to = 2 + next % 2;
                let edge = tx.add_edge(n.knows, node(1), node(to), Properties::new())?;
                assert_eq!(edge.get(), next);
                model.push((next, to));
                next += 1;
            }
            Ok(())
        });
        same(&model);
    }
    // The first and the last of a block, a block that empties, and scattered ones.
    let gone = |edge: u64| {
        [1, size, size + 1].contains(&edge)
            || (size * 2 + 1..=size * 3).contains(&edge)
            || edge.is_multiple_of(5)
    };
    write(&mut |tx| {
        for (id, _) in model.iter().filter(|(edge, _)| gone(*edge)) {
            tx.remove_edge(edge(*id))?;
        }
        Ok(())
    });
    model.retain(|(edge, _)| !gone(*edge));
    same(&model);
    // New ones still go last.
    write(&mut |tx| {
        tx.add_edge(n.knows, node(1), node(2), Properties::new())?;
        Ok(())
    });
    model.push((next, 2));
    same(&model);
    write(&mut |tx| tx.remove_node(node(1), true));
    assert_eq!(neighbors(&db, 2, Direction::In, n.knows), []);
    assert_eq!(db.read().unwrap().edges().unwrap().count(), 0);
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
}

/// The graph as plain maps.
#[derive(Clone, Default)]
struct Model {
    nodes: BTreeMap<u64, (CatalogId, Properties)>,
    edges: BTreeMap<u64, (CatalogId, u64, u64)>,
    next: (u64, u64),
}

#[test]
fn random_histories_agree_with_a_plain_model() {
    for seed in 1..=30 {
        let (db, n) = database();
        let mut dice = Dice(seed * 0x9e37_79b9);
        let mut model = Model::default();
        for round in 0..40 {
            let mut next = model.clone();
            let keep = dice.roll(5) > 0;
            let done = db.write(&request(round), |tx| {
                for _ in 0..dice.roll(12) {
                    step(tx, &n, &mut next, &mut dice)?;
                }
                if keep {
                    Ok(vec![])
                } else {
                    Err(Error::Conflict)
                }
            });
            match done {
                Ok(_) => model = next,
                Err(Error::Conflict) => assert!(!keep),
                Err(Error::NotUnique { .. }) => assert!(clashes(&next, &n), "seed {seed}"),
                Err(other) => panic!("seed {seed}: {other}"),
            }
            sound(&db);
            agree(&db, &n, &model, seed);
        }
    }
}

fn clashes(model: &Model, n: &Names) -> bool {
    let keys = model.nodes.values().filter_map(|(_, p)| p.get(&n.key));
    let keys: Vec<String> = keys.map(|value| format!("{value:?}")).collect();
    keys.iter().collect::<BTreeSet<_>>().len() < keys.len()
}

fn step<W: Write>(
    tx: &mut Transaction<'_, W>,
    n: &Names,
    model: &mut Model,
    dice: &mut Dice,
) -> Result<(), Error> {
    let any = |ids: Vec<u64>| ids.get(dice.0 as usize % ids.len().max(1)).copied();
    let some_node = any(model.nodes.keys().copied().collect());
    let some_edge = any(model.edges.keys().copied().collect());
    let other_node = {
        let ids: Vec<u64> = model.nodes.keys().copied().collect();
        ids.get(dice.roll(ids.len().max(1) as u64) as usize)
            .copied()
    };
    match dice.roll(10) {
        0..3 => {
            let type_id = [n.person, n.place][dice.roll(2) as usize];
            model.next.0 += 1;
            assert_eq!(tx.add_node(type_id, Properties::new())?.get(), model.next.0);
            model
                .nodes
                .insert(model.next.0, (type_id, Properties::new()));
        }
        3..6 => {
            let (Some(from), Some(to)) = (some_node, other_node) else {
                return Ok(());
            };
            let type_id = [n.knows, n.lives][dice.roll(2) as usize];
            let fits = model.nodes[&from].0 == n.person
                && (model.nodes[&to].0 == n.person) == (type_id == n.knows);
            let added = tx.add_edge(type_id, node(from), node(to), Properties::new());
            if fits {
                model.next.1 += 1;
                assert_eq!(added?.get(), model.next.1);
                model.edges.insert(model.next.1, (type_id, from, to));
            } else {
                assert_eq!(added, Err(Error::NotAllowed));
            }
        }
        6..8 => {
            let Some(id) = some_node.filter(|id| model.nodes[id].0 == n.person) else {
                return Ok(());
            };
            let key = [&n.key, &n.age, &n.note][dice.roll(3) as usize].clone();
            let value = match dice.roll(4) {
                0 => None,
                roll if key == n.age => Some(Value::Int(roll as i64 - 2)),
                roll => Some(text(["", "a", "b\0", "c"][roll as usize])),
            };
            tx.set(Element::Node(node(id)), key.clone(), value.clone())?;
            let properties = &mut model.nodes.get_mut(&id).unwrap().1;
            match value {
                Some(value) => drop(properties.insert(key, value)),
                None => drop(properties.remove(&key)),
            }
        }
        8 => {
            let Some(id) = some_edge else { return Ok(()) };
            tx.remove_edge(edge(id))?;
            model.edges.remove(&id);
        }
        _ => {
            let Some(id) = some_node else { return Ok(()) };
            let touches = |(_, from, to): &(CatalogId, u64, u64)| *from == id || *to == id;
            let with_edges = dice.roll(2) == 0;
            let removed = tx.remove_node(node(id), with_edges);
            if !with_edges && model.edges.values().any(touches) {
                assert_eq!(removed, Err(Error::HasEdges(node(id))));
                return Ok(());
            }
            removed?;
            model.nodes.remove(&id);
            model.edges.retain(|_, edge| !touches(edge));
        }
    }
    Ok(())
}

fn agree(db: &Db, n: &Names, model: &Model, seed: u64) {
    let read = db.read().unwrap();
    let nodes = read.nodes().unwrap().map(|found| {
        let (id, record) = found.unwrap();
        (id.get(), (record.type_id, record.properties))
    });
    assert_eq!(
        nodes.collect::<BTreeMap<_, _>>(),
        model.nodes,
        "seed {seed}"
    );
    let edges = read.edges().unwrap().map(|found| {
        let (id, record) = found.unwrap();
        (
            id.get(),
            (record.type_id, record.from.get(), record.to.get()),
        )
    });
    assert_eq!(
        edges.collect::<BTreeMap<_, _>>(),
        model.edges,
        "seed {seed}"
    );
    for id in model.nodes.keys() {
        for type_id in [n.knows, n.lives] {
            let of_type = || model.edges.iter().filter(|(_, e)| e.0 == type_id);
            let out = of_type()
                .filter(|(_, e)| e.1 == *id)
                .map(|(i, e)| (*i, e.2));
            let into = of_type()
                .filter(|(_, e)| e.2 == *id)
                .map(|(i, e)| (*i, e.1));
            assert_eq!(
                neighbors(db, *id, Direction::Out, type_id),
                out.collect::<Vec<_>>()
            );
            assert_eq!(
                neighbors(db, *id, Direction::In, type_id),
                into.collect::<Vec<_>>()
            );
        }
    }
    let PropertyKey::Declared(index) = n.key else {
        unreachable!()
    };
    for value in ["", "a", "b\0", "c"] {
        let mut holders = model.nodes.iter();
        let holder = holders.find(|(_, (_, p))| p.get(&n.key) == Some(&text(value)));
        let found = read.find(index, &text(value)).unwrap();
        assert_eq!(
            found.map(NodeId::get),
            holder.map(|(id, _)| *id),
            "seed {seed}"
        );
    }
}

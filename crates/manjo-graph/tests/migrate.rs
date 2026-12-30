//! Migrations (RFC-0003 §4), against the corpus and against `manjo-ref`, which was
//! written apart from this code.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use manjo_core::{
    Catalog, CatalogError, CatalogId, Migration, NodeId, Step, Value, migration_checksum,
    value_from_json, value_to_json,
};
use manjo_graph::check::check;
use manjo_graph::layout::{Properties, PropertyKey};
use manjo_graph::store::{Memory, Read, Store};
use manjo_graph::{Element, Error, Graph, Identity, Limits, Request, Snapshot};
use manjo_ref::Database;
use serde_json::{Map, Value as Json, json};

const SCHEMA: &str = include_str!("../../../spec/corpus/reference/schema.json");
const DATA: &str = include_str!("../../../spec/corpus/reference/data.jsonl");
const CASES: &str = include_str!("../../../spec/corpus/reference/migrations.json");

type Db = Graph<Memory>;

fn request(n: u64) -> Request {
    Request {
        id: u128::from(n).to_be_bytes(),
        fingerprint: [7; 32],
        principal: "tester".to_owned(),
        time: 0,
    }
}
fn database(schema: &str) -> Db {
    let new = Identity {
        database: [1; 16],
        timeline: [2; 16],
    };
    let catalog = Catalog::from_schema_document(schema).unwrap();
    let db = Graph::open(Memory::default(), new).unwrap();
    db.with_schema(&catalog).unwrap()
}
fn sound(db: &Db) {
    assert_eq!(check(db, true).unwrap(), Vec::<String>::new());
}
fn file(number: u64, epoch: u64, steps: &Json) -> String {
    let mut file = json!({
        "format": 1, "number": number, "name": "m", "expected_epoch": epoch, "steps": steps
    });
    file["checksum"] = json!(migration_checksum(&file));
    file.to_string()
}
fn steps(steps: &Json) -> Vec<Step> {
    Migration::parse(&file(1, 1, steps)).unwrap().steps
}
fn refused<T: std::fmt::Debug>(done: Result<T, Error>) -> CatalogError {
    match done {
        Err(Error::Schema(error)) => *error,
        other => panic!("{other:?}"),
    }
}

/// The names behind the IDs of a type's properties.
fn names(catalog: &Catalog, type_id: CatalogId) -> BTreeMap<CatalogId, &str> {
    let nodes = catalog.node_types().map(|(_, t)| (t.id, &t.properties));
    let edges = catalog.relationship_types();
    let edges = edges.map(|(_, t)| (t.id, &t.properties));
    let (_, properties) = nodes.chain(edges).find(|(id, _)| *id == type_id).unwrap();
    let names = properties.iter().map(|(name, p)| (p.id, name.as_str()));
    names.collect()
}

/// The data as `manjo-ref` dumps its own.
fn dump<R: Read>(read: &Snapshot<R>) -> String {
    let catalog = read.catalog();
    let properties = |type_id, properties: &Properties| -> Map<String, Json> {
        let names = names(catalog, type_id);
        let named = properties.iter().map(|(key, value)| {
            let name = match key {
                PropertyKey::Declared(id) => names[id].to_owned(),
                PropertyKey::Undeclared(name) => name.clone(),
            };
            (name, value_to_json(value))
        });
        // The reference orders by name, and JSON maps keep an order or make one.
        named.collect::<BTreeMap<_, _>>().into_iter().collect()
    };
    let mut lines = Vec::new();
    for found in read.nodes().unwrap() {
        let (id, node) = found.unwrap();
        lines.push(json!({
            "node": id.to_string(),
            "type": catalog.node_type_name(node.type_id),
            "properties": properties(node.type_id, &node.properties),
        }));
    }
    for found in read.edges().unwrap() {
        let (id, edge) = found.unwrap();
        lines.push(json!({
            "edge": id.to_string(),
            "type": catalog.relationship_type_name(edge.type_id),
            "from": edge.from.to_string(),
            "to": edge.to.to_string(),
            "properties": properties(edge.type_id, &edge.properties),
        }));
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// The same without the counters, which only the reference writes.
fn dump_ref(db: &Database) -> String {
    let all = db.dump();
    all.split_once('\n').unwrap().1.to_owned()
}

/// Makes the graph's data what the reference holds. Both have the same schema.
fn sync(db: &Db, reference: &Database, n: u64) {
    let text = reference.dump();
    let mut lines = text
        .lines()
        .map(|line| serde_json::from_str::<Json>(line).unwrap());
    lines.next();
    let lines: Vec<Json> = lines.collect();
    let id = |line: &Json, key: &str| -> u64 { line[key].as_str().unwrap().parse().unwrap() };
    let done = db.write(&request(n), |tx| {
        let catalog = tx.catalog().clone();
        let given = |type_id, line: &Json| -> Properties {
            let names = names(&catalog, type_id);
            let given = line["properties"].as_object().unwrap().iter();
            let given = given.map(|(name, value)| {
                let id = names.iter().find(|(_, known)| *known == name);
                let key = match id {
                    Some((id, _)) => PropertyKey::Declared(*id),
                    None => PropertyKey::Undeclared(name.clone()),
                };
                (key, value_from_json(value).unwrap())
            });
            given.collect()
        };
        for line in lines.iter().filter(|line| line.get("node").is_some()) {
            let type_id = catalog
                .node_type(line["type"].as_str().unwrap())
                .unwrap()
                .id;
            let id = NodeId::new(id(line, "node")).unwrap();
            let wanted = given(type_id, line);
            let Some(found) = tx.node(id)? else {
                // IDs that the reference has used and dropped are used up here too.
                loop {
                    let new = tx.add_node(type_id, wanted.clone())?;
                    if new == id {
                        break;
                    }
                    tx.remove_node(new, false)?;
                }
                continue;
            };
            for key in found.properties.keys() {
                if !wanted.contains_key(key) {
                    tx.set(Element::Node(id), key.clone(), None)?;
                }
            }
            for (key, value) in wanted {
                tx.set(Element::Node(id), key, Some(value))?;
            }
        }
        Ok(Vec::new())
    });
    done.unwrap();
    let read = db.read().unwrap();
    let there: BTreeSet<u64> = read.edges().unwrap().map(|e| e.unwrap().0.get()).collect();
    drop(read);
    let done = db.write(&request(n + 1), |tx| {
        let catalog = tx.catalog().clone();
        for line in lines.iter().filter(|line| line.get("edge").is_some()) {
            if there.contains(&id(line, "edge")) {
                continue;
            }
            let name = line["type"].as_str().unwrap();
            let type_id = catalog.relationship_type(name).unwrap().id;
            let names = names(&catalog, type_id);
            let given = line["properties"].as_object().unwrap().iter();
            let given = given.map(|(name, value)| {
                let id = names.iter().find(|(_, known)| *known == name);
                let key = match id {
                    Some((id, _)) => PropertyKey::Declared(*id),
                    None => PropertyKey::Undeclared(name.clone()),
                };
                (key, value_from_json(value).unwrap())
            });
            let given: Properties = given.collect();
            let ends = ["from", "to"].map(|end| NodeId::new(id(line, end)).unwrap());
            loop {
                let new = tx.add_edge(type_id, ends[0], ends[1], given.clone())?;
                if new.get() == id(line, "edge") {
                    break;
                }
                tx.remove_edge(new)?;
            }
        }
        Ok(Vec::new())
    });
    done.unwrap();
    assert_eq!(dump(&db.read().unwrap()), dump_ref(reference));
    sound(db);
}

/// Applies a file to both, which must end alike. Returns whether it was applied.
fn both(db: &Db, reference: &mut Database, text: &str, n: u64, case: &str) -> bool {
    let before = (dump(&db.read().unwrap()), db.read().unwrap().epoch());
    let expected = reference.migrate(text, manjo_ref::Limits::default());
    let done = db.migrate(text, &request(n), Limits::default());
    sound(db);
    let read = db.read().unwrap();
    match expected {
        Ok(applied) => {
            let done = done.unwrap_or_else(|error| panic!("{case}: {error}\n{text}"));
            assert_eq!(done.is_some(), applied, "{case}");
            assert_eq!(dump(&read), dump_ref(reference), "{case}\n{text}");
            assert_eq!(read.epoch(), reference.epoch(), "{case}");
            true
        }
        Err(expected) => {
            let error = refused(done);
            let part = |e: &CatalogError| (e.code, e.step, e.count, e.ids.clone());
            assert_eq!(part(&error), part(&expected), "{case}\n{text}");
            assert_eq!((dump(&read), read.epoch()), before, "{case}");
            false
        }
    }
}

#[test]
fn the_corpus_migrations_pass() {
    let corpus: Json = serde_json::from_str(CASES).unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
        let mut reference = Database::load(catalog, [7; 16], DATA).unwrap();
        let mut writes = 0;
        let mut write = |reference: &mut Database, source: &str| {
            writes += 1;
            let id = format!("0198c2f4-7b1a-7cc3-9d1e-{writes:012x}");
            let limits = manjo_ref::Limits::default();
            reference
                .write(&id, source, &BTreeMap::new(), limits)
                .unwrap();
        };
        if let Some(source) = case["before"].as_str() {
            write(&mut reference, source);
        }
        let db = database(SCHEMA);
        sync(&db, &reference, 10);
        let expected = case["expect"]["error"].as_str();
        let text = file(1, 1, &case["steps"]);
        assert_eq!(
            both(&db, &mut reference, &text, 20, name),
            expected.is_none(),
            "{name}"
        );
        let Some(then) = case.get("then") else {
            continue;
        };
        for run in case["after"].as_array().into_iter().flatten() {
            write(&mut reference, run["mql"].as_str().unwrap());
        }
        sync(&db, &reference, 30);
        let text = file(2, 2, &then["steps"]);
        assert!(!both(&db, &mut reference, &text, 40, name), "{name}");
    }
}

#[test]
fn a_file_is_applied_once_and_in_order() {
    let db = database(SCHEMA);
    let add = json!([{"op": "create_node_type", "type": "Team"}]);
    let other = json!([{"op": "create_node_type", "type": "Group"}]);
    let mut n = 0;
    let mut migrate = |text: &str| {
        n += 1;
        db.migrate(text, &request(n), Limits::default())
    };
    for (text, code) in [
        ("{".to_owned(), "C0002"),
        (file(1, 1, &add).replace("Team", "Teem"), "C0003"),
        (file(2, 1, &add), "C0004"),
        (file(0, 1, &add), "C0004"),
        (file(1 << 40, 1, &add), "C0004"),
        (file(1, 0, &add), "C0005"),
        (file(1, 2, &add), "C0005"),
    ] {
        assert_eq!(refused(migrate(&text)).code.code(), code, "{text}");
    }
    let receipt = migrate(&file(1, 1, &add)).unwrap().unwrap();
    let state = || {
        let read = db.read().unwrap();
        (read.epoch(), read.migrations(), read.commit_seq().unwrap())
    };
    assert_eq!((state(), receipt.commit_seq), ((2, 1, 2), 2));
    sound(&db);
    // The same file does nothing, and leaves no receipt of its own.
    assert_eq!(migrate(&file(1, 1, &add)), Ok(None));
    assert_eq!(state(), (2, 1, 2));
    assert_eq!(db.read().unwrap().receipt(&request(9).id), Ok(None));
    assert_eq!(refused(migrate(&file(1, 1, &other))).code.code(), "C0003");
    migrate(&file(2, 2, &other)).unwrap().unwrap();
    assert_eq!(state(), (3, 2, 3));
    sound(&db);
    // It is known after opening too.
    let new = Identity {
        database: [0; 16],
        timeline: [0; 16],
    };
    let again = Graph::open(db.store(), new).unwrap();
    assert_eq!(again.read().unwrap().migrations(), 2);
    let done = again.migrate(&file(1, 1, &add), &request(99), Limits::default());
    assert_eq!(done, Ok(None));
}

#[test]
fn what_a_step_cannot_do_has_a_code() {
    let schema = r#"{"format": 1, "nodeTypes": {
        "A": {"properties": {"p": {"kind": "int", "index": true}}}, "B": {}},
      "relationshipTypes": {"R": {"endpoints": [{"from": "A", "to": "B"}]}}}"#;
    let db = database(schema);
    let cases = [
        (json!({"op": "drop_node_type", "type": "C"}), "C0006"),
        (
            json!({"op": "add_endpoint", "type": "R", "from": "A", "to": "B"}),
            "C0007",
        ),
        (
            json!({"op": "rename_node_type", "from": "A", "to": "B"}),
            "C0007",
        ),
        (json!({"op": "drop_node_type", "type": "A"}), "C0008"),
        (
            json!({"op": "drop_property", "on": {"node": "A"}, "name": "p"}),
            "C0008",
        ),
    ];
    for (n, (step, code)) in cases.into_iter().enumerate() {
        // The step before it is undone with it.
        let steps = json!([{"op": "create_node_type", "type": "New"}, step]);
        let text = file(1, 1, &steps);
        let error = refused(db.migrate(&text, &request(n as u64), Limits::default()));
        assert_eq!((error.code.code(), error.step), (code, Some(1)), "{text}");
        assert!(db.read().unwrap().catalog().node_type("New").is_none());
    }
    // No pair is left, which is only wrong at the end.
    let steps = json!([{"op": "remove_endpoint", "type": "R", "from": "A", "to": "B"}]);
    let error = refused(db.migrate(&file(1, 1, &steps), &request(50), Limits::default()));
    assert_eq!((error.code.code(), error.step), ("C0002", None));
    // A kind cannot change.
    let other = schema.replace("\"int\"", "\"string\"");
    let other = Catalog::from_schema_document(&other).unwrap();
    let error = refused(db.push(&other, true, &request(51), Limits::default()));
    assert_eq!(error.code.code(), "C0011");
    sound(&db);
}

#[test]
fn a_pushed_schema_leaves_nothing_to_push() {
    let texts = [
        SCHEMA,
        include_str!("../../../spec/corpus/schemas/d1-dependency-impact.json"),
        include_str!("../../../spec/corpus/schemas/d2-data-lineage.json"),
        r#"{"format": 1}"#,
        SCHEMA,
    ];
    let new = Identity {
        database: [1; 16],
        timeline: [2; 16],
    };
    let db = Graph::open(Memory::default(), new).unwrap();
    for (n, text) in (0..).zip(texts) {
        let wanted = Catalog::from_schema_document(text).unwrap();
        let push = |n| db.push(&wanted, false, &request(n), Limits::default());
        push(2 * n).unwrap().unwrap();
        sound(&db);
        let read = db.read().unwrap();
        assert_eq!((read.epoch(), read.migrations()), (n + 1, 0));
        assert_eq!(read.catalog().diff(&wanted), Ok(vec![]));
        assert_eq!(push(2 * n + 1), Ok(None), "it is the same already");
        assert_eq!(db.read().unwrap().epoch(), n + 1);
    }
}

#[test]
fn pushing_does_not_lose_data_unasked() {
    let db = database(SCHEMA);
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let reference = Database::load(catalog, [7; 16], DATA).unwrap();
    sync(&db, &reference, 1);
    let nothing = Catalog::default();
    let error = refused(db.push(&nothing, false, &request(10), Limits::default()));
    assert_eq!(error.code.code(), "C0009");
    assert_eq!(dump(&db.read().unwrap()), dump_ref(&reference));
    db.push(&nothing, true, &request(11), Limits::default())
        .unwrap();
    assert_eq!(dump(&db.read().unwrap()), "");
    let stored = db.store().read().unwrap();
    let left = stored.range(&[2], Some(&[9])).unwrap().count();
    assert_eq!(left, 0, "no object, block, membership, or index entry");
    sound(&db);
}

/// I9: a reader sees the old schema and the old data to its end.
#[test]
fn a_reader_from_before_sees_nothing_of_a_migration() {
    let db = database(SCHEMA);
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let reference = Database::load(catalog, [7; 16], DATA).unwrap();
    sync(&db, &reference, 1);
    let before = db.read().unwrap();
    let (data, schema) = (dump(&before), before.catalog().clone());
    let text = file(
        1,
        1,
        &json!([
            {"op": "create_index", "on": {"node": "User"}, "name": "name"},
            {"op": "drop_property", "on": {"node": "User"}, "name": "age",
             "accept_data_loss": true},
            {"op": "rename_node_type", "from": "User", "to": "Person"},
            {"op": "drop_relationship_type", "type": "WORKS_AT", "accept_data_loss": true}
        ]),
    );
    db.migrate(&text, &request(5), Limits::default()).unwrap();
    assert_eq!((dump(&before), before.catalog()), (data.clone(), &schema));
    assert_eq!(before.epoch(), 1);
    let name = schema.node_type("User").unwrap().properties["name"].id;
    let george = Value::String("George".to_owned());
    assert_eq!(before.find(name, &george), Err(Error::NotAllowed));
    let after = db.read().unwrap();
    assert_ne!(dump(&after), data);
    assert_eq!(after.find(name, &george), Ok(NodeId::new(1)));
    sound(&db);
}

#[test]
fn a_migration_keeps_to_its_limits() {
    let db = database(SCHEMA);
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let reference = Database::load(catalog, [7; 16], DATA).unwrap();
    sync(&db, &reference, 1);
    let before = dump(&db.read().unwrap());
    let text = file(
        1,
        1,
        &json!([{"op": "drop_property", "on": {"node": "User"}, "name": "name",
                 "accept_data_loss": true}]),
    );
    let run = |n, limits| refused(db.migrate(&text, &request(n), limits)).code.code();
    let all = Limits::default();
    // Three users, all with a name.
    assert_eq!(run(10, Limits { examined: 2, ..all }), "Q4001");
    assert_eq!(run(11, Limits { changed: 2, ..all }), "Q4001");
    let deadline = Some(Instant::now());
    assert_eq!(run(12, Limits { deadline, ..all }), "Q4003");
    assert_eq!(dump(&db.read().unwrap()), before);
    let enough = Limits {
        examined: 3,
        changed: 3,
        deadline: None,
    };
    db.migrate(&text, &request(13), enough).unwrap().unwrap();
    sound(&db);
}

#[test]
fn one_write_is_one_epoch() {
    let db = database(r#"{"format": 1, "nodeTypes": {"T": {}}}"#);
    let on = || json!({"node": "T"});
    let done = db.write(&request(1), |tx| {
        let limits = Limits::default();
        let property =
            |name: &str| json!({"op": "add_property", "on": on(), "name": name, "kind": "int"});
        tx.change_schema(&steps(&json!([property("a")])), limits)?;
        let of = |tx: &Catalog, name: &str| {
            let found = tx.node_type("T").unwrap();
            (found.id, PropertyKey::Declared(found.properties[name].id))
        };
        let (type_id, a) = of(tx.catalog(), "a");
        let new = tx.add_node(type_id, [(a, Value::Int(1))].into())?;
        // The node of this write counts for the next change.
        let refused = tx.change_schema(&steps(&json!([property("b")])), limits);
        assert!(matches!(refused, Err(Error::Schema(_))), "{refused:?}");
        let optional = json!([{"op": "add_property", "on": on(), "name": "c", "kind": "int",
                               "optional": true},
                              {"op": "create_index", "on": on(), "name": "c", "unique": true}]);
        tx.change_schema(&steps(&optional), limits)?;
        let (_, c) = of(tx.catalog(), "c");
        tx.set(Element::Node(new), c, Some(Value::Int(3)))?;
        Ok(Vec::new())
    });
    assert_eq!(done.unwrap().commit_seq, 2);
    let read = db.read().unwrap();
    assert_eq!(read.epoch(), 2);
    let c = read.catalog().node_type("T").unwrap().properties["c"].id;
    assert_eq!(read.find(c, &Value::Int(3)), Ok(NodeId::new(1)));
    sound(&db);
}

/// More objects than are read at once.
#[test]
fn large_types_are_migrated_whole() {
    let schema = r#"{"format": 1,
      "nodeTypes": {"T": {"undeclared": "allow", "properties": {"n": {"kind": "int"}}}, "U": {}},
      "relationshipTypes": {
        "A": {"endpoints": [{"from": "T", "to": "U"}, {"from": "U", "to": "U"}]},
        "B": {"endpoints": [{"from": "T", "to": "U"}]}}}"#;
    let db = database(schema);
    let count = 2_500_u64;
    let done = db.write(&request(1), |tx| {
        let catalog = tx.catalog().clone();
        let (t, u) = (
            catalog.node_type("T").unwrap(),
            catalog.node_type("U").unwrap().id,
        );
        let edges = ["A", "B"].map(|name| catalog.relationship_type(name).unwrap().id);
        let n = PropertyKey::Declared(t.properties["n"].id);
        let hub = tx.add_node(u, Properties::new())?;
        tx.add_edge(edges[0], hub, hub, Properties::new())?;
        for i in 0..count {
            // The two that share a value are far apart.
            let value = Value::Int(if i == count - 1 { 0 } else { i as i64 });
            let label = PropertyKey::Undeclared("label".to_owned());
            let given = [(n.clone(), value), (label, Value::Int(i as i64))];
            let node = tx.add_node(t.id, given.into())?;
            for edge in edges {
                tx.add_edge(edge, node, hub, Properties::new())?;
            }
        }
        Ok(Vec::new())
    });
    done.unwrap();
    let on = json!({"node": "T"});
    let index = |name: &str, unique: bool| json!({"op": "create_index", "on": on, "name": name, "unique": unique});
    let run = |n: u64, epoch: u64, steps: Json| {
        let text = file(epoch, epoch, &steps);
        let done = db.migrate(&text, &request(10 + n), Limits::default());
        sound(&db);
        done
    };
    let error = refused(run(1, 1, json!([index("n", true)])));
    assert_eq!(
        (error.count, error.ids),
        (2, vec!["2".to_owned(), "2501".to_owned()])
    );
    let declare = json!({"op": "add_property", "on": on, "name": "label", "kind": "int"});
    run(
        2,
        1,
        json!([index("n", false), declare, index("label", true)]),
    )
    .unwrap();
    let read = db.read().unwrap();
    let label = read.catalog().node_type("T").unwrap().properties["label"].id;
    assert_eq!(read.find(label, &Value::Int(2_000)), Ok(NodeId::new(2_002)));
    drop(read);
    // Only the edges of that pair go, and those of the other type stay.
    let remove = |from: &str| {
        json!({"op": "remove_endpoint", "type": "A", "from": from,
                                     "to": "U", "accept_data_loss": true})
    };
    run(3, 2, json!([remove("T")])).unwrap();
    let left = |name: &str| {
        let read = db.read().unwrap();
        let type_id = read.catalog().relationship_type(name).unwrap().id;
        let edges = read.edges().unwrap().map(|edge| edge.unwrap().1);
        edges.filter(|edge| edge.type_id == type_id).count() as u64
    };
    assert_eq!((left("A"), left("B")), (1, count));
    let drops = json!([
        {"op": "drop_relationship_type", "type": "B", "accept_data_loss": true},
        {"op": "drop_node_type", "type": "T", "accept_data_loss": true}
    ]);
    run(4, 3, drops).unwrap();
    assert_eq!(db.read().unwrap().nodes().unwrap().count(), 1);
    let stored = db.store().read().unwrap();
    assert_eq!(
        stored.range(&[7], Some(&[8])).unwrap().count(),
        0,
        "no index entries"
    );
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
    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.roll(from.len() as u64) as usize]
    }
}

const RANDOM: &str = r#"{"format": 1,
  "nodeTypes": {
    "A": {"undeclared": "allow", "properties": {
      "p": {"kind": "int", "optional": true, "index": true},
      "q": {"kind": "string", "optional": true}}},
    "B": {"properties": {"p": {"kind": "int"}, "r": {"kind": "string", "unique": true}}},
    "C": {}},
  "relationshipTypes": {
    "R": {"undeclared": "allow", "endpoints": [{"from": "A", "to": "B"}, {"from": "A", "to": "A"}],
      "properties": {"p": {"kind": "int", "optional": true}}},
    "S": {"endpoints": [{"from": "B", "to": "C"}]}}}"#;

/// Data that fits the schema above, in the form the reference loads.
fn some_data(dice: &mut Dice) -> String {
    let (mut nodes, mut lines, mut edge) = (Vec::new(), Vec::new(), 0);
    for id in 1..=3 + dice.roll(12) {
        let of = dice.pick(&["A", "A", "B", "C"]);
        let mut properties = Map::new();
        if of == "A" {
            if dice.roll(2) == 0 {
                properties.insert("p".to_owned(), json!(dice.roll(4)));
            }
            if dice.roll(2) == 0 {
                let long = dice.roll(12) == 0;
                let text = if long {
                    "x".repeat(600)
                } else {
                    format!("t{}", dice.roll(4))
                };
                properties.insert("q".to_owned(), json!(text));
            }
            for name in ["r", "s"] {
                match dice.roll(6) {
                    0 | 1 => drop(properties.insert(name.to_owned(), json!(dice.roll(9)))),
                    2 => drop(properties.insert(name.to_owned(), json!("other"))),
                    _ => {}
                }
            }
        } else if of == "B" {
            properties.insert("p".to_owned(), json!(dice.roll(3)));
            properties.insert("r".to_owned(), json!(format!("u{id}")));
        }
        nodes.push((id, of));
        lines.push(json!({"node": id.to_string(), "type": of, "properties": properties}));
    }
    for _ in 0..dice.roll(12) {
        let (from, to) = (dice.pick(&nodes), dice.pick(&nodes));
        let of = match (from.1, to.1) {
            ("A", "A" | "B") => "R",
            ("B", "C") => "S",
            _ => continue,
        };
        edge += 1;
        let mut properties = Map::new();
        if of == "R" && dice.roll(2) == 0 {
            let name = dice.pick(&["p", "s"]);
            properties.insert(name.to_owned(), json!(dice.roll(3)));
        }
        lines.push(
            json!({"edge": edge.to_string(), "type": of, "from": from.0.to_string(),
                          "to": to.0.to_string(), "properties": properties}),
        );
    }
    let head = json!({"next_node_id": nodes.len() + 1, "next_edge_id": edge + 1});
    let all = std::iter::once(head).chain(lines);
    all.map(|line| format!("{line}\n")).collect()
}

fn some_step(dice: &mut Dice) -> Json {
    let node = |dice: &mut Dice| dice.pick(&["A", "A", "B", "B", "C", "D"]);
    let edge = |dice: &mut Dice| dice.pick(&["R", "R", "S", "U"]);
    let name = |dice: &mut Dice| dice.pick(&["p", "q", "r", "s", "t"]);
    let on = |dice: &mut Dice| match dice.roll(3) {
        0 => json!({"relationship": edge(dice)}),
        _ => json!({"node": node(dice)}),
    };
    let kind = |dice: &mut Dice| dice.pick(&["int", "int", "string", "float"]);
    let open = |dice: &mut Dice| dice.pick(&["allow", "reject"]);
    let mut step = match dice.roll(18) {
        0 => json!({"op": "create_node_type", "type": node(dice), "undeclared": open(dice)}),
        1 => json!({"op": "create_relationship_type", "type": edge(dice),
                    "endpoints": [{"from": node(dice), "to": node(dice)}]}),
        2 => {
            json!({"op": "add_endpoint", "type": edge(dice), "from": node(dice), "to": node(dice)})
        }
        3 | 4 => json!({"op": "remove_endpoint", "type": edge(dice), "from": node(dice),
                        "to": node(dice)}),
        5 | 6 => json!({"op": "add_property", "on": on(dice), "name": name(dice),
                        "kind": kind(dice), "optional": dice.roll(3) > 0}),
        7 => json!({"op": "relax_property", "on": on(dice), "name": name(dice)}),
        8 => json!({"op": "require_property", "on": on(dice), "name": name(dice)}),
        9 => json!({"op": "drop_property", "on": on(dice), "name": name(dice)}),
        10 => json!({"op": "rename_property", "on": on(dice), "from": name(dice),
                     "to": name(dice)}),
        11 => json!({"op": "set_undeclared", "on": on(dice), "value": open(dice)}),
        12 | 13 => json!({"op": "create_index", "on": {"node": node(dice)}, "name": name(dice),
                          "unique": dice.roll(2) == 0}),
        14 => json!({"op": "drop_index", "on": {"node": node(dice)}, "name": name(dice)}),
        15 if dice.roll(2) == 0 => {
            json!({"op": "rename_relationship_type", "from": edge(dice), "to": edge(dice)})
        }
        15 => json!({"op": "rename_node_type", "from": node(dice), "to": node(dice)}),
        16 => json!({"op": "drop_relationship_type", "type": edge(dice)}),
        _ => json!({"op": "drop_node_type", "type": node(dice)}),
    };
    if dice.roll(4) > 0 {
        step["accept_data_loss"] = json!(true);
    }
    step
}

/// Makes a step more likely to fit, so that most migrations get past their names.
fn fitting(catalog: &mut Catalog, dice: &mut Dice) -> Json {
    // Now and then, whatever comes.
    let tries = if dice.roll(8) == 0 { 0 } else { 12 };
    for _ in 0..tries {
        let step = some_step(dice);
        let change = steps(&json!([step])).remove(0).change;
        let mut after = catalog.clone();
        if after.apply(&change).is_ok() {
            *catalog = after;
            return step;
        }
    }
    some_step(dice)
}

#[test]
fn random_migrations_agree_with_the_reference() {
    let mut codes: BTreeMap<String, u32> = BTreeMap::new();
    // How often each kind of step was applied, and why it was refused.
    let mut seen: BTreeMap<(String, String), u32> = BTreeMap::new();
    let mut applied = 0;
    for seed in 1..=400_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let catalog = Catalog::from_schema_document(RANDOM).unwrap();
        let mut reference = Database::load(catalog, [7; 16], &some_data(&mut dice)).unwrap();
        let db = database(RANDOM);
        sync(&db, &reference, 1);
        let mut number = 1;
        for round in 0..6 {
            let before = db.read().unwrap().catalog().clone();
            let mut planned = before.clone();
            let count = 1 + dice.roll(5);
            let steps = (0..count).map(|_| fitting(&mut planned, &mut dice));
            let steps = Json::from(steps.collect::<Vec<_>>());
            let epoch = db.read().unwrap().epoch();
            let text = file(number, epoch, &steps);
            let case = format!("seed {seed}, round {round}");
            if both(&db, &mut reference, &text, 100 + round, &case) {
                number += 1;
                applied += 1;
                for step in steps.as_array().unwrap() {
                    let op = step["op"].as_str().unwrap().to_owned();
                    *seen.entry((op, "applied".to_owned())).or_default() += 1;
                }
                // The schema is what the steps say, whatever its IDs are.
                let mut planned = before;
                for step in Migration::parse(&text).unwrap().steps {
                    planned.apply(&step.change).unwrap();
                }
                let read = db.read().unwrap();
                assert_eq!(read.catalog().diff(&planned), Ok(vec![]), "{case}");
                assert_eq!(planned.diff(read.catalog()), Ok(vec![]), "{case}");
            } else {
                let done = db.migrate(&text, &request(200 + round), Limits::default());
                let error = refused(done);
                let code = error.code.name().to_owned();
                if let Some(step) = error.step {
                    let op = steps[step]["op"].as_str().unwrap().to_owned();
                    *seen.entry((op, code.clone())).or_default() += 1;
                }
                *codes.entry(code).or_default() += 1;
            }
        }
    }
    println!("applied {applied}, refused {codes:?}");
    // Otherwise the histories do not test what they are for.
    assert!(applied > 300);
    for code in [
        "data_loss_not_accepted",
        "validation_failed",
        "name_taken",
        "dependent_objects",
    ] {
        assert!(codes.get(code).is_some_and(|n| *n > 5), "{code}: {codes:?}");
    }
    // Every row of the table in RFC-0003 §4.2.
    for (op, reason) in [
        ("create_node_type", "name_taken"),
        ("create_relationship_type", "name_taken"),
        ("create_relationship_type", "unknown_object"),
        ("add_endpoint", "name_taken"),
        ("add_property", "name_taken"),
        ("add_property", "validation_failed"),
        ("relax_property", "unknown_object"),
        ("require_property", "validation_failed"),
        ("set_undeclared", "validation_failed"),
        ("create_index", "name_taken"),
        ("create_index", "validation_failed"),
        ("drop_index", "unknown_object"),
        ("rename_node_type", "name_taken"),
        ("rename_relationship_type", "name_taken"),
        ("rename_property", "name_taken"),
        ("remove_endpoint", "data_loss_not_accepted"),
        ("drop_property", "data_loss_not_accepted"),
        ("drop_property", "dependent_objects"),
        ("drop_relationship_type", "data_loss_not_accepted"),
        ("drop_node_type", "data_loss_not_accepted"),
        ("drop_node_type", "dependent_objects"),
    ] {
        for outcome in ["applied", reason] {
            let key = (op.to_owned(), outcome.to_owned());
            assert!(seen.contains_key(&key), "{op} never: {outcome}; {seen:?}");
        }
    }
}

//! What the schema demands of the data (I4), and which failure is reported when
//! there are several (RFC-0002 §6).

use std::collections::BTreeMap;

use manjo_core::{Catalog, CatalogId, EdgeId, Float, Kind, NodeId, Value};
use manjo_graph::check::check;
use manjo_graph::layout::{EdgeRecord, Key, NodeRecord, Properties, PropertyKey};
use manjo_graph::store::{Memory, Store, Write};
use manjo_graph::sum::seal;
use manjo_graph::{Element, Error, Graph, Identity, Request, Result, Transaction};

const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {
    "Person": {"undeclared": "allow", "properties": {
      "code": {"kind": "int", "unique": true, "optional": true},
      "key": {"kind": "string", "unique": true},
      "nick": {"kind": "string", "index": true, "optional": true},
      "size": {"kind": "float", "optional": true}}},
    "Place": {"properties": {
      "name": {"kind": "string"},
      "open": {"kind": "boolean", "optional": true}}}},
  "relationshipTypes": {
    "KNOWS": {"endpoints": [{"from": "Person", "to": "Person"}],
      "properties": {"since": {"kind": "int"}, "note": {"kind": "string", "optional": true}}},
    "NEAR": {"undeclared": "allow", "endpoints": [{"from": "Place", "to": "Place"}]}}}"#;

type Db = Graph<Memory>;

fn database() -> (Db, Catalog) {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let new = Identity {
        database: [1; 16],
        timeline: [2; 16],
    };
    let db = Graph::open(Memory::default(), new).unwrap();
    (db.with_schema(&catalog).unwrap(), catalog)
}
fn request(n: u64) -> Request {
    Request {
        id: u128::from(n).to_be_bytes(),
        fingerprint: [7; 32],
        principal: "tester".to_owned(),
        time: 0,
    }
}
fn write(
    db: &Db,
    n: u64,
    work: impl FnOnce(&mut Transaction<'_, <Memory as Store>::Writer<'_>>) -> Result,
) -> Result {
    let done = db.write(&request(n), |tx| {
        work(tx)?;
        Ok(Vec::new())
    });
    done.map(drop)
}
fn sound(db: &Db) {
    assert_eq!(check(db, true).unwrap(), Vec::<String>::new());
}
fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}
fn node(id: u64) -> NodeId {
    NodeId::new(id).unwrap()
}
fn undeclared(name: &str) -> PropertyKey {
    PropertyKey::Undeclared(name.to_owned())
}

/// The IDs in the schema, by name.
struct Ids(Catalog);
impl Ids {
    fn node(&self, name: &str) -> CatalogId {
        self.0.node_type(name).unwrap().id
    }
    fn edge(&self, name: &str) -> CatalogId {
        self.0.relationship_type(name).unwrap().id
    }
    /// `Person.key`
    fn of(&self, path: &str) -> CatalogId {
        let (on, name) = path.split_once('.').unwrap();
        match self.0.node_type(on) {
            Some(found) => found.properties[name].id,
            None => self.0.relationship_type(on).unwrap().properties[name].id,
        }
    }
    fn key(&self, path: &str) -> PropertyKey {
        PropertyKey::Declared(self.of(path))
    }
    fn person(&self, key: &str) -> Properties {
        [(self.key("Person.key"), text(key))].into()
    }
    fn place(&self) -> Properties {
        [(self.key("Place.name"), text("here"))].into()
    }
}

#[test]
fn a_value_must_have_the_kind_that_is_declared() {
    let (db, catalog) = database();
    let ids = Ids(catalog);
    let values = [
        (Kind::Boolean, Value::Bool(true)),
        (Kind::Int, Value::Int(1)),
        (Kind::Float, Value::Float(Float::new(1.0).unwrap())),
        (Kind::String, text("1")),
    ];
    let mut n = 0;
    for (path, declared) in [
        ("Place.open", Kind::Boolean),
        ("Person.code", Kind::Int),
        ("Person.size", Kind::Float),
        ("Person.nick", Kind::String),
    ] {
        for (kind, value) in &values {
            n += 1;
            let wanted = match *kind == declared {
                true => Ok(()),
                false => Err(Error::WrongKind {
                    property: ids.of(path),
                }),
            };
            // The same whether it comes with the node or later.
            let (type_id, mut properties) = match path.starts_with("Place") {
                true => (ids.node("Place"), ids.place()),
                false => (ids.node("Person"), ids.person(&n.to_string())),
            };
            let done = write(&db, 2 * n, |tx| {
                let id = tx.add_node(type_id, properties.clone())?;
                tx.set(Element::Node(id), ids.key(path), Some(value.clone()))?;
                // So that the next one may hold the same values.
                tx.remove_node(id, false)
            });
            assert_eq!(done, wanted, "{path} = {value:?}");
            properties.insert(ids.key(path), value.clone());
            let done = write(&db, 2 * n + 1, |tx| {
                let id = tx.add_node(type_id, properties)?;
                tx.remove_node(id, false)
            });
            assert_eq!(done, wanted, "{path} = {value:?}, at once");
        }
    }
    sound(&db);
}

#[test]
fn a_property_must_belong_to_the_type() {
    let (db, catalog) = database();
    let ids = Ids(catalog);
    let set = |n, on: &str, key: PropertyKey, value: Option<Value>| {
        write(&db, n, |tx| {
            let id = match on {
                "Person" => tx.add_node(ids.node("Person"), ids.person(&n.to_string()))?,
                _ => tx.add_node(ids.node("Place"), ids.place())?,
            };
            tx.set(Element::Node(id), key, value)
        })
    };
    let one = || Some(Value::Int(1));
    let no = Err(Error::NotAllowed);
    assert_eq!(set(1, "Person", undeclared("other"), one()), Ok(()));
    assert_eq!(set(2, "Place", undeclared("other"), one()), no);
    assert_eq!(set(3, "Place", undeclared("other"), None), no);
    // A declared name must not come in by the back door, where no rule sees it.
    assert_eq!(set(4, "Person", undeclared("code"), one()), no);
    assert_eq!(set(5, "Place", ids.key("Person.code"), one()), no);
    assert_eq!(set(6, "Person", ids.key("Place.open"), None), no);
    for name in ["", "_id", "$x", &"n".repeat(257)] {
        assert_eq!(set(7, "Person", undeclared(name), one()), no, "{name:?}");
    }
    assert_eq!(
        set(8, "Person", undeclared(&"n".repeat(256)), one()),
        Ok(())
    );
    sound(&db);
}

#[test]
fn values_and_objects_have_a_largest_size() {
    let (db, catalog) = database();
    let ids = Ids(catalog);
    let with = |n, key: PropertyKey, length: usize| {
        write(&db, n, |tx| {
            let mut properties = ids.person(&n.to_string());
            properties.insert(key, text(&"x".repeat(length)));
            tx.add_node(ids.node("Person"), properties).map(drop)
        })
    };
    assert_eq!(with(1, undeclared("a"), 65_536), Ok(()));
    assert_eq!(with(2, undeclared("a"), 65_537), Err(Error::TooLong));
    // Two bytes end the text in the index.
    assert_eq!(with(3, ids.key("Person.nick"), 478), Ok(()));
    assert_eq!(with(4, ids.key("Person.nick"), 479), Err(Error::TooLong));

    let many = |count: usize| {
        let more = (0..count).map(|n| (undeclared(&n.to_string()), Value::Bool(true)));
        let mut properties = ids.person("many");
        properties.extend(more);
        properties
    };
    let added = write(&db, 5, |tx| {
        tx.add_node(ids.node("Person"), many(65_535)).map(drop)
    });
    assert_eq!(added, Err(Error::TooMany));
    write(&db, 6, |tx| {
        tx.add_node(ids.node("Person"), many(65_534)).map(drop)
    })
    .unwrap();
    let highest = db.read().unwrap().highest_node().unwrap();
    let one_more = write(&db, 7, |tx| {
        let one = Some(Value::Bool(true));
        tx.set(Element::Node(node(highest)), undeclared("more"), one)
    });
    assert_eq!(one_more, Err(Error::TooMany));
    sound(&db);
}

#[test]
fn required_values_are_checked_at_the_end() {
    let (db, catalog) = database();
    let ids = Ids(catalog);
    write(&db, 1, |tx| {
        let a = tx.add_node(ids.node("Person"), Properties::new())?;
        let b = tx.add_node(ids.node("Person"), ids.person("b"))?;
        let edge = tx.add_edge(ids.edge("KNOWS"), a, b, Properties::new())?;
        tx.set(
            Element::Edge(edge),
            ids.key("KNOWS.since"),
            Some(Value::Int(1)),
        )?;
        tx.set(Element::Node(a), ids.key("Person.key"), Some(text("a")))?;
        // Something that lacks a value and does not outlive the write is fine.
        let gone = tx.add_node(ids.node("Place"), Properties::new())?;
        tx.remove_node(gone, false)
    })
    .unwrap();
    sound(&db);
    let missing = |element, path: &str| {
        let property = ids.of(path);
        Err(Error::Missing { element, property })
    };
    let a = Element::Node(node(1));
    let edge = Element::Edge(EdgeId::new(1).unwrap());
    let cleared = write(&db, 2, |tx| tx.set(a, ids.key("Person.key"), None));
    assert_eq!(cleared, missing(a, "Person.key"));
    let cleared = write(&db, 3, |tx| tx.set(edge, ids.key("KNOWS.since"), None));
    assert_eq!(cleared, missing(edge, "KNOWS.since"));
    // Among the objects of one step, nodes come first, whatever the order of calls.
    let both = write(&db, 4, |tx| {
        tx.set(edge, ids.key("KNOWS.since"), None)?;
        tx.set(a, ids.key("Person.key"), None)
    });
    assert_eq!(both, missing(a, "Person.key"));
    let both = write(&db, 5, |tx| {
        tx.set(edge, ids.key("KNOWS.since"), None)?;
        tx.next_step();
        tx.set(a, ids.key("Person.key"), None)
    });
    assert_eq!(both, missing(edge, "KNOWS.since"));
    sound(&db);
}

#[test]
fn the_unique_value_is_reported_on_the_object_that_was_touched() {
    let (db, catalog) = database();
    let ids = Ids(catalog);
    let person = ids.node("Person");
    write(&db, 1, |tx| {
        tx.add_node(person, ids.person("a"))?;
        tx.add_node(person, ids.person("b")).map(drop)
    })
    .unwrap();
    // Node 1 holds the value longer, and node 2 is to blame.
    let repeated = write(&db, 2, |tx| {
        let key = ids.key("Person.key");
        tx.set(Element::Node(node(2)), key, Some(text("a")))
    });
    let property = ids.of("Person.key");
    let blame = |node| Err(Error::NotUnique { property, node });
    assert_eq!(repeated, blame(node(2)));
    // Both were touched, and node 2 first.
    let repeated = write(&db, 3, |tx| {
        let key = || ids.key("Person.key");
        tx.set(Element::Node(node(2)), key(), Some(text("c")))?;
        tx.next_step();
        tx.set(Element::Node(node(1)), key(), Some(text("c")))
    });
    assert_eq!(repeated, blame(node(2)));
}

#[test]
fn check_notices_data_that_breaks_the_schema() {
    let (_, catalog) = database();
    let ids = Ids(catalog);
    let person = |change: &dyn Fn(&mut Properties)| {
        let mut properties = ids.person("a");
        change(&mut properties);
        let record = NodeRecord {
            type_id: ids.node("Person"),
            properties,
        };
        (Key::Node(node(1)), record.encode())
    };
    let knows = |properties: Properties| {
        let record = EdgeRecord {
            type_id: ids.edge("KNOWS"),
            from: node(1),
            to: node(1),
            properties,
        };
        (Key::Edge(EdgeId::new(1).unwrap()), record.encode())
    };
    let since = |value| Properties::from([(ids.key("KNOWS.since"), value)]);
    let size = ids.key("Person.size");
    let cases = [
        ("kind", person(&|p| drop(p.insert(size.clone(), text("x"))))),
        ("required", person(&|p| p.clear())),
        (
            "declared",
            person(&|p| drop(p.insert(undeclared("code"), text("x")))),
        ),
        (
            "type lacks",
            person(&|p| drop(p.insert(ids.key("Place.open"), Value::Bool(true)))),
        ),
        (
            "too long",
            person(&|p| drop(p.insert(undeclared("x"), text(&"x".repeat(65_537))))),
        ),
        ("kind", knows(since(text("x")))),
        ("required", knows(Properties::new())),
    ];
    for (what, (key, record)) in cases {
        let (db, _) = database();
        write(&db, 1, |tx| {
            let a = tx.add_node(ids.node("Person"), ids.person("a"))?;
            let properties = since(Value::Int(1));
            tx.add_edge(ids.edge("KNOWS"), a, a, properties).map(drop)
        })
        .unwrap();
        sound(&db);
        let key = key.encode();
        let sealed = seal(&key, &record);
        db.store().write(|write| write.put(&key, &sealed)).unwrap();
        // Without the log, which would show any change.
        let problems = check(&db, false).unwrap();
        assert!(
            problems.iter().any(|p| p.contains(what)),
            "{what}: {problems:?}"
        );
    }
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

/// An object as plain data: the name of its type, and its properties by name.
#[derive(Clone, Debug, PartialEq)]
struct Thing {
    of: &'static str,
    ends: Option<(u64, u64)>,
    properties: BTreeMap<String, Value>,
}

/// The graph as plain maps, and which step first touched what in this write.
#[derive(Clone, Default)]
struct Model {
    /// Nodes are false, edges are true: nodes come first.
    things: BTreeMap<(bool, u64), Thing>,
    next: [u64; 2],
    touched: BTreeMap<(bool, u64), usize>,
}

/// Name, kind, required, unique, indexed. In the order of their IDs.
type Rule = (&'static str, Kind, bool, bool, bool);

fn rules(of: &str) -> (&'static [Rule], bool) {
    match of {
        "Person" => (
            &[
                ("code", Kind::Int, false, true, true),
                ("key", Kind::String, true, true, true),
                ("nick", Kind::String, false, false, true),
                ("size", Kind::Float, false, false, false),
            ],
            true,
        ),
        "Place" => (
            &[
                ("name", Kind::String, true, false, false),
                ("open", Kind::Boolean, false, false, false),
            ],
            false,
        ),
        "KNOWS" => (
            &[
                ("note", Kind::String, false, false, false),
                ("since", Kind::Int, true, false, false),
            ],
            false,
        ),
        _ => (&[], true),
    }
}

/// What a model expects to fail, with names instead of IDs.
#[derive(Clone, Debug, PartialEq)]
enum Fails {
    WrongKind(String),
    NotAllowed,
    TooLong,
    Missing((bool, u64), String),
    NotUnique(u64, String),
}

impl Model {
    fn set(
        &mut self,
        at: (bool, u64),
        name: &str,
        value: Option<Value>,
    ) -> std::result::Result<(), Fails> {
        let thing = self.things.get_mut(&at).unwrap();
        let (rules, open) = rules(thing.of);
        let rule = rules.iter().find(|rule| rule.0 == name);
        if rule.is_none() && !open {
            return Err(Fails::NotAllowed);
        }
        if let Some(value) = &value {
            let kind = match value {
                Value::Bool(_) => Kind::Boolean,
                Value::Int(_) => Kind::Int,
                Value::Float(_) => Kind::Float,
                Value::String(_) => Kind::String,
            };
            if rule.is_some_and(|rule| rule.1 != kind) {
                return Err(Fails::WrongKind(name.to_owned()));
            }
            // No text here holds a NUL, which would take two bytes in the index.
            let most = if rule.is_some_and(|rule| rule.4) {
                478
            } else {
                65_536
            };
            if matches!(value, Value::String(text) if text.len() > most) {
                return Err(Fails::TooLong);
            }
        }
        match value {
            Some(value) => drop(thing.properties.insert(name.to_owned(), value)),
            None => drop(thing.properties.remove(name)),
        }
        Ok(())
    }

    /// Finds every failure first, and then picks the one to report.
    fn failure(&self) -> Option<Fails> {
        let mut found = Vec::new();
        for (&at, &step) in &self.touched {
            let Some(thing) = self.things.get(&at) else {
                continue;
            };
            for (place, rule) in rules(thing.of).0.iter().enumerate() {
                let value = thing.properties.get(rule.0);
                if rule.2 && value.is_none() {
                    let what = Fails::Missing(at, rule.0.to_owned());
                    found.push(((step, at, false, place), what));
                }
                let same = |(&other, one): (&(bool, u64), &Thing)| {
                    other != at && one.of == thing.of && one.properties.get(rule.0) == value
                };
                if rule.3 && value.is_some() && self.things.iter().any(same) {
                    let what = Fails::NotUnique(at.1, rule.0.to_owned());
                    found.push(((step, at, true, place), what));
                }
            }
        }
        let first = found.into_iter().min_by_key(|(order, _)| *order);
        first.map(|(_, what)| what)
    }
}

fn element((edge, id): (bool, u64)) -> Element {
    match edge {
        false => Element::Node(node(id)),
        true => Element::Edge(EdgeId::new(id).unwrap()),
    }
}

/// One change to the graph and to the model, which must agree on how it ends.
fn change<W: Write>(
    tx: &mut Transaction<'_, W>,
    ids: &Ids,
    model: &mut Model,
    step: usize,
    dice: &mut Dice,
) -> Result {
    let some = |model: &Model, dice: &mut Dice, fits: &dyn Fn(&(bool, u64), &Thing) -> bool| {
        let found = model.things.iter().filter(|(at, thing)| fits(at, thing));
        let found: Vec<_> = found.map(|(at, _)| *at).collect();
        match found.len() {
            0 => None,
            some => Some(found[dice.roll(some as u64) as usize]),
        }
    };
    let new = |model: &mut Model, of, ends: Option<(u64, u64)>| {
        let place = usize::from(ends.is_some());
        model.next[place] += 1;
        let at = (ends.is_some(), model.next[place]);
        let properties = BTreeMap::new();
        model.things.insert(
            at,
            Thing {
                of,
                ends,
                properties,
            },
        );
        model.touched.entry(at).or_insert(step);
        at
    };
    let key = |of: &str, name: &str| match rules(of).0.iter().any(|rule| rule.0 == name) {
        true => ids.key(&format!("{of}.{name}")),
        false => undeclared(name),
    };
    match dice.roll(12) {
        0..3 => {
            let of = ["Person", "Place"][dice.roll(2) as usize];
            // Mostly with the value it needs, so that some writes succeed.
            let name = if of == "Person" { "key" } else { "name" };
            let value = (dice.roll(8) > 0).then(|| text(&format!("k{}", dice.roll(40))));
            let at = new(model, of, None);
            let given = value.iter().map(|value| (key(of, name), value.clone()));
            let id = tx.add_node(ids.node(of), given.collect())?;
            assert_eq!(id.get(), at.1);
            if value.is_some() {
                assert_eq!(model.set(at, name, value), Ok(()));
            }
        }
        3..5 => {
            let of = ["Person", "Place"][dice.roll(2) as usize];
            let fits = |at: &(bool, u64), thing: &Thing| !at.0 && thing.of == of;
            let from = some(model, dice, &fits);
            let (Some(from), Some(to)) = (from, some(model, dice, &fits)) else {
                return Ok(());
            };
            let of = if of == "Person" { "KNOWS" } else { "NEAR" };
            let since = (of == "KNOWS" && dice.roll(8) > 0).then_some(Value::Int(1));
            let at = new(model, of, Some((from.1, to.1)));
            let given = since.iter().map(|value| (key(of, "since"), value.clone()));
            let given = given.collect();
            let id = tx.add_edge(ids.edge(of), node(from.1), node(to.1), given)?;
            assert_eq!(id.get(), at.1);
            if since.is_some() {
                assert_eq!(model.set(at, "since", since), Ok(()));
            }
        }
        5..11 => {
            let Some(at) = some(model, dice, &|_, _| true) else {
                return Ok(());
            };
            let of = model.things[&at].of;
            let names = [
                "code", "key", "nick", "size", "name", "open", "note", "since", "x",
            ];
            // Mostly a name that the type has.
            let own: Vec<_> = rules(of).0.iter().map(|rule| rule.0).collect();
            let name = match own.is_empty() || dice.roll(12) == 0 {
                true => names[dice.roll(9) as usize],
                false => own[dice.roll(own.len() as u64) as usize],
            };
            let rule = rules(of).0.iter().find(|rule| rule.0 == name);
            let kind = rule.map_or(Kind::Int, |rule| rule.1);
            let value = match (dice.roll(20), kind) {
                (0..3, _) => None,
                (3, _) => Some(Value::Bool(true)),
                (4, Kind::String) => Some(text(&"x".repeat(479))),
                (_, Kind::Boolean) => Some(Value::Bool(false)),
                (_, Kind::Int) => Some(Value::Int(dice.roll(30) as i64)),
                (_, Kind::Float) => Some(Value::Float(Float::new(0.5).unwrap())),
                (_, Kind::String) => Some(text(&format!("k{}", dice.roll(40)))),
            };
            let expected = model.set(at, name, value.clone());
            let done = tx.set(element(at), key(of, name), value);
            match expected {
                Ok(()) => {
                    done?;
                    model.touched.entry(at).or_insert(step);
                }
                Err(expected) => {
                    // The write may go on after it, as if it had not been tried.
                    assert_eq!(done, Err(expected.with_ids(ids, of)));
                }
            }
        }
        _ => {
            let Some(at) = some(model, dice, &|_, _| true) else {
                return Ok(());
            };
            match element(at) {
                Element::Node(id) => tx.remove_node(id, true)?,
                Element::Edge(id) => tx.remove_edge(id)?,
            }
            model.things.remove(&at);
            let hangs = |ends: Option<(u64, u64)>| {
                !at.0 && ends.is_some_and(|(from, to)| from == at.1 || to == at.1)
            };
            model.things.retain(|_, thing| !hangs(thing.ends));
        }
    }
    Ok(())
}

impl Fails {
    fn with_ids(self, ids: &Ids, of: &str) -> Error {
        let property = |name: String| ids.of(&format!("{of}.{name}"));
        match self {
            Self::NotAllowed => Error::NotAllowed,
            Self::TooLong => Error::TooLong,
            Self::WrongKind(name) => Error::WrongKind {
                property: property(name),
            },
            Self::Missing(at, name) => Error::Missing {
                element: element(at),
                property: property(name),
            },
            Self::NotUnique(at, name) => Error::NotUnique {
                property: property(name),
                node: node(at),
            },
        }
    }
}

#[test]
fn random_histories_agree_with_a_model_on_which_error_comes_back() {
    let (mut fine, mut missing, mut repeated, mut several) = (0, 0, 0, 0);
    for seed in 1..=60 {
        let (db, catalog) = database();
        let ids = Ids(catalog);
        let mut dice = Dice(seed * 0x9e37_79b9);
        let mut model = Model::default();
        for round in 0..40 {
            let mut next = model.clone();
            next.touched.clear();
            let done = write(&db, round, |tx| {
                for step in 0..=dice.roll(6) as usize {
                    // One step can change several objects.
                    for _ in 0..=dice.roll(3) {
                        change(tx, &ids, &mut next, step, &mut dice)?;
                    }
                    tx.next_step();
                }
                Ok(())
            });
            match next.failure() {
                None => {
                    assert_eq!(done, Ok(()), "seed {seed}, round {round}");
                    fine += 1;
                    model = next;
                }
                Some(expected) => {
                    match &expected {
                        Fails::NotUnique(..) => repeated += 1,
                        _ => missing += 1,
                    }
                    let at = match &expected {
                        Fails::Missing(at, _) => *at,
                        Fails::NotUnique(id, _) => (false, *id),
                        other => unreachable!("{other:?} comes at once"),
                    };
                    let of = next.things[&at].of;
                    let mut without = next.clone();
                    without.touched.remove(&at);
                    several += u32::from(without.failure().is_some());
                    let expected = expected.with_ids(&ids, of);
                    assert_eq!(done, Err(expected), "seed {seed}, round {round}");
                }
            }
        }
        sound(&db);
        let read = db.read().unwrap();
        let there = read.nodes().unwrap().count() + read.edges().unwrap().count();
        assert_eq!(there, model.things.len());
    }
    // Otherwise the histories do not test what they are for.
    println!("fine {fine}, missing {missing}, repeated {repeated}, several {several}");
    assert!(fine > 200 && missing > 200 && repeated > 100 && several > 100);
}

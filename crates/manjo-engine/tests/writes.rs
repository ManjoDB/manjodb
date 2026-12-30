//! Write documents, against the corpus and against `manjo-ref`, which was written
//! apart from the engine.

use std::collections::BTreeMap;
use std::time::Duration;

use manjo_core::{value_from_json, value_to_json};
use manjo_engine::{Catalog, Database, Error, Options, Parameters, Receipt, Snapshot, Value};
use manjo_ref::Limits;
use serde_json::{Map, Value as Json, json};

const SCHEMA: &str = include_str!("../../../spec/corpus/reference/schema.json");
const DATA: &str = include_str!("../../../spec/corpus/reference/data.jsonl");

/// A request ID for each number.
fn request(n: u64) -> String {
    format!("0198c2f4-7b1a-7cc3-9d1e-{n:012x}")
}
fn parameters(object: &Json) -> Parameters {
    let entries = object.as_object().into_iter().flatten();
    let entries = entries.map(|(name, value)| {
        let value = (!value.is_null()).then(|| value_from_json(value).unwrap());
        (name.clone(), value)
    });
    entries.collect()
}
fn sound(db: &Database) {
    assert_eq!(db.check().unwrap(), Vec::<String>::new());
}

/// The data as `manjo-ref` dumps its own, without the counters.
fn dump(read: &Snapshot) -> String {
    let properties = |properties: &BTreeMap<String, Value>| -> Map<String, Json> {
        let all = properties.iter();
        all.map(|(name, value)| (name.clone(), value_to_json(value)))
            .collect()
    };
    let (mut nodes, mut edges) = (BTreeMap::new(), BTreeMap::new());
    for (name, _) in read.catalog().node_types() {
        for id in read.nodes(name).unwrap() {
            let node = read.node(id.unwrap()).unwrap().unwrap();
            let line = json!({"node": node.id.to_string(), "type": node.node_type,
                              "properties": properties(&node.properties)});
            nodes.insert(node.id, line);
        }
    }
    for (name, _) in read.catalog().relationship_types() {
        for id in read.edges(name).unwrap() {
            let edge = read.edge(id.unwrap()).unwrap().unwrap();
            let line = json!({"edge": edge.id.to_string(), "type": edge.relationship_type,
                              "from": edge.from.to_string(), "to": edge.to.to_string(),
                              "properties": properties(&edge.properties)});
            edges.insert(edge.id, line);
        }
    }
    let lines = nodes.values().chain(edges.values());
    lines.map(|line| format!("{line}\n")).collect()
}
fn dump_ref(db: &manjo_ref::Database) -> String {
    db.dump().split_once('\n').unwrap().1.to_owned()
}

/// Both databases, with the same schema, and with the data of the corpus.
fn fixture(options: Options) -> (Database, manjo_ref::Database) {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let reference = manjo_ref::Database::load(catalog, [7; 16], DATA).unwrap();
    let store = manjo_store_redb::Redb::in_memory().unwrap();
    let db = Database::on(store, options).unwrap();
    db.push(SCHEMA, false).unwrap();
    db.write_tx(|tx| {
        let id = |line: &Json, key: &str| -> u64 { line[key].as_str().unwrap().parse().unwrap() };
        for line in DATA.lines().skip(1) {
            let line: Json = serde_json::from_str(line).unwrap();
            // Some lines have no properties.
            let given = line["properties"].as_object().into_iter().flatten();
            let given: Vec<(&str, Value)> = given
                .map(|(name, value)| (name.as_str(), value_from_json(value).unwrap()))
                .collect();
            let of = line["type"].as_str().unwrap();
            if line.get("node").is_some() {
                assert_eq!(tx.add_node(of, given)?.get(), id(&line, "node"));
                continue;
            }
            let ends = ["from", "to"].map(|end| id(&line, end).to_string().parse().unwrap());
            // The data leaves out some IDs, which are used up here.
            loop {
                let edge = tx.add_edge(of, ends[0], ends[1], given.clone())?;
                if edge.get() == id(&line, "edge") {
                    break;
                }
                tx.remove_edge(edge)?;
            }
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(dump(&db.snapshot().unwrap()), dump_ref(&reference));
    (db, reference)
}

/// What a client would see of either: the receipt, or the code and the place. The
/// number of the commit is left out: the engine has made some to begin with.
fn seen(done: Result<Receipt, Error>) -> Json {
    match done {
        Ok(receipt) => {
            let mut body = receipt.to_json();
            body.as_object_mut().unwrap().remove("commit_seq");
            body
        }
        Err(error) => {
            assert_eq!(error.outcome.name(), "not_committed", "{error}");
            let span = error.span.unwrap_or_default();
            json!([error.code.code(), error.code.name(), span.start, span.end])
        }
    }
}
fn seen_ref(done: Result<manjo_ref::Receipt, manjo_mql::Diagnostic>) -> Json {
    match done {
        Ok(receipt) => {
            let mut body = receipt.to_json();
            body.as_object_mut().unwrap().remove("commit_seq");
            body
        }
        Err(found) => {
            json!([
                found.code.code(),
                found.code.name(),
                found.span.start,
                found.span.end
            ])
        }
    }
}

/// Sends a document to both, which must answer alike and hold the same afterwards.
fn both(
    db: &Database,
    reference: &mut manjo_ref::Database,
    id: &str,
    mql: &str,
    given: &Parameters,
    case: &str,
) -> Json {
    let before = db.snapshot().unwrap().commit_seq().unwrap();
    let same = dump_ref(reference);
    let expected = seen_ref(reference.write(id, mql, given, Limits::default()));
    let done = db.write_once(id, mql, given);
    let commit = done.as_ref().ok().map(|receipt| receipt.commit_seq);
    let found = seen(done);
    assert_eq!(found, expected, "{case}\n{mql}\n{given:?}");
    let read = db.snapshot().unwrap();
    let data = dump_ref(reference);
    assert_eq!(dump(&read), data, "{case}\n{mql}\n{given:?}");
    let after = read.commit_seq().unwrap();
    assert_eq!(after, before + u64::from(data != same), "{case}\n{mql}");
    // Unless it is an old receipt, it names the latest commit.
    assert!(commit.is_none_or(|commit| commit <= after), "{case}");
    found
}

#[test]
fn the_corpus_writes_pass() {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../spec/corpus/reference/cases"
    );
    let mut checked = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_none_or(|extension| extension != "manjoql")
        {
            continue;
        }
        let document = std::fs::read_to_string(&path).unwrap();
        if !document.trim_start().starts_with("write") {
            continue;
        }
        let case = std::fs::read_to_string(path.with_extension("json")).unwrap();
        let case: Json = serde_json::from_str(&case).unwrap();
        let (db, mut reference) = fixture(Options::default());
        let mut labels: Vec<String> = Vec::new();
        for (index, run) in case["runs"].as_array().unwrap().iter().enumerate() {
            let mql = run["mql"].as_str().unwrap_or(&document);
            if !mql.trim_start().starts_with("write") {
                // Both hold the same data, which is all that a read could show.
                continue;
            }
            let label = run["request"]
                .as_str()
                .map_or(index.to_string(), str::to_owned);
            let n = labels.iter().position(|known| *known == label);
            let n = n.unwrap_or_else(|| {
                labels.push(label);
                labels.len() - 1
            });
            let given = parameters(&run["params"]);
            let name = path.display().to_string();
            let id = request(n as u64);
            let found = both(&db, &mut reference, &id, mql, &given, &name);
            let expect = &run["expect"];
            match expect.get("error") {
                Some(error) => assert_eq!(found[1], *error, "{name}"),
                None => {
                    if let Some(rows) = expect.get("rows") {
                        assert_eq!(rows[0], found["row"], "{name}");
                    }
                    if let Some(counts) = expect.get("counts") {
                        assert_eq!(*counts, found["counts"], "{name}");
                    }
                }
            }
            checked += 1;
        }
        sound(&db);
    }
    assert!(checked >= 8, "checked {checked}");
}

#[test]
fn a_request_is_answered_from_its_receipt() {
    let (db, _) = fixture(Options::default());
    let mql = "write\n  add d: User\n  set d.name = $name\n  show d._id, d.age\nend";
    let named = |name: &str| parameters(&json!({"name": name}));
    let first = db.write_once(&request(1), mql, &named("D")).unwrap();
    assert_eq!(first.row_json(), Some(json!({"d_id": "5", "d_age": null})));
    let commit = db.snapshot().unwrap().commit_seq().unwrap();
    assert_eq!(first.commit_seq, commit);
    db.write(mql, &named("other")).unwrap();
    // Layout and comments are no part of the request, nor is the case of its ID.
    let spaced = mql.replace("write\n", "write # again\n\n");
    let upper = request(1).to_uppercase();
    assert_eq!(
        db.write_once(&upper, &spaced, &named("D")),
        Ok(first.clone())
    );
    assert_eq!(db.receipt(&request(1)), Ok(Some(first)));
    assert_eq!(db.receipt(&request(2)), Ok(None));
    let conflict = db.write_once(&request(1), mql, &named("E")).unwrap_err();
    assert_eq!(conflict.code.name(), "idempotency_conflict");
    assert_eq!(db.snapshot().unwrap().commit_seq().unwrap(), commit + 1);
    let bad = db.write_once("1", mql, &named("D")).unwrap_err();
    assert_eq!(bad.code.name(), "invalid_request_id");
    sound(&db);
}

#[test]
fn a_write_that_changes_nothing_has_a_receipt_and_no_commit() {
    let (db, _) = fixture(Options::default());
    let before = db.snapshot().unwrap().commit_seq().unwrap();
    let same = "write\n  node u: User by _id = $id\n  require u.age = 30\n  set u.age = 30\nend";
    let given = parameters(&json!({"id": "1"}));
    let first = db.write_once(&request(1), same, &given).unwrap();
    assert_eq!((first.commit_seq, first.counts_json()), (before, json!({})));
    assert_eq!(
        db.commit_time(before + 1),
        Ok(None),
        "there is no log entry"
    );
    let older = "write\n  node u: User by _id = $id\n  set u.age = 31\nend";
    db.write(older, &given).unwrap();
    // It would be refused now, but it has been answered already.
    assert_eq!(db.write_once(&request(1), same, &given), Ok(first));
    sound(&db);
}

#[test]
fn a_request_sent_many_times_at_once_runs_once() {
    let (db, _) = fixture(Options::default());
    let before = db.snapshot().unwrap().commit_seq().unwrap();
    let mql = "write\n  add d: User\n  set d.name = \"D\"\nend";
    let receipts: Vec<Receipt> = std::thread::scope(|scope| {
        let send = || db.write_once(&request(1), mql, &Parameters::new()).unwrap();
        let threads: Vec<_> = (0..16).map(|_| scope.spawn(send)).collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(receipts.iter().all(|receipt| *receipt == receipts[0]));
    assert_eq!(db.snapshot().unwrap().commit_seq().unwrap(), before + 1);
    sound(&db);
}

#[test]
fn a_receipt_keeps_the_names_of_its_time() {
    let (db, _) = fixture(Options::default());
    let mql = "write\n  add d: User\n  set d.name = \"D\"\nend";
    let first = db.write_once(&request(1), mql, &Parameters::new()).unwrap();
    let mut file = json!({
        "format": 1, "number": 1, "name": "m", "expected_epoch": 1,
        "steps": [{"op": "rename_node_type", "from": "User", "to": "Person"}]
    });
    file["checksum"] = json!(manjo_core::migration_checksum(&file));
    db.migrate(&file.to_string()).unwrap();
    // The document would not even bind any more.
    let again = db.write_once(&request(1), mql, &Parameters::new()).unwrap();
    assert_eq!(again, first);
    assert!(again.nodes.contains_key("User"));
}

#[test]
fn a_write_has_a_budget_and_a_deadline() {
    let mql = "write\n  node u: User by _id = \"1\"\n  remove node u with edges\nend";
    let none = Parameters::new();
    for (changed_objects, fits) in [(6, false), (7, true)] {
        let options = Options {
            changed_objects,
            ..Options::default()
        };
        let (db, mut reference) = fixture(options);
        let limits = Limits {
            changes: changed_objects,
            ..Limits::default()
        };
        let expected = seen_ref(reference.write(&request(1), mql, &none, limits));
        let found = seen(db.write_once(&request(1), mql, &none));
        assert_eq!(found, expected);
        assert_eq!(found[1] == "budget_exceeded", !fits);
        assert_eq!(dump(&db.snapshot().unwrap()), dump_ref(&reference));
    }
    let options = Options {
        write_time: Duration::ZERO,
        ..Options::default()
    };
    let (db, reference) = fixture(options);
    let late = db.write(mql, &none).unwrap_err();
    assert_eq!(late.code.name(), "deadline_exceeded");
    assert_eq!(dump(&db.snapshot().unwrap()), dump_ref(&reference));
}

/// A document cannot make the engine do much more than its budget allows.
#[test]
fn a_hub_is_not_removed_in_one_document() {
    let options = Options {
        changed_objects: 50,
        ..Options::default()
    };
    let store = manjo_store_redb::Redb::in_memory().unwrap();
    let db = Database::on(store, options).unwrap();
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    db.push(schema, false).unwrap();
    db.write_tx(|tx| {
        let hub = tx.add_node("T", [])?;
        for _ in 0..1_200 {
            tx.add_edge("R", hub, hub, [])?;
        }
        Ok(())
    })
    .unwrap();
    let mql = "write\n  node t: T by _id = \"1\"\n  remove node t with edges\nend";
    let refused = db.write(mql, &Parameters::new()).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    assert_eq!(
        refused.span.map(|span| &mql[span.start..span.end]).unwrap(),
        "remove node t with edges"
    );
    sound(&db);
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
    fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.roll(from.len() as u64) as usize].clone()
    }
    fn chance(&mut self, one_in: u64) -> bool {
        self.roll(one_in) == 0
    }
}

const RANDOM: &str = r#"{"format": 1,
  "nodeTypes": {
    "A": {"undeclared": "allow", "properties": {
      "f": {"kind": "float", "optional": true},
      "k": {"kind": "string", "unique": true, "optional": true},
      "n": {"kind": "int", "optional": true, "index": true}}},
    "B": {"properties": {
      "code": {"kind": "int", "unique": true, "optional": true},
      "name": {"kind": "string"},
      "on": {"kind": "boolean", "optional": true}}}},
  "relationshipTypes": {
    "R": {"endpoints": [{"from": "A", "to": "B"}, {"from": "A", "to": "A"}],
      "properties": {"since": {"kind": "int", "optional": true}, "why": {"kind": "string"}}},
    "S": {"undeclared": "allow", "endpoints": [{"from": "B", "to": "B"}]}}}"#;

/// The properties of each type, with a letter for the kind: `u` is undeclared.
fn properties(of: &str) -> &'static [(&'static str, char)] {
    match of {
        "A" => &[
            ("f", 'f'),
            ("k", 's'),
            ("n", 'i'),
            ("free", 'u'),
            ("`odd name`", 'u'),
        ],
        "B" => &[("code", 'i'), ("name", 's'), ("name", 's'), ("on", 'b')],
        "R" => &[("since", 'i'), ("why", 's'), ("why", 's')],
        _ => &[("free", 'u')],
    }
}

/// A document on its way.
struct Writer<'d> {
    dice: &'d mut Dice,
    /// Alias, type, and whether it was removed.
    aliases: Vec<(String, &'static str, bool)>,
    given: BTreeMap<String, Json>,
    /// The type and ID of what there is.
    there: Vec<(String, String)>,
}

impl Writer<'_> {
    fn new_alias(&mut self, of: &'static str) -> String {
        let alias = format!("v{}", self.aliases.len());
        self.aliases.push((alias.clone(), of, false));
        alias
    }

    /// An alias of one of these types. Mostly one that is still there.
    fn some(&mut self, of: &[&str]) -> Option<(String, &'static str)> {
        let any = self.dice.chance(25);
        let fits = self.aliases.iter();
        let fits = fits.filter(|(_, t, gone)| of.contains(t) && (any || !gone));
        let fits: Vec<_> = fits.map(|(alias, t, _)| (alias.clone(), *t)).collect();
        match fits.len() {
            0 => None,
            _ => Some(self.dice.pick(&fits)),
        }
    }

    /// A literal or a parameter.
    fn value(&mut self, kind: char) -> String {
        let kind = match kind {
            'u' => self.dice.pick(&['i', 'i', 's', 'f', 'b']),
            // Now and then the wrong kind.
            kind if self.dice.chance(60) => self.dice.pick(&[kind, 'i', 's', 'b']),
            kind => kind,
        };
        let value = match kind {
            'i' => json!(self.dice.roll(6) as i64 - 1),
            'f' => json!({"$float": self.dice.pick(&["0.5", "1", "-2.25"])}),
            'b' => json!(self.dice.roll(2) == 0),
            _ if self.dice.chance(80) => json!("x".repeat(65_537)),
            _ if self.dice.chance(40) => json!("x".repeat(500)),
            _ => json!(self.dice.pick(&["a", "b", "c", "d\"\n", "é", ""])),
        };
        let long = value.as_str().is_some_and(|text| text.len() > 100);
        if long || self.dice.chance(3) {
            let name = format!("p{}", self.given.len());
            self.given.insert(name.clone(), value);
            return format!("${name}");
        }
        match &value {
            Json::Object(float) => match float["$float"].as_str().unwrap() {
                whole if whole.contains('.') => whole.to_owned(),
                whole => format!("{whole}.0"),
            },
            Json::String(text) => {
                let text = text
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "\\n");
                format!("\"{text}\"")
            }
            other => other.to_string(),
        }
    }

    /// The ID of an object of one of these types. Now and then of another, or of none.
    fn id(&mut self, of: &[&str]) -> String {
        let any = self.dice.chance(15);
        let fits = self.there.iter();
        let fits = fits.filter(|(found, _)| any || of.contains(&found.as_str()));
        let mut fits: Vec<String> = fits.map(|(_, id)| id.clone()).collect();
        if fits.is_empty() || self.dice.chance(15) {
            fits = vec!["9999".to_owned()];
        }
        let id = self.dice.pick(&fits);
        match self.dice.chance(3) {
            false => format!("\"{id}\""),
            true => {
                let name = format!("p{}", self.given.len());
                self.given.insert(name.clone(), json!(id));
                format!("${name}")
            }
        }
    }

    fn property(&mut self) -> Option<(String, char)> {
        let (alias, of) = self.some(&["A", "B", "R", "S"])?;
        let (name, kind) = self.dice.pick(properties(of));
        Some((format!("{alias}.{name}"), kind))
    }

    fn atom(&mut self) -> Option<String> {
        let (left, kind) = self.property()?;
        Some(match self.dice.roll(8) {
            0 | 1 => format!("{left} is {}", self.dice.pick(&["missing", "present"])),
            2 => {
                let (alias, _) = self.some(&["A", "B"])?;
                let id = self.id(&["A", "B"]);
                format!("{alias}._id {} {id}", self.dice.pick(&["=", "!="]))
            }
            3 => {
                let (right, _) = self.property()?;
                format!("{left} {} {right}", self.dice.pick(&["=", "!=", "<"]))
            }
            _ => {
                let order = if kind == 'b' { 2 } else { 6 };
                let operators = ["=", "!=", "<", "<=", ">", ">="];
                let operator = self.dice.pick(&operators[..order]);
                let right = self.value(kind);
                format!("{left} {operator} {right}")
            }
        })
    }

    fn predicate(&mut self, depth: u64) -> Option<String> {
        if depth == 0 || self.dice.chance(2) {
            return self.atom();
        }
        let not = if self.dice.chance(3) { "not " } else { "" };
        let word = self.dice.pick(&[" and ", " or "]);
        let parts = (0..2 + self.dice.roll(2)).map(|_| {
            let part = self.predicate(depth - 1)?;
            Some(match self.dice.chance(4) {
                true => format!("not ({part})"),
                false => format!("({part})"),
            })
        });
        let parts = parts.collect::<Option<Vec<_>>>()?;
        Some(format!("{not}({})", parts.join(word)))
    }

    fn step(&mut self) -> Option<String> {
        Some(match self.dice.roll(20) {
            0..4 => {
                let of = self.dice.pick(&["A", "B"]);
                let alias = self.new_alias(of);
                format!("add {alias}: {of}")
            }
            4..7 => {
                let of = self.dice.pick(&["A", "B"]);
                let id = self.id(&[of]);
                let alias = self.new_alias(of);
                format!("node {alias}: {of} by _id = {id}")
            }
            7 => {
                let (of, key, kind) = self.dice.pick(&[("A", "k", 's'), ("B", "code", 'i')]);
                // Two nodes can hold it, until the end of the document.
                if let Some((twin, _)) = self.some(&[of]).filter(|_| self.dice.chance(2)) {
                    let alias = self.new_alias(of);
                    let value = if of == "A" { "\"a\"" } else { "1" };
                    return Some(format!(
                        "set {twin}.{key} = {value}\n  node {alias}: {of} by {key} = {value}"
                    ));
                }
                let value = self.value(kind);
                let alias = self.new_alias(of);
                format!("node {alias}: {of} by {key} = {value}")
            }
            8 => {
                let of = self.dice.pick(&["R", "S"]);
                let id = self.id(&[of]);
                let alias = self.new_alias(of);
                format!("edge {alias}: {of} by _id = {id}")
            }
            9..12 => {
                let (from, of) = self.some(&["A", "B"])?;
                let to = if of == "A" { &["A", "B"][..] } else { &["B"] };
                let (to, _) = self.some(to)?;
                let of = if of == "A" { "R" } else { "S" };
                let alias = self.new_alias(of);
                format!("connect {from} through {alias}: {of} to {to}")
            }
            12..16 => {
                let mut parts: Vec<String> = Vec::new();
                for _ in 0..=self.dice.roll(3) {
                    let (property, kind) = self.property()?;
                    // Twice in one step is refused before anything runs.
                    if !parts
                        .iter()
                        .any(|part| part.starts_with(&format!("{property} ")))
                    {
                        let value = self.value(kind);
                        parts.push(format!("{property} = {value}"));
                    }
                }
                format!("set {}", parts.join(", "))
            }
            16 => format!("clear {}", self.property()?.0),
            17 => format!("require {}", self.predicate(2)?),
            18 => {
                let (alias, _) = self.some(&["R", "S"])?;
                self.remove(&alias);
                format!("remove edge {alias}")
            }
            _ => {
                let (alias, _) = self.some(&["A", "B"])?;
                self.remove(&alias);
                let edges = if self.dice.chance(2) {
                    " with edges"
                } else {
                    ""
                };
                format!("remove node {alias}{edges}")
            }
        })
    }

    fn remove(&mut self, alias: &str) {
        for (known, _, gone) in &mut self.aliases {
            *gone |= known == alias;
        }
    }

    fn document(&mut self) -> String {
        let mut lines = vec!["write".to_owned()];
        while lines.len() < 2 || !self.dice.chance(5) {
            // Mostly a new node soon gets the value that it needs.
            let step = self.step();
            lines.extend(step.iter().map(|step| format!("  {step}")));
            let needs = match self.aliases.last() {
                Some((alias, "B", false)) => Some(format!("{alias}.name")),
                Some((alias, "R", false)) => Some(format!("{alias}.why")),
                _ => None,
            };
            let made = step.is_some_and(|s| s.starts_with("add") || s.starts_with("connect"));
            if let Some(needs) = needs.filter(|_| made && !self.dice.chance(12)) {
                let value = self.value('s');
                lines.push(format!("  set {needs} = {value}"));
            }
        }
        if self.dice.chance(2) {
            let shown = (0..1 + self.dice.roll(3)).filter_map(|n| {
                let metadata = self.dice.pick(&["_id", "_type", "_id"]);
                let field = match self.dice.chance(2) {
                    true => format!("{}.{metadata}", self.some(&["A", "B", "R", "S"])?.0),
                    false => self.property()?.0,
                };
                Some(format!("{field} as c{n}"))
            });
            let shown: Vec<String> = shown.collect();
            if !shown.is_empty() {
                lines.push(format!("  show {}", shown.join(", ")));
            }
        }
        lines.push("end".to_owned());
        lines.join("\n")
    }
}

/// The type and ID of every object.
fn known(reference: &manjo_ref::Database) -> Vec<(String, String)> {
    let dump = dump_ref(reference);
    let lines = dump.lines().map(|line| {
        let line: Json = serde_json::from_str(line).unwrap();
        let id = line.get("node").or(line.get("edge")).unwrap();
        let text = |json: &Json| json.as_str().unwrap().to_owned();
        (text(&line["type"]), text(id))
    });
    lines.collect()
}

/// What came of the documents of one seed: how often each answer was given.
fn history(seed: u64, documents: u64) -> BTreeMap<String, u32> {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let catalog = Catalog::from_schema_document(RANDOM).unwrap();
    let empty = r#"{"next_node_id": 1, "next_edge_id": 1}"#;
    let mut reference = manjo_ref::Database::load(catalog, [7; 16], empty).unwrap();
    let db = Database::open_in_memory().unwrap();
    db.push(RANDOM, false).unwrap();
    let mut answers = BTreeMap::new();
    let mut sent: Vec<(String, String, Parameters)> = Vec::new();
    for n in 0..documents {
        let mut writer = Writer {
            dice: &mut dice,
            aliases: Vec::new(),
            given: BTreeMap::new(),
            there: known(&reference),
        };
        let mql = writer.document();
        let given = parameters(&json!(writer.given));
        let mut now = (request(n), mql, given);
        if !sent.is_empty() && dice.chance(12) {
            // The same request again, or another with its ID.
            let before = dice.pick(&sent);
            now = match dice.chance(4) {
                false => before,
                true => (before.0, now.1, now.2),
            };
        }
        let case = format!("seed {seed}, document {n}");
        let answer = both(&db, &mut reference, &now.0, &now.1, &now.2, &case);
        let name = answer[1].as_str().unwrap_or("committed").to_owned();
        *answers.entry(name).or_default() += 1;
        sent.push(now);
    }
    sound(&db);
    answers
}

#[test]
fn random_documents_agree_with_the_reference() {
    let mut answers: BTreeMap<String, u32> = BTreeMap::new();
    let histories = std::thread::scope(|scope| {
        let threads = (0..4).map(|thread| {
            let seeds = (0..25).map(move |n| 1 + thread + 4 * n);
            scope.spawn(move || seeds.map(|seed| history(seed, 100)).collect::<Vec<_>>())
        });
        let threads: Vec<_> = threads.collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    for (name, times) in histories.into_iter().flatten() {
        *answers.entry(name).or_default() += times;
    }
    println!("{answers:?}");
    // Otherwise the documents do not test what they are for.
    assert!(answers["committed"] > 3_000, "{answers:?}");
    for name in [
        "ambiguous_match",
        "has_incident_edges",
        "idempotency_conflict",
        "not_found",
        "removed_alias",
        "removed_object",
        "required_missing",
        "requirement_failed",
        "unique_violation",
        "value_too_long",
        "wrong_type",
    ] {
        assert!(
            answers.get(name).is_some_and(|times| *times >= 3),
            "{name}: {answers:?}"
        );
    }
}

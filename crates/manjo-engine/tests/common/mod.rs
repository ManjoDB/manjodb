//! What several tests need: the data of the corpus in both databases, and random
//! documents.
#![allow(dead_code, reason = "no test uses all of it")]

use std::collections::BTreeMap;

use manjo_core::{value_from_json, value_to_json};
use manjo_engine::{Catalog, Database, Error, Options, Parameters, Receipt, Snapshot, Value};
use manjo_ref::Limits;
use serde_json::{Map, Value as Json, json};

pub const SCHEMA: &str = include_str!("../../../../spec/corpus/reference/schema.json");
pub const DATA: &str = include_str!("../../../../spec/corpus/reference/data.jsonl");

/// A request ID for each number.
pub fn request(n: u64) -> String {
    format!("0198c2f4-7b1a-7cc3-9d1e-{n:012x}")
}
pub fn parameters(object: &Json) -> Parameters {
    let entries = object.as_object().into_iter().flatten();
    let entries = entries.map(|(name, value)| {
        let value = (!value.is_null()).then(|| value_from_json(value).unwrap());
        (name.clone(), value)
    });
    entries.collect()
}
pub fn sound(db: &Database) {
    assert_eq!(db.check().unwrap(), Vec::<String>::new());
}

/// The data as `manjo-ref` dumps its own, without the counters.
pub fn dump(read: &Snapshot) -> String {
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
pub fn dump_ref(db: &manjo_ref::Database) -> String {
    db.dump().split_once('\n').unwrap().1.to_owned()
}

/// Both databases, with the same schema, and with the data of the corpus.
pub fn fixture(options: Options) -> (Database, manjo_ref::Database) {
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
pub fn seen(done: Result<Receipt, Error>) -> Json {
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
pub fn seen_ref(done: Result<manjo_ref::Receipt, manjo_mql::Diagnostic>) -> Json {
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
pub fn both(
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
    let commit = done.as_ref().ok().and_then(|receipt| receipt.commit_seq);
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

/// A small generator, so that a failure can be repeated.
pub struct Dice(pub u64);
impl Dice {
    pub fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
    pub fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.roll(from.len() as u64) as usize].clone()
    }
    pub fn chance(&mut self, one_in: u64) -> bool {
        self.roll(one_in) == 0
    }
}

pub const RANDOM: &str = r#"{"format": 1,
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
pub fn properties(of: &str) -> &'static [(&'static str, char)] {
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
pub struct Writer<'d> {
    pub dice: &'d mut Dice,
    /// Alias, type, and whether it was removed.
    pub aliases: Vec<(String, &'static str, bool)>,
    pub given: BTreeMap<String, Json>,
    /// The type and ID of what there is.
    pub there: Vec<(String, String)>,
}

impl Writer<'_> {
    pub fn new_alias(&mut self, of: &'static str) -> String {
        let alias = format!("v{}", self.aliases.len());
        self.aliases.push((alias.clone(), of, false));
        alias
    }

    /// An alias of one of these types. Mostly one that is still there.
    pub fn some(&mut self, of: &[&str]) -> Option<(String, &'static str)> {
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
    pub fn value(&mut self, kind: char) -> String {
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
    pub fn id(&mut self, of: &[&str]) -> String {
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

    pub fn property(&mut self) -> Option<(String, char)> {
        let (alias, of) = self.some(&["A", "B", "R", "S"])?;
        let (name, kind) = self.dice.pick(properties(of));
        Some((format!("{alias}.{name}"), kind))
    }

    pub fn atom(&mut self) -> Option<String> {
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

    pub fn predicate(&mut self, depth: u64) -> Option<String> {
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

    pub fn step(&mut self) -> Option<String> {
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

    /// A read without its `take`, and whether it is `distinct`.
    pub fn read(&mut self) -> (String, bool) {
        let of = self.dice.pick(&["A", "A", "B"]);
        let root = self.new_alias(of);
        let mut lines = vec![format!("find {root}: {of}")];
        if self.dice.chance(2) {
            // Something to seek by, mostly.
            let (name, kind) = self.dice.pick(match of {
                "A" => &[("k", 's'), ("n", 'i'), ("n", 'i'), ("f", 'f')],
                _ => &[("code", 'i'), ("name", 's'), ("on", 'b'), ("code", 'i')],
            });
            let value = match self.dice.chance(6) {
                true => format!("{root}._id = {}", self.id(&[of])),
                // A float can be equal to an integer.
                false if kind == 'i' && self.dice.chance(6) => format!("{root}.{name} = 1.0"),
                false => format!("{root}.{name} = {}", self.value(kind)),
            };
            let more = self.dice.chance(3).then(|| self.atom()).flatten();
            let more = more.map_or(String::new(), |more| format!(" and {more}"));
            lines.push(format!("where {value}{more}"));
        }
        for _ in 0..self.dice.roll(4) {
            if let Some((from, of)) = self.some(&["A", "B"]) {
                let ways = match of {
                    "A" => &[("R", "to", "B"), ("R", "to", "A"), ("R", "from", "A")][..],
                    _ => &[("R", "from", "A"), ("S", "to", "B"), ("S", "from", "B")],
                };
                let (edge, word, to) = self.dice.pick(ways);
                let name = match self.dice.chance(3) {
                    true => String::new(),
                    false => format!("{}: ", self.new_alias(edge)),
                };
                let target = self.new_alias(to);
                lines.push(format!(
                    "follow {from} through {name}{edge} {word} {target}: {to}"
                ));
            }
            if self.dice.chance(3) {
                let predicate = self.predicate(2);
                lines.extend(predicate.map(|predicate| format!("where {predicate}")));
            }
        }
        let shown = (0..1 + self.dice.roll(3)).filter_map(|n| {
            let (alias, of) = self.some(&["A", "B", "R", "S"])?;
            let metadata: &[&str] = match of {
                "R" | "S" => &["_id", "_type", "_from", "_to"],
                _ => &["_id", "_type"],
            };
            let field = match self.dice.chance(2) {
                true => format!("{alias}.{}", self.dice.pick(metadata)),
                false => self.property()?.0,
            };
            Some(format!("{field} as c{n}"))
        });
        let shown: Vec<String> = shown.collect();
        let distinct = self.dice.chance(4);
        let word = if distinct { "distinct " } else { "" };
        lines.push(format!("show {word}{}", shown.join(", ")));
        (lines.join("\n"), distinct)
    }

    pub fn remove(&mut self, alias: &str) {
        for (known, _, gone) in &mut self.aliases {
            *gone |= known == alias;
        }
    }

    pub fn document(&mut self) -> String {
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
pub fn known(reference: &manjo_ref::Database) -> Vec<(String, String)> {
    let dump = dump_ref(reference);
    let lines = dump.lines().map(|line| {
        let line: Json = serde_json::from_str(line).unwrap();
        let id = line.get("node").or(line.get("edge")).unwrap();
        let text = |json: &Json| json.as_str().unwrap().to_owned();
        (text(&line["type"]), text(id))
    });
    lines.collect()
}

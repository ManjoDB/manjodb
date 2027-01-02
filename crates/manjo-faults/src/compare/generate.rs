//! Makes up schemas, documents, and migrations. Most fit what is there, and some do
//! not, on purpose.

use std::collections::BTreeMap;

use manjo_core::{Catalog, Kind, Migration, Property, migration_checksum};
use serde_json::{Map, Value as Json, json};

/// A small generator, so that a history can be made again.
#[derive(Clone, Debug)]
pub(crate) struct Dice(crate::Dice);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(crate::Dice::new(seed, 0x636f_6d70))
    }

    pub fn roll(&mut self, sides: u64) -> u64 {
        self.0.roll(sides)
    }

    pub fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.roll(from.len() as u64) as usize].clone()
    }

    pub fn chance(&mut self, one_in: u64) -> bool {
        self.roll(one_in) == 0
    }
}

const NODES: [&str; 5] = ["A", "B", "C", "Big thing", "D"];
const EDGES: [&str; 4] = ["R", "S", "HAS `X`", "T"];
const NAMES: [&str; 6] = ["k", "n", "f", "on", "odd name", "é"];
/// Names that types mostly do not declare.
const LOOSE: [&str; 3] = ["free", "n", "1st"];

/// A name as a document writes it.
fn quoted(name: &str) -> String {
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    match plain && !name.starts_with(|c: char| c.is_ascii_digit()) && name != "on" {
        true => name.to_owned(),
        false => format!("`{}`", name.replace('`', "``")),
    }
}

fn properties(dice: &mut Dice, on_nodes: bool) -> Json {
    let mut all = Map::new();
    for name in NAMES {
        if dice.roll(3) > 0 {
            continue;
        }
        // Mostly the same for the same name, so that another schema can follow this one.
        let usual = match name {
            "k" | "odd name" => "string",
            "f" => "float",
            "on" => "boolean",
            _ => "int",
        };
        let kind = match dice.chance(8) {
            true => dice.pick(&["int", "string", "float", "boolean"]),
            false => usual,
        };
        let mut property = json!({"kind": kind});
        if dice.roll(4) > 0 {
            property["optional"] = json!(true);
        }
        match dice.roll(5) {
            0 | 1 if on_nodes => property["unique"] = json!(true),
            2 if on_nodes => property["index"] = json!(true),
            _ => {}
        }
        all.insert(name.to_owned(), property);
    }
    Json::Object(all)
}

/// 1 to 4 node types and 0 to 4 relationship types.
pub(crate) fn schema(dice: &mut Dice) -> Json {
    let nodes = &NODES[..1 + dice.roll(4) as usize];
    let edges = &EDGES[..dice.pick(&[0, 1, 1, 2, 2, 3, 4])];
    let open = |dice: &mut Dice, of: &mut Json| {
        if dice.chance(3) {
            of["undeclared"] = json!("allow");
        }
    };
    let (mut node_types, mut relationship_types) = (Map::new(), Map::new());
    for name in nodes {
        let mut of = json!({"properties": properties(dice, true)});
        open(dice, &mut of);
        node_types.insert((*name).to_owned(), of);
    }
    for name in edges {
        let mut ends: Vec<Json> = Vec::new();
        for _ in 0..1 + dice.roll(3) {
            let pair = json!({"from": dice.pick(nodes), "to": dice.pick(nodes)});
            if !ends.contains(&pair) {
                ends.push(pair);
            }
        }
        let mut of = json!({"properties": properties(dice, false), "endpoints": ends});
        open(dice, &mut of);
        relationship_types.insert((*name).to_owned(), of);
    }
    json!({"format": 1, "nodeTypes": node_types, "relationshipTypes": relationship_types})
}

/// What there is, as the next step finds it.
pub(crate) struct Now<'n> {
    pub catalog: &'n Catalog,
    /// The objects, as `manjo-ref` dumps them.
    pub objects: String,
    /// The queries that have another page.
    pub queries: Vec<u64>,
    /// What the clock says.
    pub time: i64,
}

const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;

/// When a client made its request: mostly now, and otherwise at a time that is just
/// allowed, or just not.
fn made(dice: &mut Dice, now: i64) -> i64 {
    match dice.chance(10) {
        false => now,
        true => {
            now + dice.pick(&[
                4 * MINUTE,
                5 * MINUTE,
                5 * MINUTE + 1,
                -HOUR,
                -23 * HOUR,
                -24 * HOUR,
                -24 * HOUR - 1,
                -30 * HOUR,
            ])
        }
    }
}

/// What it remembers of a history.
#[derive(Debug, Default)]
pub(crate) struct Maker {
    /// The writes so far, to send some again.
    sent: Vec<Json>,
    /// How many queries there were.
    queries: u64,
    /// Whether there is a backup.
    saved: bool,
}

impl Maker {
    /// The next step.
    pub fn step(&mut self, dice: &mut Dice, now: &Now<'_>) -> Json {
        let catalog = now.catalog;
        let mut joined = Vec::new();
        let objects = now.objects.lines();
        let objects = objects.map(|line| serde_json::from_str(line).expect("it writes JSON"));
        let objects: Vec<Json> = objects.collect();
        let lines = objects.iter().map(|line| {
            let ends = [&line["from"], &line["to"]];
            joined.extend(
                ends.iter()
                    .filter_map(|end| end.as_str().map(str::to_owned)),
            );
            let id = line.get("node").or(line.get("edge")).and_then(Json::as_str);
            let text = |json: Option<&str>| json.unwrap_or_default().to_owned();
            (text(line["type"].as_str()), text(id))
        });
        let there = lines.collect();
        let mut document = Document {
            there,
            joined,
            objects,
            dice,
            catalog,
            aliases: Vec::new(),
            given: BTreeMap::new(),
        };
        // From 100 on is what needs many tries before a mistake shows: paths, and seeks
        // by a value of another kind.
        match document.dice.roll(125) {
            0..42 => self.write(&mut document, now.time),
            43 => {
                let jump = document.dice.pick(&[
                    MINUTE,
                    HOUR,
                    6 * HOUR,
                    13 * HOUR,
                    25 * HOUR,
                    25 * HOUR,
                    49 * HOUR,
                    1000 * HOUR,
                    -HOUR,
                    -30 * HOUR,
                    -1000 * HOUR,
                ]);
                json!({"do": "time", "to": now.time + jump})
            }
            44..50 => {
                let mut step = self.write(&mut document, now.time);
                step["do"] = json!("cut");
                step["at"] = json!(document.dice.roll(1001));
                step["seed"] = json!(document.dice.roll(1 << 32));
                step
            }
            50..54 => {
                let mut step = document.change();
                step["do"] = json!("dry");
                step
            }
            54 => {
                let asked = match self.sent.is_empty() || document.dice.chance(3) {
                    // One that may still arrive.
                    true => self.request(&mut document, now.time),
                    false => document.dice.pick(&self.sent),
                };
                json!({"do": "lookup", "id": asked["id"], "made": asked["made"]})
            }
            55..77 | 116..125 => {
                self.queries += 1;
                let mql = document.read();
                let take = document.dice.pick(&[1, 2, 3, 7, 1000]);
                json!({"do": "read", "key": self.queries, "mql": mql, "take": take,
                       "params": document.given})
            }
            77..86 if !now.queries.is_empty() => {
                json!({"do": "next", "key": dice.pick(&now.queries)})
            }
            86..89 => document.find(),
            89..93 | 100..116 if document.join().is_some() => document.path(),
            93..97 => json!({"do": "migrate", "steps": migration(dice, catalog)}),
            97 => json!({"do": "push", "schema": schema(dice), "accept": dice.chance(2)}),
            98 if document.dice.chance(3) => json!({"do": "move"}),
            98 => json!({"do": "reopen"}),
            42 | 99 => {
                let again = self.saved && !document.dice.chance(3);
                self.saved = true;
                json!({"do": if again { "restore" } else { "backup" }})
            }
            // No query has another page.
            _ => self.write(&mut document, now.time),
        }
    }

    fn write(&mut self, document: &mut Document<'_>, now: i64) -> Json {
        if !self.sent.is_empty() && document.dice.chance(14) {
            let again = document.dice.pick(&self.sent);
            if document.dice.roll(4) > 0 {
                return again;
            }
            // Another request with the same number.
            let mut step = document.change();
            (step["id"], step["made"]) = (again["id"].clone(), again["made"].clone());
            return step;
        }
        self.request(document, now)
    }

    /// A new request, which is remembered.
    fn request(&mut self, document: &mut Document<'_>, now: i64) -> Json {
        let mut step = document.change();
        step["id"] = json!(self.sent.len());
        step["made"] = json!(made(document.dice, now));
        self.sent.push(step.clone());
        step
    }
}

/// A name in a document, and what it stands for.
#[derive(Clone, Debug)]
struct Alias {
    name: String,
    of: String,
    is_edge: bool,
    gone: bool,
}

/// A document on its way.
struct Document<'d> {
    dice: &'d mut Dice,
    catalog: &'d Catalog,
    aliases: Vec<Alias>,
    given: BTreeMap<String, Json>,
    /// The type and ID of what there is.
    there: Vec<(String, String)>,
    /// The IDs of nodes at the ends of edges.
    joined: Vec<String>,
    /// What there is, as `manjo-ref` dumps it.
    objects: Vec<Json>,
}

impl Document<'_> {
    fn node_type(&mut self) -> Option<String> {
        let all: Vec<String> = self
            .catalog
            .node_types()
            .map(|(name, _)| name.to_owned())
            .collect();
        (!all.is_empty()).then(|| self.dice.pick(&all))
    }

    /// The declared properties of a type, and whether it takes others.
    fn declared(&self, of: &str, is_edge: bool) -> (Vec<(String, Property)>, bool) {
        let copy = |all: &BTreeMap<String, Property>| {
            all.iter()
                .map(|(name, property)| (name.clone(), property.clone()))
                .collect()
        };
        match is_edge {
            true => self
                .catalog
                .relationship_type(of)
                .map_or((Vec::new(), false), |found| {
                    (copy(&found.properties), found.allows_undeclared)
                }),
            false => self
                .catalog
                .node_type(of)
                .map_or((Vec::new(), false), |found| {
                    (copy(&found.properties), found.allows_undeclared)
                }),
        }
    }

    /// The ways an edge can join two types: relationship type, from, to.
    fn joins(&self) -> Vec<(String, String, String)> {
        let name = |id| {
            self.catalog
                .node_type_name(id)
                .unwrap_or_default()
                .to_owned()
        };
        let all = self.catalog.relationship_types();
        let all = all.flat_map(|(of, found)| {
            found
                .endpoints()
                .map(move |(from, to)| (of.to_owned(), from, to))
        });
        all.map(|(of, from, to)| (of, name(from), name(to)))
            .collect()
    }

    fn new_alias(&mut self, of: &str, is_edge: bool) -> String {
        let name = format!("v{}", self.aliases.len());
        self.aliases.push(Alias {
            name: name.clone(),
            of: of.to_owned(),
            is_edge,
            gone: false,
        });
        name
    }

    /// An alias that fits. Mostly one that is still there.
    fn some(&mut self, fits: impl Fn(&Alias) -> bool) -> Option<Alias> {
        let any = self.dice.chance(25);
        let all = self
            .aliases
            .iter()
            .filter(|alias| fits(alias) && (any || !alias.gone));
        let all: Vec<Alias> = all.cloned().collect();
        (!all.is_empty()).then(|| self.dice.pick(&all))
    }

    /// A value of a kind, or of any if it is `None`.
    fn json_value(&mut self, kind: Option<Kind>) -> Json {
        let any = [
            Kind::Int,
            Kind::Int,
            Kind::Float,
            Kind::Float,
            Kind::String,
            Kind::Boolean,
        ];
        let kind = match kind {
            // Now and then the wrong one.
            Some(kind) if !self.dice.chance(60) => kind,
            _ => self.dice.pick(&any),
        };
        match kind {
            Kind::Int if self.dice.chance(30) => json!({"$int": "9007199254740993"}),
            Kind::Int => json!(self.dice.roll(6) as i64 - 1),
            Kind::Float => json!({"$float": self.dice.pick(&["0.5", "1", "-2.25", "3"])}),
            Kind::Boolean => json!(self.dice.chance(2)),
            Kind::String if self.dice.chance(120) => json!("x".repeat(65_537)),
            Kind::String if self.dice.chance(40) => json!("x".repeat(500)),
            Kind::String if self.dice.chance(4) => json!(self.dice.pick(&[
                "Pay-ment",
                "payment old\nOld Name",
                "a pay ment",
                "PAY",
                "x é 9",
                "repayments",
            ])),
            Kind::String => json!(self.dice.pick(&["a", "b", "c", "d\"\n", "é", "", "a\0"])),
        }
    }

    /// The same, as a literal or a parameter.
    fn value(&mut self, kind: Option<Kind>) -> String {
        let value = self.json_value(kind);
        let long = value
            .as_str()
            .is_some_and(|text| text.len() > 100 || text.contains('\0'));
        if long || self.dice.chance(3) {
            return self.parameter(value);
        }
        match &value {
            Json::Object(tagged) => match (tagged.get("$int"), tagged.get("$float")) {
                (Some(Json::String(int)), _) => int.clone(),
                (_, Some(Json::String(float))) if float.contains('.') => float.clone(),
                (_, Some(Json::String(float))) => format!("{float}.0"),
                _ => unreachable!("made above"),
            },
            Json::String(text) => {
                let text = text.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{}\"", text.replace('\n', "\\n"))
            }
            other => other.to_string(),
        }
    }

    fn parameter(&mut self, value: Json) -> String {
        let name = format!("p{}", self.given.len());
        self.given.insert(name.clone(), value);
        format!("${name}")
    }

    /// `None`, mostly, if there is no object of this type to find.
    fn worth_finding(&mut self, of: &str) -> Option<()> {
        let any = self.there.iter().any(|(found, _)| found == of);
        (any || self.dice.chance(12)).then_some(())
    }

    /// The ID of an object of a type. Now and then of another, or of none.
    fn id(&mut self, of: &str) -> String {
        let any = self.dice.chance(25);
        let fits = self.there.iter().filter(|(found, _)| any || found == of);
        let mut fits: Vec<String> = fits.map(|(_, id)| id.clone()).collect();
        if fits.is_empty() || self.dice.chance(25) {
            fits = vec!["9999".to_owned()];
        }
        let id = self.dice.pick(&fits);
        match self.dice.chance(3) {
            true => self.parameter(json!(id)),
            false => format!("\"{id}\""),
        }
    }

    /// A property of an alias, and its kind if it is declared.
    fn property_of(&mut self, alias: &Alias) -> Option<(String, Option<Kind>)> {
        let (declared, open) = self.declared(&alias.of, alias.is_edge);
        let loose = open && self.dice.chance(3);
        // Now and then one that the type may not have.
        if declared.is_empty() && !open && !self.dice.chance(12) {
            return None;
        }
        if loose || declared.is_empty() {
            let name = self.dice.pick(&LOOSE);
            let kind = declared.iter().find(|(known, _)| known == name);
            let kind = kind.map(|(_, property)| property.kind);
            return Some((format!("{}.{}", alias.name, quoted(name)), kind));
        }
        let (name, property) = self.dice.pick(&declared);
        let kind = Some(property.kind);
        Some((format!("{}.{}", alias.name, quoted(&name)), kind))
    }

    fn property(&mut self) -> Option<(String, Option<Kind>)> {
        let alias = self.some(|_| true)?;
        self.property_of(&alias)
    }

    fn atom(&mut self) -> Option<String> {
        if self.dice.chance(8) {
            let alias = self.some(|alias| !alias.is_edge)?;
            let id = self.id(&alias.of);
            return Some(format!(
                "{}._id {} {id}",
                alias.name,
                self.dice.pick(&["=", "!="])
            ));
        }
        let (left, kind) = self.property()?;
        Some(match self.dice.roll(7) {
            0 | 1 => format!("{left} is {}", self.dice.pick(&["missing", "present"])),
            2 => {
                let (right, _) = self.property()?;
                format!("{left} {} {right}", self.dice.pick(&["=", "!=", "<"]))
            }
            _ => {
                let order = if kind == Some(Kind::Boolean) { 2 } else { 6 };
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
        let mut parts = Vec::new();
        for _ in 0..2 + self.dice.roll(2) {
            let part = self.predicate(depth - 1)?;
            let not = if self.dice.chance(4) { "not " } else { "" };
            parts.push(format!("{not}({part})"));
        }
        Some(format!("{not}({})", parts.join(word)))
    }

    /// Lines that give a new object what its type requires, mostly.
    fn fill(&mut self, alias: &str) -> Vec<String> {
        let Some(alias) = self
            .aliases
            .iter()
            .find(|known| known.name == alias)
            .cloned()
        else {
            return Vec::new();
        };
        let (declared, open) = self.declared(&alias.of, alias.is_edge);
        let mut lines = Vec::new();
        if open && self.dice.chance(2) && declared.iter().all(|(name, _)| name != "free") {
            lines.push(format!("set {}.free = {}", alias.name, self.value(None)));
        }
        for (name, property) in declared {
            let wanted = match property.optional {
                true => self.dice.chance(3),
                false => !self.dice.chance(20),
            };
            if wanted {
                // A unique value should mostly be one that nobody has.
                let value = match property.kind {
                    Kind::String if property.unique => format!("\"u{}\"", self.dice.roll(500)),
                    Kind::Int if property.unique => self.dice.roll(500).to_string(),
                    kind => self.value(Some(kind)),
                };
                lines.push(format!("set {}.{} = {value}", alias.name, quoted(&name)));
            }
        }
        lines
    }

    fn write_step(&mut self) -> Option<Vec<String>> {
        Some(match self.dice.roll(20) {
            0..5 => {
                let of = self.node_type()?;
                let alias = self.new_alias(&of, false);
                let mut lines = vec![format!("add {alias}: {}", quoted(&of))];
                lines.extend(self.fill(&alias));
                lines
            }
            5..8 => {
                let of = self.node_type()?;
                self.worth_finding(&of)?;
                let id = self.id(&of);
                let alias = self.new_alias(&of, false);
                vec![format!("node {alias}: {} by _id = {id}", quoted(&of))]
            }
            8 => {
                let of = self.node_type()?;
                let (declared, _) = self.declared(&of, false);
                let mut keys = declared;
                keys.retain(|(_, property)| property.unique);
                if keys.is_empty() {
                    return None;
                }
                let (name, property) = self.dice.pick(&keys);
                let value = self.value(Some(property.kind));
                // Two nodes can hold it, until the end of the document.
                let twin = self.some(|alias| !alias.is_edge && alias.of == of);
                let twin = twin.filter(|_| self.dice.chance(2));
                let alias = self.new_alias(&of, false);
                let (of, name) = (quoted(&of), quoted(&name));
                let mut lines = Vec::new();
                lines.extend(twin.map(|twin| format!("set {}.{name} = {value}", twin.name)));
                lines.push(format!("node {alias}: {of} by {name} = {value}"));
                lines
            }
            9 => {
                let (of, ..) = self.join()?;
                self.worth_finding(&of)?;
                let id = self.id(&of);
                let alias = self.new_alias(&of, true);
                vec![format!("edge {alias}: {} by _id = {id}", quoted(&of))]
            }
            10..13 => {
                let (of, from, to) = self.join()?;
                let from = self.some(|alias| !alias.is_edge && alias.of == from)?;
                let to = self.some(|alias| !alias.is_edge && alias.of == to)?;
                let alias = self.new_alias(&of, true);
                let of = quoted(&of);
                let mut lines = vec![format!(
                    "connect {} through {alias}: {of} to {}",
                    from.name, to.name
                )];
                lines.extend(self.fill(&alias));
                lines
            }
            13..16 => {
                let mut parts: Vec<(String, String)> = Vec::new();
                for _ in 0..=self.dice.roll(3) {
                    let (property, kind) = self.property()?;
                    // Twice in one step is refused before anything runs.
                    if parts.iter().all(|(known, _)| *known != property) {
                        let value = self.value(kind);
                        parts.push((property, value));
                    }
                }
                let parts = parts
                    .iter()
                    .map(|(property, value)| format!("{property} = {value}"));
                vec![format!("set {}", parts.collect::<Vec<_>>().join(", "))]
            }
            16 => vec![format!("clear {}", self.property()?.0)],
            17 => vec![format!("require {}", self.predicate(2)?)],
            18 => {
                let alias = self.some(|alias| alias.is_edge)?.name;
                self.remove(&alias);
                vec![format!("remove edge {alias}")]
            }
            _ => {
                let alias = self.some(|alias| !alias.is_edge)?.name;
                self.remove(&alias);
                let edges = if self.dice.chance(2) {
                    " with edges"
                } else {
                    ""
                };
                vec![format!("remove node {alias}{edges}")]
            }
        })
    }

    fn join(&mut self) -> Option<(String, String, String)> {
        let all = self.joins();
        (!all.is_empty()).then(|| self.dice.pick(&all))
    }

    fn remove(&mut self, name: &str) {
        for alias in &mut self.aliases {
            alias.gone |= alias.name == name;
        }
    }

    /// One field of `show`.
    fn field(&mut self, n: u64) -> Option<String> {
        let alias = self.some(|_| true)?;
        let metadata: &[&str] = match alias.is_edge {
            true => &["_id", "_type", "_from", "_to"],
            false => &["_id", "_type"],
        };
        let field = match self.dice.chance(2) {
            true => format!("{}.{}", alias.name, self.dice.pick(metadata)),
            false => self.property_of(&alias)?.0,
        };
        Some(format!("{field} as c{n}"))
    }

    /// A write: mostly a document, and otherwise lists.
    fn change(&mut self) -> Json {
        if self.dice.chance(6)
            && let Some(lists) = self.lists()
        {
            return json!({"do": "write", "lists": lists});
        }
        let mql = self.write();
        json!({"do": "write", "mql": mql, "params": self.given})
    }

    /// A unique property of a node type, if it has one.
    fn key_of(&mut self, of: &str) -> Option<String> {
        let (declared, _) = self.declared(of, false);
        let unique = declared.into_iter().filter(|(_, property)| property.unique);
        let unique: Vec<String> = unique.map(|(name, _)| name).collect();
        (!unique.is_empty()).then(|| self.dice.pick(&unique))
    }

    /// A request for `sync`: what there is, with some of it left out, changed, or added.
    fn lists(&mut self) -> Option<Json> {
        let names = self.catalog.node_types().map(|(name, _)| name.to_owned());
        let names: Vec<String> = names.collect();
        let mut keys: BTreeMap<String, String> = BTreeMap::new();
        for of in names {
            if let Some(key) = self.key_of(&of) {
                keys.insert(of, key);
            }
        }
        if keys.is_empty() {
            return None;
        }
        // The values that name nodes, old and new, by type.
        let mut values: BTreeMap<String, Vec<Json>> = BTreeMap::new();
        for node in self.objects.iter().filter(|line| line["node"].is_string()) {
            let of = node["type"].as_str().unwrap_or_default();
            if let Some(value) = keys.get(of).and_then(|key| node["properties"].get(key)) {
                values.entry(of.to_owned()).or_default().push(value.clone());
            }
        }
        let mut nodes = Map::new();
        for (of, key) in &keys {
            if self.dice.chance(3) {
                continue;
            }
            let rows = self.node_rows(of, key);
            let named = rows.iter().filter_map(|row| row.get(key));
            let all = values.entry(of.clone()).or_default();
            all.extend(named.filter(|value| !value.is_null()).cloned());
            nodes.insert(of.clone(), json!({"key": key, "rows": rows}));
        }
        let mut edges = Map::new();
        for (of, from, to) in self.joins() {
            let (Some(from_key), Some(to_key)) = (keys.get(&from), keys.get(&to)) else {
                continue;
            };
            if edges.contains_key(&of) || self.dice.chance(4) {
                continue;
            }
            let rows = self.edge_rows(&of, [&from, &to], [from_key, to_key], &values);
            edges.insert(
                of,
                json!({"from": {"type": from, "key": from_key},
                       "to": {"type": to, "key": to_key}, "rows": rows}),
            );
        }
        let mut lists = json!({"nodes": nodes, "edges": edges});
        if self.dice.roll(3) > 0 {
            lists["remove_others"] = json!(self.dice.roll(4) > 0);
        }
        Some(lists)
    }

    fn node_rows(&mut self, of: &str, key: &str) -> Vec<Json> {
        let objects = self.objects.iter();
        let old = objects.filter(|line| line["node"].is_string() && line["type"] == of);
        let old: Vec<Json> = old.map(|node| node["properties"].clone()).collect();
        let mut rows = Vec::new();
        for mut row in old {
            if row.get(key).is_none() || self.dice.chance(5) {
                continue;
            }
            if self.dice.chance(4) {
                let name = self.name_of(of, false);
                row[name.as_str()] = self.plain(of, &name, false);
            }
            rows.push(row);
        }
        for _ in 0..self.dice.roll(3) {
            let mut row = json!({});
            let (declared, _) = self.declared(of, false);
            for (name, property) in declared {
                if name == key || !property.optional || self.dice.chance(2) {
                    row[name.as_str()] = self.plain(of, &name, false);
                }
            }
            rows.push(row);
        }
        // Mostly each key once.
        if !self.dice.chance(25) {
            let mut known = Vec::new();
            rows.retain(|row| {
                let new = row[key] != Json::Null && !known.contains(&row[key]);
                known.push(row[key].clone());
                new
            });
        }
        rows
    }

    fn edge_rows(
        &mut self,
        of: &str,
        types: [&String; 2],
        keys: [&String; 2],
        values: &BTreeMap<String, Vec<Json>>,
    ) -> Vec<Json> {
        let value_of = |objects: &[Json], id: &Json, key: &str| {
            let node = objects.iter().find(|line| line["node"] == *id);
            node.and_then(|node| node["properties"].get(key)).cloned()
        };
        let mut rows = Vec::new();
        for edge in self.objects.clone() {
            if !edge["edge"].is_string() || edge["type"] != of || self.dice.chance(5) {
                continue;
            }
            let ends = [
                value_of(&self.objects, &edge["from"], keys[0]),
                value_of(&self.objects, &edge["to"], keys[1]),
            ];
            if let [Some(from), Some(to)] = ends {
                let properties = edge.get("properties").cloned().unwrap_or(json!({}));
                rows.push(json!({"from": from, "to": to, "properties": properties}));
            }
        }
        let [from, to] = types.map(|of| values.get(of).cloned().unwrap_or_default());
        for _ in 0..self.dice.roll(3) {
            if from.is_empty() || to.is_empty() {
                break;
            }
            let mut row = json!({"from": self.dice.pick(&from), "to": self.dice.pick(&to)});
            if self.dice.chance(2) {
                let name = self.name_of(of, true);
                row["properties"] = json!({name.clone(): self.plain(of, &name, true)});
            }
            rows.push(row);
        }
        rows
    }

    /// A value for a property, as JSON. Now and then null, or one of another kind.
    fn plain(&mut self, of: &str, name: &str, is_edge: bool) -> Json {
        if self.dice.chance(12) {
            return Json::Null;
        }
        let (declared, _) = self.declared(of, is_edge);
        let found = declared.iter().find(|(known, _)| known == name);
        let kind = found.map(|(_, property)| property.kind);
        self.json_value(kind)
    }

    fn write(&mut self) -> String {
        let mut lines = vec!["write".to_owned()];
        while lines.len() < 2 || !self.dice.chance(5) {
            if let Some(step) = self.write_step() {
                lines.extend(step.iter().map(|line| format!("  {line}")));
            } else if self.catalog.node_types().next().is_none() {
                // No type is left, and nothing can be written.
                lines.push("  add v0: A".to_owned());
                break;
            }
        }
        if self.dice.chance(2) {
            let count = 1 + self.dice.roll(3);
            let shown: Vec<String> = (0..count).filter_map(|n| self.field(n)).collect();
            if !shown.is_empty() {
                lines.push(format!("  show {}", shown.join(", ")));
            }
        }
        lines.push("end".to_owned());
        lines.join("\n")
    }

    /// A read without its `take`.
    fn read(&mut self) -> String {
        let of = self.node_type().unwrap_or_else(|| "A".to_owned());
        let root = self.new_alias(&of, false);
        let mut lines = vec![format!("find {root}: {}", quoted(&of))];
        if self.dice.chance(2) {
            // Something to seek by, mostly.
            let condition = match self.dice.chance(6) {
                true => Some(format!("{root}._id = {}", self.id(&of))),
                false => {
                    let (mut declared, _) = self.declared(&of, false);
                    declared.retain(|(_, property)| property.index.is_some());
                    (!declared.is_empty()).then(|| {
                        let (name, property) = self.dice.pick(&declared);
                        // A float can be equal to an integer.
                        let kind = match property.kind {
                            Kind::Int if self.dice.chance(6) => Kind::Float,
                            Kind::Float if self.dice.chance(2) => {
                                // Mostly one that a node can have.
                                let whole = self.dice.pick(&["1", "3", "3", "2"]);
                                return format!("{root}.{} = {whole}", quoted(&name));
                            }
                            kind => kind,
                        };
                        format!("{root}.{} = {}", quoted(&name), self.value(Some(kind)))
                    })
                }
            };
            if let Some(mut condition) = condition {
                if self.dice.chance(3)
                    && let Some(more) = self.atom()
                {
                    condition += &format!(" and {more}");
                }
                lines.push(format!("where {condition}"));
            }
        }
        for _ in 0..self.dice.roll(4) {
            let joins = self.joins();
            if let Some(source) = self.some(|alias| !alias.is_edge) {
                let mut ways: Vec<(String, &str, String)> = Vec::new();
                for (of, from, to) in joins {
                    if from == source.of {
                        ways.push((of.clone(), "to", to.clone()));
                    }
                    if to == source.of {
                        ways.push((of, "from", from));
                    }
                }
                if !ways.is_empty() {
                    let (of, word, target) = self.dice.pick(&ways);
                    let name = match self.dice.chance(3) {
                        true => String::new(),
                        false => format!("{}: ", self.new_alias(&of, true)),
                    };
                    let alias = self.new_alias(&target, false);
                    lines.push(format!(
                        "follow {} through {name}{} {word} {alias}: {}",
                        source.name,
                        quoted(&of),
                        quoted(&target)
                    ));
                }
            }
            if self.dice.chance(3) {
                lines.extend(
                    self.predicate(2)
                        .map(|predicate| format!("where {predicate}")),
                );
            }
        }
        let distinct = self.dice.chance(4);
        // Few columns have equal rows more often. A property without a kind can hold
        // equal values of two kinds.
        let count = if distinct { 1 } else { 1 + self.dice.roll(3) };
        let mut shown: Vec<String> = Vec::new();
        for n in 0..count {
            let loose = self.some(|_| distinct).filter(|_| self.dice.chance(2));
            let loose = loose.filter(|alias| self.declared(&alias.of, alias.is_edge).1);
            match loose {
                Some(alias) => shown.push(format!("{}.free as c{n}", alias.name)),
                None => shown.extend(self.field(n)),
            }
        }
        if shown.is_empty() {
            shown.push(format!("{root}._id as c"));
        }
        let word = if distinct { "distinct " } else { "" };
        lines.push(format!("show {word}{}", shown.join(", ")));
        lines.join("\n")
    }
}

impl Document<'_> {
    /// A request for `find_nodes`: words of texts that are there, more or less.
    fn find(&mut self) -> Json {
        let words = [
            "a", "b", "U1", "u", "pay-ment", "Pay", "MENT", "é", "É", "old name", "9", "x",
        ];
        let count = self.dice.pick(&[1, 1, 1, 1, 2, 3]);
        let words: Vec<&str> = (0..count).map(|_| self.dice.pick(&words)).collect();
        let text = words.join(self.dice.pick(&[" ", "-", "  ", "."]));
        let mut request = json!({"text": text, "limit": 1 + self.dice.roll(8)});
        if self.dice.chance(3)
            && let Some(of) = self.node_type()
        {
            let names = match self.dice.chance(2) {
                true => json!([]),
                false => json!([self.name_of(&of, false)]),
            };
            request["in"] = json!({of: names});
        }
        if self.dice.chance(3)
            && let Some(nodes) = self.shown().get("nodes")
        {
            request["show"] = nodes.clone();
        }
        if self.dice.chance(40) {
            request["text"] = json!(self.dice.pick(&["", "--", " "]));
        }
        json!({"do": "find", "request": request})
    }

    /// A request for `reach` or `shortest_path`. Most start from a node that is there,
    /// and take steps that the schema allows.
    fn path(&mut self) -> Json {
        let node_types: Vec<String> = self
            .catalog
            .node_types()
            .map(|(name, _)| name.to_owned())
            .collect();
        let mut nodes = self.there.clone();
        nodes.retain(|(of, _)| node_types.contains(of));
        // Mostly one that a path can leave.
        let mut good = nodes.clone();
        good.retain(|(_, id)| self.joined.contains(id));
        if good.is_empty() || self.dice.chance(12) {
            good.clone_from(&nodes);
        }
        let start = (!good.is_empty()).then(|| self.dice.pick(&good));
        // The types that a path can be at, step by step.
        let mut at: Vec<String> = start.iter().map(|(of, _)| of.clone()).collect();
        let mut steps = Vec::new();
        for _ in 0..self.dice.pick(&[1, 1, 1, 2, 2, 3]) {
            let (step, next) = self.hop(&at);
            steps.push(step);
            at = next;
        }
        let mut request = json!({"steps": steps, "max_depth": 1 + self.dice.roll(6)});
        if self.dice.chance(3) {
            let from: Vec<String> = start.iter().map(|(of, _)| of.clone()).collect();
            request["finish"] = self.hop(&from).0;
        }
        if self.dice.chance(2) {
            for step in request["steps"].as_array_mut().into_iter().flatten() {
                self.test(step);
            }
            if let Some(finish) = request.get_mut("finish") {
                self.test(finish);
            }
        }
        if !self.given.is_empty() || self.dice.chance(60) {
            request["params"] = json!(self.given);
        }
        if self.dice.chance(4) {
            let last = steps.len() as u64;
            let mut ends = vec![json!(1 + self.dice.roll(last))];
            let has_finish = request.get("finish").is_some();
            if if has_finish {
                self.dice.chance(2)
            } else {
                self.dice.chance(30)
            } {
                ends.push(json!("finish"));
            }
            request["ends_at"] = Json::Array(ends);
        }
        let place = |document: &mut Self| match good.is_empty() || document.dice.chance(25) {
            true => json!({"id": "9999"}),
            false => json!({"id": document.dice.pick(&good).1}),
        };
        request["start"] = match &start {
            Some((_, id)) if !self.dice.chance(25) => json!({"id": id}),
            _ => place(self),
        };
        if let Some(by_key) = self.by_key().filter(|_| self.dice.chance(12)) {
            request["start"] = by_key;
        }
        if self.dice.chance(3) {
            request["show"] = self.shown();
        }
        if self.dice.chance(2) {
            if self.dice.chance(4) {
                request["include_start"] = json!(true);
            }
            if self.dice.chance(3) {
                request["nearest"] = json!(self.dice.roll(6));
            }
            return json!({"do": "path", "op": "reach", "request": request});
        }
        request["target"] = match self.dice.chance(4) {
            true => request["start"].clone(),
            false => place(self),
        };
        if self.dice.chance(3) {
            request["min_depth"] = json!(1);
        }
        json!({"do": "path", "op": "shortest_path", "request": request})
    }

    /// Gives a step a condition on its edge, mostly.
    fn test(&mut self, step: &mut Json) {
        if self.dice.chance(4) {
            return;
        }
        let of = step["types"][0].as_str().unwrap_or_default().to_owned();
        self.aliases = vec![Alias {
            name: "e".to_owned(),
            of: of.clone(),
            is_edge: true,
            gone: false,
        }];
        // Something that each type of the step has, or else most of these are refused.
        let types: Vec<String> = step["types"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|of| of.as_str().map(str::to_owned))
            .collect();
        let mut shared = NAMES.to_vec();
        shared.extend(LOOSE);
        shared.retain(|name| {
            types.iter().all(|of| {
                let (declared, open) = self.declared(of, true);
                open || declared.iter().any(|(known, _)| known == name)
            })
        });
        let own = match self.dice.roll(6) {
            0 | 1 => None,
            2 | 3 if types.len() > 1 && !shared.is_empty() => {
                let name = quoted(self.dice.pick(&shared));
                let is = self.dice.pick(&["present", "present", "missing"]);
                Some(format!("e.{name} is {is}"))
            }
            _ => (0..5).find_map(|_| self.predicate(1)),
        };
        let condition = own.unwrap_or_else(|| {
            let (name, id) = match self.joined.is_empty() || self.dice.chance(2) {
                true => ("_id", self.id(&of)),
                false => {
                    let node = self.dice.pick(&self.joined);
                    (self.dice.pick(&["_from", "_to"]), format!("\"{node}\""))
                }
            };
            format!("e.{name} {} {id}", self.dice.pick(&["=", "!=", "!="]))
        });
        step["where"] = json!(condition);
    }

    /// A step that can be taken from one of these types, mostly, and the types it can
    /// lead to.
    fn hop(&mut self, at: &[String]) -> (Json, Vec<String>) {
        let joins = self.joins();
        let mut ways: Vec<(String, &str, String)> = Vec::new();
        for (of, from, to) in joins {
            if at.contains(&from) {
                ways.push((of.clone(), "out", to.clone()));
            }
            if at.contains(&to) {
                ways.push((of, "in", from));
            }
        }
        if ways.is_empty() || self.dice.chance(25) {
            let direction = self.dice.pick(&["in", "out"]);
            let of = match self.join() {
                Some((of, ..)) if !self.dice.chance(12) => of,
                _ => self.dice.pick(&EDGES).to_owned(),
            };
            return (json!({"direction": direction, "types": [of]}), Vec::new());
        }
        let (_, direction, _) = self.dice.pick(&ways);
        ways.retain(|(_, way, _)| *way == direction);
        let mut types: Vec<String> = Vec::new();
        // Often all of them, because their edges have to come in one order.
        let all = self.dice.chance(2);
        for (of, ..) in &ways {
            if !types.contains(of) && (all || self.dice.chance(2)) {
                types.push(of.clone());
            }
        }
        if types.is_empty() {
            types.push(self.dice.pick(&ways).0);
        }
        ways.retain(|(of, ..)| types.contains(of));
        let next = ways.into_iter().map(|(_, _, to)| to).collect();
        (json!({"direction": direction, "types": types}), next)
    }

    /// A node by a unique property, whether or not there is one with this value.
    fn by_key(&mut self) -> Option<Json> {
        let of = self.node_type()?;
        let (declared, _) = self.declared(&of, false);
        let (name, property) = declared.into_iter().find(|(_, property)| property.unique)?;
        let value = match property.kind {
            Kind::Int => json!(self.dice.roll(500)),
            Kind::Float => json!({"$float": self.dice.pick(&["0.5", "1", "3"])}),
            Kind::Boolean => json!(self.dice.chance(2)),
            Kind::String => json!(format!("u{}", self.dice.roll(500))),
        };
        Some(json!({"type": of, "key": name, "value": value}))
    }

    /// Mostly a property that the type declares.
    fn name_of(&mut self, of: &str, is_edge: bool) -> String {
        let (declared, _) = self.declared(of, is_edge);
        match declared.is_empty() || self.dice.chance(12) {
            true => self.dice.pick(&NAMES).to_owned(),
            false => self.dice.pick(&declared).0,
        }
    }

    fn shown(&mut self) -> Json {
        let mut shown = json!({});
        if let Some(of) = self.node_type() {
            let name = self.name_of(&of, false);
            shown["nodes"] = json!({of: [name]});
        }
        if let Some((of, ..)) = self.join() {
            let name = self.name_of(&of, true);
            shown["edges"] = json!({of: [name]});
        }
        shown
    }
}

/// One migration step on names that mostly exist.
fn change(dice: &mut Dice) -> Json {
    let node = |dice: &mut Dice| dice.pick(&NODES);
    let edge = |dice: &mut Dice| dice.pick(&EDGES);
    let name = |dice: &mut Dice| dice.pick(&["k", "n", "f", "on", "odd name", "free"]);
    let on = |dice: &mut Dice| match dice.roll(3) {
        0 => json!({"relationship": edge(dice)}),
        _ => json!({"node": node(dice)}),
    };
    let kind = |dice: &mut Dice| dice.pick(&["int", "int", "string", "float", "boolean"]);
    let open = |dice: &mut Dice| dice.pick(&["allow", "reject"]);
    let mut step = match dice.roll(18) {
        0 => json!({"op": "create_node_type", "type": node(dice), "undeclared": open(dice)}),
        1 => json!({"op": "create_relationship_type", "type": edge(dice),
                    "endpoints": [{"from": node(dice), "to": node(dice)}]}),
        2 => json!({"op": "add_endpoint", "type": edge(dice), "from": node(dice),
                    "to": node(dice)}),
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
                          "unique": dice.chance(2)}),
        14 => json!({"op": "drop_index", "on": {"node": node(dice)}, "name": name(dice)}),
        15 if dice.chance(2) => {
            json!({"op": "rename_relationship_type", "from": edge(dice), "to": edge(dice)})
        }
        15 => json!({"op": "rename_node_type", "from": node(dice), "to": node(dice)}),
        16 => json!({"op": "drop_relationship_type", "type": edge(dice)}),
        _ => json!({"op": "drop_node_type", "type": node(dice)}),
    };
    if dice.roll(3) > 0 {
        step["accept_data_loss"] = json!(true);
    }
    step
}

/// Declares a property that objects may have already without a declaration.
fn adopt(dice: &mut Dice, catalog: &Catalog) -> Option<Json> {
    let nodes = catalog.node_types().filter(|(_, of)| of.allows_undeclared);
    let nodes = nodes.map(|(name, _)| json!({"node": name}));
    let edges = catalog.relationship_types();
    let edges = edges.filter(|(_, of)| of.allows_undeclared);
    let edges = edges.map(|(name, _)| json!({"relationship": name}));
    let open: Vec<Json> = nodes.chain(edges).collect();
    (!open.is_empty()).then(|| {
        json!({"op": "add_property", "on": dice.pick(&open), "name": "free",
               "kind": dice.pick(&["int", "string", "float"]), "optional": true})
    })
}

/// The steps of a migration. Most fit the schema, one after the other.
fn migration(dice: &mut Dice, catalog: &Catalog) -> Vec<Json> {
    let mut planned = catalog.clone();
    let mut steps = Vec::new();
    for _ in 0..1 + dice.roll(4) {
        // Now and then, whatever comes.
        let tries = if dice.chance(10) { 0 } else { 12 };
        let fits = (0..tries).find_map(|_| {
            let aimed = dice.chance(6).then(|| adopt(dice, &planned)).flatten();
            let step = aimed.unwrap_or_else(|| change(dice));
            let mut file = json!({"format": 1, "number": 1, "name": "m",
                                  "expected_epoch": 1, "steps": [step]});
            file["checksum"] = json!(migration_checksum(&file));
            let parsed = Migration::parse(&file.to_string()).ok()?;
            let mut after = planned.clone();
            after.apply(&parsed.steps[0].change).ok()?;
            planned = after;
            Some(step)
        });
        steps.push(fits.unwrap_or_else(|| change(dice)));
    }
    steps
}

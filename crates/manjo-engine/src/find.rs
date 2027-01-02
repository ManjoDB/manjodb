//! `find_nodes` (RFC-0009): nodes by a part of a text, best first.
//!
//! It reads every node. Most lines match in no way, and that shows at once: all kinds
//! of match need each word of the text somewhere in the line.

use std::collections::BTreeMap;

use manjo_core::{Catalog, CatalogId, Kind, NodeId, Value, value_to_json};
use manjo_graph::layout::{NodeRecord, PropertyKey};
use manjo_mql::Code as Mql;
use serde_json::{Map, Value as Json, json};

use crate::bounds::{Going, Within, cancelled};
use crate::database::Database;
use crate::error::{Error, Result};
use crate::path_request::{Parser, invalid, list, number, object, unknown};
use crate::paths::shown as shown_of;
use crate::snapshot::declared;

const TEXT_BYTES: usize = 256;
const MOST: u64 = 50;
/// Properties of one type to search.
const NAMES: usize = 64;
/// Characters of a line that an answer shows.
const SHOWN: usize = 200;

/// How a line matches, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    Exact,
    SameWords,
    Start,
    Words,
    Part,
}

impl Match {
    fn name(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::SameWords => "same_words",
            Self::Start => "start",
            Self::Words => "words",
            Self::Part => "part",
        }
    }
}

/// The runs of letters and digits in a text that is in lower case.
fn words(lower: &str) -> impl Iterator<Item = &str> {
    let runs = lower.split(|c: char| !c.is_alphanumeric());
    runs.filter(|run| !run.is_empty())
}

/// What to look for.
struct Wanted<'r> {
    text: &'r str,
    /// Its words, in order.
    words: Vec<String>,
    /// The same, each once, and how many nodes have it so far.
    counts: BTreeMap<String, u64>,
}

impl Wanted<'_> {
    /// How a line matches. `lower` is the line in lower case.
    fn find(&self, line: &str, lower: &str) -> Option<Match> {
        if !self.words.iter().all(|word| lower.contains(word.as_str())) {
            return None;
        }
        if line == self.text {
            return Some(Match::Exact);
        }
        let have: Vec<&str> = words(lower).collect();
        let last = self.words.len() - 1;
        let begins = have.len() > last
            && have[..last]
                .iter()
                .zip(&self.words)
                .all(|(have, want)| have == want)
            && have[last].starts_with(self.words[last].as_str());
        if begins {
            let same = have.len() == self.words.len() && have[last] == self.words[last];
            return Some(if same { Match::SameWords } else { Match::Start });
        }
        let whole = self.words.iter().all(|word| have.contains(&word.as_str()));
        Some(if whole { Match::Words } else { Match::Part })
    }
}

/// A node that matches, with its best line.
struct Candidate {
    order: (Match, usize, NodeId),
    property: String,
    line: String,
    record: NodeRecord,
}

/// The properties to search, by type. `None` stands for all of its texts.
type Places = BTreeMap<CatalogId, Option<Vec<String>>>;

impl Database {
    /// Finds nodes by a text that one of their properties holds: a part of a name, an
    /// old name, or a word of a description. Takes and gives the JSON of RFC-0009.
    ///
    /// # Errors
    ///
    /// Any error of RFC-0009 §5, `storage_failed`, or `corrupt`. There is never a
    /// partial result.
    pub fn find_nodes(&self, request: &Json) -> Result<Json> {
        self.freely().find_nodes(request)
    }
}

impl Within<'_> {
    /// As [`Database::find_nodes`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`.
    pub fn find_nodes(&self, request: &Json) -> Result<Json> {
        self.find(request).map_err(Error::of_read)
    }

    fn find(&self, request: &Json) -> Result<Json> {
        let watch = self.watch(self.db.options.read_time);
        let snapshot = self.db.graph.read()?;
        let catalog = snapshot.catalog();
        let fields = object(request, "the request", &["text", "in", "limit", "show"])?;
        let text = fields
            .get("text")
            .and_then(Json::as_str)
            .unwrap_or_default();
        let words: Vec<String> = words(&text.to_lowercase()).map(str::to_owned).collect();
        if text.len() > TEXT_BYTES || words.is_empty() {
            let message = "`text` is 1 to 256 bytes, with at least one letter or digit";
            return Err(invalid(message));
        }
        let limit = number(fields, "limit", 1, MOST)?.unwrap_or(10) as usize;
        let places = fields
            .get("in")
            .map(|json| places(json, catalog))
            .transpose()?;
        // As for the nodes of a path.
        let parser = Parser {
            snapshot: &snapshot,
        };
        let show = fields.get("show");
        let show = show.map(|types| parser.show(Some(&json!({"nodes": types}))));
        let show = show.transpose()?.map(|(nodes, _)| nodes);
        let mut wanted = Wanted {
            text,
            counts: words.iter().map(|word| (word.clone(), 0)).collect(),
            words,
        };

        let names = names(catalog);
        let mut best: Vec<Candidate> = Vec::new();
        let (mut total, mut examined) = (0_u64, 0_u64);
        for (read, node) in snapshot.nodes()?.enumerate() {
            if read % 256 == 0 {
                match watch.look() {
                    Going::On => {}
                    Going::Late => {
                        let message = "the search takes too long; name fewer types in `in`";
                        return Err(Error::mql(Mql::DeadlineExceeded, message));
                    }
                    Going::Stopped => return Err(cancelled()),
                }
            }
            let (id, record) = node?;
            let searched = match &places {
                None => None,
                Some(places) => match places.get(&record.type_id) {
                    None => continue,
                    Some(searched) => searched.as_ref(),
                },
            };
            examined += 1;
            if let Some(found) = best_line(&record, &names, searched, &mut wanted) {
                total += 1;
                let (property, line) = (found.2.to_owned(), found.3.to_owned());
                let order = (found.0, found.1, id);
                best.push(Candidate {
                    order,
                    property,
                    line,
                    record,
                });
                // Most of a long list is never shown.
                if best.len() >= 4 * MOST as usize {
                    best.sort_unstable_by_key(|candidate| candidate.order);
                    best.truncate(limit);
                }
            }
        }
        best.sort_unstable_by_key(|candidate| candidate.order);
        best.truncate(limit);

        let shown = best.iter().map(|candidate| {
            let record = &candidate.record;
            let all = declared(catalog, record.type_id).into_iter().flatten();
            let keys =
                all.filter(|(_, property)| property.unique)
                    .filter_map(|(name, property)| {
                        let value = record.properties.get(&PropertyKey::Declared(property.id))?;
                        Some((name.clone(), value_to_json(value)))
                    });
            let mut found = json!({
                "node": candidate.order.2.to_string(),
                "type": catalog.node_type_name(record.type_id),
                "match": candidate.order.0.name(),
                "property": candidate.property,
                "text": candidate.line.chars().take(SHOWN).collect::<String>(),
                "keys": keys.collect::<Map<_, _>>(),
            });
            if let Some(show) = &show {
                found["properties"] = shown_of(catalog, show, record.type_id, &record.properties);
            }
            found
        });
        let shown: Vec<Json> = shown.collect();
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        Ok(json!({
            "candidates": shown,
            "total": total,
            "has_more": total > limit as u64,
            "words": if total == 0 { json!(wanted.counts) } else { Json::Null },
            "meta": {
                "commit_seq": number(snapshot.commit_seq()?),
                "catalog_epoch": number(snapshot.epoch()),
                "examined_nodes": number(examined),
            },
        }))
    }
}

/// The name of every declared property of a node type.
fn names(catalog: &Catalog) -> BTreeMap<CatalogId, &str> {
    let types = catalog.node_types();
    let all = types.flat_map(|(_, of)| of.properties.iter());
    all.map(|(name, property)| (property.id, name.as_str()))
        .collect()
}

/// The best line of a node: how it matches, its length, its property, and itself. Of
/// equal ones, the first by the name of the property and then by its place.
fn best_line<'n>(
    record: &'n NodeRecord,
    names: &BTreeMap<CatalogId, &'n str>,
    searched: Option<&Vec<String>>,
    wanted: &mut Wanted<'_>,
) -> Option<(Match, usize, &'n str, &'n str)> {
    let mut best: Option<(Match, usize, &str, &str)> = None;
    let mut missing: Vec<bool> = vec![true; wanted.counts.len()];
    for (key, value) in &record.properties {
        let name = match key {
            PropertyKey::Declared(id) => *names.get(id)?,
            PropertyKey::Undeclared(name) => name.as_str(),
        };
        let Value::String(value) = value else {
            continue;
        };
        if searched.is_some_and(|searched| !searched.iter().any(|known| known == name)) {
            continue;
        }
        for line in value.lines() {
            let lower = line.to_lowercase();
            for ((word, count), missing) in wanted.counts.iter_mut().zip(&mut missing) {
                if *missing && lower.contains(word.as_str()) {
                    *missing = false;
                    *count += 1;
                }
            }
            if let Some(found) = wanted.find(line, &lower) {
                let length = line.chars().count();
                // Within one property the earlier line stays.
                let order = |(found, length, name, _): &(Match, usize, &str, &str)| {
                    (*found, *length, (*name).to_owned())
                };
                let new = (found, length, name, line);
                if best.as_ref().is_none_or(|best| order(&new) < order(best)) {
                    best = Some(new);
                }
            }
        }
    }
    best
}

fn places(json: &Json, catalog: &Catalog) -> Result<Places> {
    let types = json.as_object().filter(|types| !types.is_empty());
    let types = types.ok_or_else(|| invalid("`in` is an object that names node types"))?;
    let mut places = Places::new();
    for (type_name, names) in types {
        let node_type = catalog.node_type(type_name).ok_or_else(|| {
            unknown(
                "node type",
                type_name,
                catalog.node_types().map(|(name, _)| name),
            )
        })?;
        if names.as_array().is_some_and(Vec::is_empty) {
            places.insert(node_type.id, None);
            continue;
        }
        let mut searched: Vec<String> = Vec::new();
        for name in list(Some(names), type_name, NAMES)? {
            let name = name.as_str();
            let name = name.ok_or_else(|| invalid("`in` holds property names"))?;
            let property = node_type.properties.get(name);
            if property.is_some_and(|property| property.kind != Kind::String) {
                let message = format!("`{type_name}.{name}` is not a text");
                return Err(Error::mql(Mql::TypeMismatch, message));
            }
            let may_be =
                node_type.allows_undeclared && !name.is_empty() && !name.starts_with(['_', '$']);
            if property.is_none() && !may_be {
                let texts = node_type.properties.iter();
                let texts = texts.filter(|(_, property)| property.kind == Kind::String);
                let texts: Vec<&str> = texts.map(|(name, _)| name.as_str()).collect();
                let message = format!(
                    "`{type_name}` has no property `{name}`. Its texts are {}",
                    texts.join(", ")
                );
                return Err(Error::mql(Mql::UnknownProperty, message));
            }
            if searched.iter().any(|known| known == name) {
                return Err(invalid(format!("`in` has `{type_name}.{name}` twice")));
            }
            searched.push(name.to_owned());
        }
        places.insert(node_type.id, Some(searched));
    }
    Ok(places)
}

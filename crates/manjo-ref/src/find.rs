//! Finding nodes by a part of a text (RFC-0009). Written to be read next to the RFC:
//! each line is compared with each kind of match, in order.

use std::collections::{BTreeMap, BTreeSet};

use manjo_core::{CatalogId, Kind, NodeId, Value, value_to_json};
use manjo_mql::{Code, Span};
use serde_json::{Map, Value as Json, json};

use crate::database::Database;
use crate::page::Limits;
use crate::paths::{PathError, fail, invalid, known, list, object, whole};

type Result<T> = std::result::Result<T, PathError>;

const TEXT_BYTES: usize = 256;
const MOST: u64 = 50;
/// How much of a line an answer shows.
const SHOWN: usize = 200;

const KINDS: [&str; 5] = ["exact", "same_words", "start", "words", "part"];

fn words(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric());
    words
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The place in [`KINDS`] of the best way in which a line matches.
fn kind(line: &str, text: &str) -> Option<usize> {
    let (have, want) = (words(line), words(text));
    let lower = line.to_lowercase();
    let starts = || {
        let (last, before) = want.split_last()?;
        let next = have.strip_prefix(before)?.first()?;
        Some(next.starts_with(last.as_str()))
    };
    let kinds = [
        line == text,
        have == want,
        starts() == Some(true),
        want.iter().all(|word| have.contains(word)),
        want.iter().all(|word| lower.contains(word.as_str())),
    ];
    kinds.iter().position(|matches| *matches)
}

impl Database {
    /// Finds nodes by a text that one of their properties holds. Takes and gives the
    /// JSON of RFC-0009.
    ///
    /// # Errors
    ///
    /// Any error of RFC-0009 §5.
    pub fn find_nodes(&self, request: &Json, limits: Limits) -> Result<Json> {
        let fields = object(request, "the request")?;
        known(fields, &["text", "in", "limit", "show"])?;
        let text = fields.get("text").and_then(Json::as_str);
        let text = text.filter(|text| text.len() <= TEXT_BYTES && !words(text).is_empty());
        let text = text.ok_or_else(|| {
            invalid("`text` is 1 to 256 bytes, with at least one letter or digit")
        })?;
        let limit = whole(fields, "limit", 1, MOST)?.unwrap_or(10) as usize;
        let places = fields.get("in").map(|json| self.places(json)).transpose()?;
        let show = match fields.get("show") {
            None => None,
            // As for the nodes of a path.
            Some(types) => Some(self.show(Some(&json!({"nodes": types})))?.nodes),
        };

        let mut candidates: Vec<(usize, usize, NodeId, &str, &str)> = Vec::new();
        let mut counts: BTreeMap<String, u64> =
            words(text).into_iter().map(|word| (word, 0)).collect();
        let mut examined = 0_u64;
        for (id, node) in &self.data.nodes {
            limits.in_time(Span::default())?;
            let named = match &places {
                None => None,
                Some(places) => match places.get(&node.type_id) {
                    None => continue,
                    Some(names) => names.as_ref(),
                },
            };
            examined += 1;
            let mut lines: Vec<(&str, &str)> = Vec::new();
            for (name, value) in &node.properties {
                let searched = named.is_none_or(|names| names.contains(name));
                if let Value::String(value) = value
                    && searched
                {
                    lines.extend(value.lines().map(|line| (name.as_str(), line)));
                }
            }
            for (word, count) in &mut counts {
                let holds = |(_, line): &(&str, &str)| line.to_lowercase().contains(word.as_str());
                *count += u64::from(lines.iter().any(holds));
            }
            let matches = lines.into_iter().filter_map(|(name, line)| {
                Some((kind(line, text)?, line.chars().count(), *id, name, line))
            });
            // The first of equals, in the order of names and then of lines.
            candidates.extend(matches.min_by_key(|(kind, length, ..)| (*kind, *length)));
        }
        candidates.sort_by_key(|(kind, length, id, ..)| (*kind, *length, *id));

        let total = candidates.len();
        let shown = candidates
            .iter()
            .take(limit)
            .map(|(kind, _, id, name, line)| {
                let node = &self.data.nodes[id];
                let node_type = self
                    .catalog
                    .node_type_name(node.type_id)
                    .unwrap_or_default();
                let declared = self
                    .catalog
                    .node_type(node_type)
                    .map(|found| &found.properties);
                let unique = declared
                    .into_iter()
                    .flatten()
                    .filter(|(_, property)| property.unique);
                let keys: Map<String, Json> = unique
                    .filter_map(|(name, _)| {
                        let value = node.properties.get(name)?;
                        Some((name.clone(), value_to_json(value)))
                    })
                    .collect();
                let mut candidate = json!({
                    "node": id.to_string(),
                    "type": node_type,
                    "match": KINDS[*kind],
                    "property": name,
                    "text": line.chars().take(SHOWN).collect::<String>(),
                    "keys": keys,
                });
                if let Some(show) = &show {
                    let names = show.get(&node.type_id).into_iter().flatten();
                    let shown = names.map(|name| {
                        let value = node.properties.get(name);
                        (name.clone(), value.map_or(Json::Null, value_to_json))
                    });
                    candidate["properties"] = Json::Object(shown.collect());
                }
                candidate
            });
        let shown: Vec<Json> = shown.collect();
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        Ok(json!({
            "candidates": shown,
            "total": total,
            "has_more": total > limit,
            "words": if total == 0 { json!(counts) } else { Json::Null },
            "meta": {
                "commit_seq": number(self.commit_seq),
                "catalog_epoch": number(self.epoch),
                "examined_nodes": number(examined),
            },
        }))
    }

    /// The properties to search, by type. `None` stands for all of its texts.
    fn places(&self, json: &Json) -> Result<BTreeMap<CatalogId, Option<BTreeSet<String>>>> {
        let types = object(json, "`in`")?;
        if types.is_empty() {
            return Err(invalid("`in` names at least one node type"));
        }
        let mut places = BTreeMap::new();
        for (type_name, names) in types {
            let node_type = self.catalog.node_type(type_name).ok_or_else(|| {
                let message = format!("the schema has no node type `{type_name}`");
                fail(Code::UnknownType, message)
            })?;
            if names.as_array().is_some_and(Vec::is_empty) {
                places.insert(node_type.id, None);
                continue;
            }
            let mut searched = BTreeSet::new();
            for name in list(Some(names), type_name, 64)? {
                let name = name.as_str();
                let name = name.ok_or_else(|| invalid("`in` holds property names"))?;
                let may_be = node_type.allows_undeclared
                    && !name.is_empty()
                    && !name.starts_with(['_', '$']);
                match node_type.properties.get(name) {
                    Some(property) if property.kind != Kind::String => {
                        let message = format!("`{type_name}.{name}` is not a text");
                        return Err(fail(Code::TypeMismatch, message));
                    }
                    None if !may_be => {
                        let message = format!("`{type_name}` has no property `{name}`");
                        return Err(fail(Code::UnknownProperty, message));
                    }
                    _ => {}
                }
                if !searched.insert(name.to_owned()) {
                    return Err(invalid(format!("`in` has `{type_name}.{name}` twice")));
                }
            }
            places.insert(node_type.id, Some(searched));
        }
        Ok(places)
    }
}

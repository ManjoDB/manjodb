//! What each tool does. Knows nothing of the protocol, so that tests can call it.

use std::collections::BTreeMap;

use manjo_core::{Property, value_from_json};
use manjo_engine::{Catalog, Error, Operator, Parameters, StoppedBy};
use manjo_mql::position;
use serde_json::{Map, Value as Json, json};

use crate::reader::Reader;

/// How large an answer may be. An agent has to read all of it, so this is far less
/// than a program gets.
const OUTPUT_BYTES: usize = 60_000;
/// Results of `reach`, if the agent does not say, and at most.
const RESULTS: u64 = 100;
const MOST_RESULTS: u64 = 1000;
/// Up to this many results are counted by type too.
const COUNTED_BY_TYPE: u64 = 10_000;

/// The tools on one database.
#[derive(Debug)]
pub struct Tools {
    reader: Reader,
    guide: Option<String>,
}

type Answer = Result<Json, Json>;

fn refused(name: &str, message: impl Into<String>) -> Json {
    json!({"name": name, "message": message.into()})
}

fn failed(error: Error) -> Json {
    let mut body = refused(error.code.name(), error.message);
    if let Some(cursor) = error.cursor {
        body["cursor"] = json!(cursor);
        body["hint"] = json!(
            "This does not say that there is nothing. Go on with the cursor, or narrow the query."
        );
    }
    body
}

/// The arguments, if the tool knows all of them.
fn arguments<'j>(given: &'j Json, names: &[&str]) -> Result<&'j Map<String, Json>, Json> {
    let invalid = |message: String| refused("invalid_request", message);
    let fields = given.as_object();
    let fields = fields.ok_or_else(|| invalid("the arguments are an object".to_owned()))?;
    match fields.keys().find(|name| !names.contains(&name.as_str())) {
        Some(name) => {
            let names = names.join("`, `");
            Err(invalid(format!(
                "there is no argument `{name}`. There are `{names}`"
            )))
        }
        None => Ok(fields),
    }
}

impl Tools {
    /// `guide` is what the owner wrote about the data. `describe_schema` returns it.
    pub fn new(reader: Reader, guide: Option<String>) -> Self {
        Self { reader, guide }
    }

    /// Calls a tool. `None` if there is none with this name. An error is meant to be
    /// read by the agent.
    pub fn call(&self, name: &str, given: &Json) -> Option<Answer> {
        Some(match name {
            "describe_schema" => self.describe_schema(given),
            "find_nodes" => self.find_nodes(given),
            "run_read_query" => self.run_read_query(given),
            "reach" => self.reach(given),
            "shortest_path" => self.shortest_path(given),
            _ => return None,
        })
    }

    fn describe_schema(&self, given: &Json) -> Answer {
        arguments(given, &[])?;
        let catalog = self.reader.catalog().map_err(failed)?;
        let mut node_types = Map::new();
        for (name, of) in catalog.node_types() {
            let mut described = json!({
                "nodes": self.reader.count(name).map_err(failed)?,
                "properties": properties(of.properties.iter()),
            });
            if of.allows_undeclared {
                described["other_properties"] = json!("allowed");
            }
            node_types.insert(name.to_owned(), described);
        }
        let mut relationship_types = Map::new();
        for (name, of) in catalog.relationship_types() {
            let node = |id| catalog.node_type_name(id).unwrap_or("?");
            let joins = of.endpoints();
            let joins = joins.map(|(from, to)| format!("{} -> {}", node(from), node(to)));
            let mut described = json!({
                "joins": joins.collect::<Vec<_>>(),
                "properties": properties(of.properties.iter()),
            });
            if of.allows_undeclared {
                described["other_properties"] = json!("allowed");
            }
            relationship_types.insert(name.to_owned(), described);
        }
        let mut body = json!({"node_types": node_types, "relationship_types": relationship_types});
        if let Some(guide) = &self.guide {
            body["guide"] = json!(guide);
        }
        Ok(body)
    }

    fn find_nodes(&self, given: &Json) -> Answer {
        let mut body = self.reader.find_nodes(given).map_err(failed)?;
        let fields = body.as_object_mut().expect("the engine returns an object");
        fields.remove("meta");
        let total = fields["total"].as_u64().unwrap_or(0);
        if fields["words"].is_null() {
            fields.remove("words");
            if fields["has_more"] == true {
                let message = format!(
                    "{total} nodes match. Add a word, or name the type in `in`, to get fewer."
                );
                fields.insert("hint".to_owned(), json!(message));
            }
        } else {
            let message = "No text has all of these words. `words` says how many nodes have each \
                           one, so leave out what is rare or absent.";
            fields.insert("hint".to_owned(), json!(message));
        }
        Ok(body)
    }

    fn run_read_query(&self, given: &Json) -> Answer {
        let fields = arguments(given, &["mql", "params"])?;
        let mql = fields.get("mql").and_then(Json::as_str);
        let mql = mql.ok_or_else(|| refused("invalid_request", "`mql` is the text of a query"))?;
        let parameters = parameters(fields.get("params"))?;
        let page = self.reader.query(mql, &parameters);
        let page = page.map_err(|error| in_query(error, mql))?;
        let rows = page.rows_json();
        let bytes: usize = rows.iter().map(|row| row.to_string().len()).sum();
        if bytes > OUTPUT_BYTES {
            let fit = rows.len() * OUTPUT_BYTES / bytes;
            let message = format!(
                "the {} rows are too long to read at once; use `take {}` and the cursor, or \
                 show fewer properties",
                rows.len(),
                fit.max(1)
            );
            return Err(refused("budget_exceeded", message));
        }
        let mut body = json!({"rows": rows, "has_more": page.has_more});
        if let Some(cursor) = page.cursor {
            body["cursor"] = json!(cursor);
            let early = match page.stopped_by {
                Some(StoppedBy::ExaminedEdges) => {
                    Some(format!("after {} edges", page.examined_edges))
                }
                Some(StoppedBy::Time) => Some("when its time was over".to_owned()),
                Some(StoppedBy::Take) | None => None,
            };
            if let Some(early) = early {
                body["hint"] = json!(format!(
                    "These are not all rows. The search stopped {early}. Go on with the cursor."
                ));
            }
        } else if page.has_more {
            let message = "There are more rows, and `distinct` has no next page. Use a larger \
                           `take`, at most 1000, or a narrower query.";
            body["hint"] = json!(message);
        }
        // After a cursor, an empty page is the end of the rows before it.
        let goes_on = mql.split_whitespace().any(|word| word == "after");
        if !goes_on
            && rows_are_missing(&body)
            && let Some(why) = self.why_empty(mql, &parameters)
        {
            body["why_empty"] = json!(why);
        }
        Ok(body)
    }

    /// Says which clause left nothing over. An agent would otherwise take an empty
    /// answer to a wrong question for a fact.
    fn why_empty(&self, mql: &str, parameters: &Parameters) -> Option<String> {
        let profile = self.reader.profile(mql, parameters).ok()??;
        let operators = &profile.explanation.operators;
        let counted = |operator: &Operator| {
            let counted = operator.counted?;
            Some((counted.rows_in, counted.rows_out?))
        };
        let last = operators
            .iter()
            .find(|operator| matches!(counted(operator), Some((_, 0))))?;
        let line = last.line;
        let detail = &last.detail;
        let before = counted(last)?.0.unwrap_or(0);
        Some(match last.name {
            "Filter" => {
                format!("Line {line}: none of the {before} rows before it passes `{detail}`.")
            }
            "Expand" => {
                let mut text = format!(
                    "Line {line}: none of the {before} rows before it has such an edge: `{detail}`."
                );
                if let Some(found) = self.other_way(mql, parameters, line) {
                    let words = format!(
                        " In the other direction there are {found}. Check `to` and `from`: `to` \
                         goes the way the edge points."
                    );
                    text += &words;
                }
                text
            }
            _ => format!("Line {line}: there is no node for `{detail}`."),
        })
    }

    /// How many edges the `follow` on a line meets in the other direction, if there are
    /// any and the schema allows them.
    fn other_way(&self, mql: &str, parameters: &Parameters, line: usize) -> Option<u64> {
        let mut lines: Vec<String> = mql.lines().map(str::to_owned).collect();
        let clause = lines.get_mut(line - 1)?;
        let (to, from) = (clause.rfind(" to "), clause.rfind(" from "));
        let (at, old, new) = match (to, from) {
            (Some(to), from) if from.is_none_or(|from| to > from) => (to, " to ", " from "),
            (_, Some(from)) => (from, " from ", " to "),
            _ => return None,
        };
        clause.replace_range(at..at + old.len(), new);
        let profile = self.reader.profile(&lines.join("\n"), parameters).ok()??;
        let mut same = profile.explanation.operators.iter();
        let same = same.find(|operator| operator.name == "Expand" && operator.line == line)?;
        same.counted?.rows_out.filter(|found| *found > 0)
    }

    fn reach(&self, given: &Json) -> Answer {
        let names = [
            "start",
            "steps",
            "finish",
            "ends_at",
            "max_depth",
            "limit",
            "with_paths",
            "show",
            "params",
        ];
        let fields = arguments(given, &names)?;
        let limit = match fields.get("limit") {
            None => RESULTS,
            Some(limit) => {
                let limit = limit.as_u64().filter(|n| (1..=MOST_RESULTS).contains(n));
                let message = format!("`limit` is a whole number from 1 to {MOST_RESULTS}");
                limit.ok_or_else(|| refused("invalid_request", message))?
            }
        };
        let with_paths = match fields.get("with_paths") {
            None | Some(Json::Bool(false)) => false,
            Some(Json::Bool(true)) => true,
            Some(_) => return Err(refused("invalid_request", "`with_paths` is true or false")),
        };
        let mut request = given.clone();
        for own in ["limit", "with_paths"] {
            request.as_object_mut().map(|request| request.remove(own));
        }
        self.show_keys(&mut request)?;
        without_signs(&mut request);
        let nearest = |request: &Json, most: u64| {
            let mut request = request.clone();
            request["nearest"] = json!(most);
            self.reader.reach(&request)
        };
        let mut body = nearest(&request, limit).map_err(failed)?;
        let mut total = body["total"].as_u64().unwrap_or_default();
        // The type of each result has to be read, so that is done up to here only. If
        // it is too much to read at once, the number at each depth has to do.
        if (limit + 1..=COUNTED_BY_TYPE).contains(&total)
            && let Ok(all) = nearest(&request, COUNTED_BY_TYPE)
        {
            total = all["total"].as_u64().unwrap_or_default();
            body = all;
        }

        let steps = given["steps"].as_array().map_or(0, Vec::len);
        let one_position = steps == 1 && given.get("finish").is_none();
        let all = body["results"].as_array().cloned().unwrap_or_default();
        let mut results: Vec<Json> = Vec::new();
        let mut bytes = 0;
        for found in all.iter().take(limit as usize) {
            let id = found["node"].as_str().unwrap_or_default();
            let object = &body["objects"]["nodes"][id];
            let mut result = json!({
                "node": id,
                "type": object["type"],
                "properties": object["properties"],
                "depth": found["depth"],
            });
            if !one_position {
                result["position"] = found["position"].clone();
            }
            if with_paths {
                result["path"] = readable(&found["path"], &body["objects"]);
            }
            bytes += result.to_string().len();
            if bytes > OUTPUT_BYTES {
                break;
            }
            results.push(result);
        }
        let mut by_type: BTreeMap<&str, u64> = BTreeMap::new();
        for found in &all {
            let id = found["node"].as_str().unwrap_or_default();
            let of = body["objects"]["nodes"][id]["type"].as_str();
            *by_type.entry(of.unwrap_or_default()).or_default() += 1;
        }
        let shown = results.len() as u64;
        let mut answer = json!({
            "results": results,
            "total": total,
            "truncated": shown < total,
            "complete": body["complete"],
        });
        if all.len() as u64 == total {
            answer["total_by_type"] = json!(by_type);
        } else {
            answer["total_by_depth"] = body["total_by_depth"].clone();
        }
        if shown < total {
            let more = match bytes > OUTPUT_BYTES {
                true if with_paths => "Leave out the paths to see more, or narrow the request.",
                true => "More would be too long to read at once, so narrow the request.",
                false if limit < MOST_RESULTS => "Raise `limit` to see more.",
                false => "No more can be shown at once, so narrow the request.",
            };
            let message =
                format!("The {shown} nearest of {total} are shown. The totals are exact. {more}");
            answer["hint"] = json!(message);
        } else if total == 0 {
            let without = without_conditions(&request)
                .and_then(|request| nearest(&request, 0).ok()?["total"].as_u64());
            answer["hint"] = json!(match without {
                Some(found) if found > 0 => format!(
                    "Nothing is reached under the conditions. Without them there are {found} \
                     results, so check the values in `where`."
                ),
                _ => "Nothing is reached. Check the direction: `out` goes the way an edge \
                      points, and `in` against it."
                    .to_owned(),
            });
        }
        Ok(answer)
    }

    fn shortest_path(&self, given: &Json) -> Answer {
        let mut request = given.clone();
        self.show_keys(&mut request)?;
        without_signs(&mut request);
        let body = self.reader.shortest_path(&request).map_err(failed)?;
        let mut answer = json!({
            "outcome": body["outcome"],
            "path": match body["path"].is_null() {
                true => Json::Null,
                false => readable(&body["path"], &body["objects"]),
            },
        });
        if let Some(complete) = body.get("complete") {
            answer["complete"] = complete.clone();
        }
        if body["path"].is_null()
            && let Some(request) = without_conditions(&request)
            && let Ok(body) = self.reader.shortest_path(&request)
            && let Some(edges) = body["path"]["edges"].as_array()
        {
            let message = format!(
                "No way passes the conditions. Without them there is one of {} hops.",
                edges.len()
            );
            answer["hint"] = json!(message);
        }
        if answer.to_string().len() > OUTPUT_BYTES {
            let message = "the path is too long to read at once; show fewer properties";
            return Err(refused("budget_exceeded", message));
        }
        Ok(answer)
    }

    /// Asks for the unique properties of all nodes, unless the agent said what to show.
    /// A list of numbers would only cost it another question.
    fn show_keys(&self, request: &mut Json) -> Result<(), Json> {
        let Some(fields) = request.as_object_mut() else {
            return Err(refused("invalid_request", "the arguments are an object"));
        };
        if !fields.contains_key("show") {
            let catalog = self.reader.catalog().map_err(failed)?;
            fields.insert("show".to_owned(), keys(&catalog));
        }
        Ok(())
    }
}

/// An agent copies the name of a parameter out of the condition, with its sign.
fn without_signs(request: &mut Json) {
    if let Some(given) = request.get_mut("params").and_then(Json::as_object_mut) {
        let all = std::mem::take(given).into_iter();
        given.extend(all.map(|(name, value)| (name.trim_start_matches('$').to_owned(), value)));
    }
}

/// The same path request with no condition on an edge, if it has one.
fn without_conditions(request: &Json) -> Option<Json> {
    let mut plain = request.clone();
    let mut had = false;
    let steps = plain["steps"].as_array_mut()?;
    for step in steps {
        had |= step.as_object_mut()?.remove("where").is_some();
    }
    if let Some(finish) = plain.get_mut("finish") {
        had |= finish.as_object_mut()?.remove("where").is_some();
    }
    plain.as_object_mut()?.remove("params");
    had.then_some(plain)
}

fn rows_are_missing(body: &Json) -> bool {
    body["rows"].as_array().is_some_and(Vec::is_empty)
}

/// The unique properties of each node type that has some, as `show` wants them.
fn keys(catalog: &Catalog) -> Json {
    let types = catalog.node_types().filter_map(|(name, of)| {
        let unique = of.properties.iter().filter(|(_, property)| property.unique);
        let unique: Vec<&String> = unique.map(|(name, _)| name).collect();
        (!unique.is_empty()).then(|| (name.to_owned(), json!(unique)))
    });
    json!({"nodes": types.collect::<Map<_, _>>()})
}

/// `string, unique` for each property.
fn properties<'c>(all: impl Iterator<Item = (&'c String, &'c Property)>) -> Json {
    let all = all.map(|(name, property)| {
        let mut words = vec![property.kind.name()];
        if property.unique {
            words.push("unique");
        } else if property.index.is_some() {
            words.push("indexed");
        }
        if property.optional {
            words.push("can be missing");
        }
        (name.clone(), json!(words.join(", ")))
    });
    Json::Object(all.collect())
}

/// A path as a list that goes from node to edge to node.
fn readable(path: &Json, objects: &Json) -> Json {
    let list = |key: &str| path[key].as_array().cloned().unwrap_or_default();
    let (nodes, edges) = (list("nodes"), list("edges"));
    let part = |kind: &str, group: &str, id: &Json| {
        let object = &objects[group][id.as_str().unwrap_or_default()];
        let mut part = json!({kind: id, "type": object["type"]});
        if object["properties"]
            .as_object()
            .is_some_and(|all| !all.is_empty())
        {
            part["properties"] = object["properties"].clone();
        }
        part
    };
    let mut parts = Vec::new();
    for (n, node) in nodes.iter().enumerate() {
        parts.push(part("node", "nodes", node));
        if let Some(edge) = edges.get(n) {
            parts.push(part("edge", "edges", edge));
        }
    }
    json!({"hops": edges.len(), "parts": parts})
}

fn parameters(json: Option<&Json>) -> Result<Parameters, Json> {
    let empty = json!({});
    let given = json.unwrap_or(&empty).as_object();
    let given = given.ok_or_else(|| {
        refused(
            "invalid_request",
            "`params` is an object: {\"name\": value}",
        )
    })?;
    let mut parameters = Parameters::new();
    for (name, value) in given {
        let value = match value {
            Json::Null => None,
            value => Some(value_from_json(value).map_err(|_| {
                let message = format!(
                    "`params`: the value of `{name}` is not a Boolean, a string, or a number"
                );
                refused("invalid_value", message)
            })?),
        };
        // An agent copies the name out of the query, with its sign.
        parameters.insert(name.trim_start_matches('$').to_owned(), value);
    }
    Ok(parameters)
}

/// An error in a query, with its place.
fn in_query(error: Error, mql: &str) -> Json {
    let span = error.span;
    let mut body = failed(error);
    if let Some(span) = span.filter(|span| span.end > 0) {
        let (line, column) = position(mql, span.start);
        body["line"] = json!(line);
        body["column"] = json!(column);
        body["text"] = json!(mql.lines().nth(line - 1).unwrap_or_default());
    }
    body
}

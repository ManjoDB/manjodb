//! `manjo reach` and `manjo shortest-path` (RFC-0007 §8). They turn options into
//! the request, and the response into a table.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use manjo_core::{Catalog, Float, Kind, Value, value_to_json};
use manjo_mql::conditions;
use manjo_ref::{Database, Limits};
use serde_json::{Map, Value as Json, json};

use crate::cli::{READ_DEADLINE, add_parameter, catalog, is_json, parameter, read};
use crate::data::existing;
use crate::failure::{Failure, failed, no_path, refused};
use crate::output::{printable, table};

pub(crate) fn run(arguments: &[String], shortest: bool) -> Result<String, Failure> {
    let options = Options::parse(arguments, shortest)?;
    let body = match &options.place {
        Place::Fixture(fixture) => {
            let schema = catalog(&fixture.join("schema.json"))?;
            let data = fixture.join("data.jsonl");
            let database = Database::load(schema.clone(), [0; 16], &read(&data)?);
            let database =
                database.map_err(|error| failed(format!("{}: {error}", data.display())))?;
            let request = options.request(&schema)?;
            let limits = Limits {
                deadline: Some(Instant::now() + READ_DEADLINE),
                ..Limits::default()
            };
            let body = match shortest {
                true => database.shortest_path(&request, limits),
                false => database.reach(&request, limits),
            };
            body.map_err(no_path)?
        }
        Place::Folder(folder) => {
            let database = existing(folder)?;
            let read = database.snapshot().map_err(refused(None))?;
            let request = options.request(read.catalog())?;
            let body = match shortest {
                true => database.shortest_path(&request),
                false => database.reach(&request),
            };
            body.map_err(refused(None))?
        }
    };
    Ok(match (options.json, shortest) {
        (true, _) => format!("{body:#}\n"),
        (false, true) => print_path(&body, &options),
        (false, false) => print_results(&body, &options),
    })
}

/// Where the data is.
enum Place {
    Fixture(PathBuf),
    Folder(PathBuf),
}

impl Default for Place {
    fn default() -> Self {
        Self::Folder(PathBuf::new())
    }
}

#[derive(Default)]
struct Options {
    place: Place,
    start: String,
    target: Option<String>,
    steps: Vec<Json>,
    max_depth: u64,
    show: Vec<(String, String)>,
    params: BTreeMap<String, String>,
    json: bool,
    /// Fields that go into the request as they are.
    fields: Map<String, Json>,
}

fn usage(message: impl Into<String>) -> Failure {
    Failure::Usage(message.into())
}

/// `in:CONSUMES` or `out:A,B`.
fn step(text: &str) -> Result<Json, Failure> {
    let (direction, types) = text
        .split_once(':')
        .ok_or_else(|| usage("a step is `in:TYPE` or `out:TYPE`, with commas between types"))?;
    Ok(json!({"direction": direction, "types": types.split(',').collect::<Vec<_>>()}))
}

impl Options {
    fn parse(arguments: &[String], shortest: bool) -> Result<Self, Failure> {
        let mut options = Self::default();
        let (mut place, mut start, mut depth) = (None, None, None);
        let (mut direction, mut types) = (None, None);
        // Whether the last hop given was `--finish`, which can come before a step.
        let mut at_finish = false;
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            if argument == "--include-start" && !shortest {
                options.fields.insert("include_start".into(), json!(true));
                continue;
            }
            let mut value = || {
                let value = arguments.next();
                value.ok_or_else(|| usage(format!("`{argument}` needs a value")))
            };
            let number = |text: &String| -> Result<u64, Failure> {
                let number = text.parse();
                number.map_err(|_| usage(format!("`{argument}` is a whole number")))
            };
            match argument.as_str() {
                "--format" => options.json = is_json(value()?)?,
                "--fixture" | "--data-dir" => {
                    let path = PathBuf::from(value()?);
                    let given = match argument == "--fixture" {
                        true => Place::Fixture(path),
                        false => Place::Folder(path),
                    };
                    if place.replace(given).is_some() {
                        return Err(usage("give one `--data-dir` or `--fixture`"));
                    }
                }
                "--start" => start = Some(value()?.clone()),
                "--target" if shortest => options.target = Some(value()?.clone()),
                "--step" => {
                    options.steps.push(step(value()?)?);
                    at_finish = false;
                }
                "--where" => {
                    let hop = match at_finish {
                        true => options.fields.get_mut("finish"),
                        false => options.steps.last_mut(),
                    };
                    let hop =
                        hop.ok_or_else(|| usage("`--where` comes after a `--step` or `--finish`"))?;
                    if hop.get("where").is_some() {
                        return Err(usage(
                            "a step has one `--where`; join conditions with `and`",
                        ));
                    }
                    hop["where"] = json!(value()?);
                }
                "--param" => add_parameter(&mut options.params, value()?)?,
                "--direction" => direction = Some(value()?.clone()),
                "--types" => types = Some(value()?.clone()),
                "--finish" => {
                    options.fields.insert("finish".into(), step(value()?)?);
                    at_finish = true;
                }
                "--max-depth" => depth = Some(number(value()?)?),
                "--max-nodes" if !shortest => {
                    let most = json!(number(value()?)?);
                    options.fields.insert("max_nodes".into(), most);
                }
                "--nearest" if !shortest => {
                    let most = json!(number(value()?)?);
                    options.fields.insert("nearest".into(), most);
                }
                "--min-depth" if shortest => {
                    let least = json!(number(value()?)?);
                    options.fields.insert("min_depth".into(), least);
                }
                "--ends-at" => {
                    let ends = value()?.split(',').map(|end| match end.parse::<u64>() {
                        Ok(number) => json!(number),
                        Err(_) => json!(end),
                    });
                    let ends: Json = ends.collect();
                    options.fields.insert("ends_at".into(), ends);
                }
                "--show" => {
                    for name in value()?.split(',') {
                        let (type_name, property) = name
                            .split_once('.')
                            .ok_or_else(|| usage("`--show` is `Type.property`"))?;
                        let shown = (type_name.to_owned(), property.to_owned());
                        options.show.push(shown);
                    }
                }
                other if other.starts_with("--") => {
                    return Err(usage(format!("unknown option `{other}`")));
                }
                other => return Err(usage(format!("unexpected `{other}`"))),
            }
        }
        match (direction, types) {
            (None, None) => {}
            (Some(direction), Some(types)) if options.steps.is_empty() => {
                options.steps.push(step(&format!("{direction}:{types}"))?);
            }
            (Some(_), Some(_)) => {
                return Err(usage("give `--step`, or `--direction` and `--types`"));
            }
            _ => return Err(usage("`--direction` and `--types` go together")),
        }
        let missing = |name: &str| usage(format!("`{name}` is needed"));
        options.place = place.ok_or_else(|| missing("--data-dir"))?;
        options.start = start.ok_or_else(|| missing("--start"))?;
        options.max_depth = depth.ok_or_else(|| missing("--max-depth"))?;
        if options.steps.is_empty() {
            return Err(missing("--step"));
        }
        if shortest && options.target.is_none() {
            return Err(missing("--target"));
        }
        Ok(options)
    }

    fn request(&self, schema: &Catalog) -> Result<Json, Failure> {
        let mut request = self.fields.clone();
        request.insert("start".into(), place(&self.start, schema)?);
        if let Some(target) = &self.target {
            request.insert("target".into(), place(target, schema)?);
        }
        request.insert("steps".into(), json!(self.steps));
        request.insert("max_depth".into(), json!(self.max_depth));
        if !self.show.is_empty() {
            let mut show = json!({});
            for (type_name, property) in &self.show {
                let edge = schema.relationship_type(type_name).is_some();
                let node = schema.node_type(type_name).is_some();
                // A name can be both. A name that is neither is refused as a node type.
                for (group, shown) in [("nodes", node || !edge), ("edges", edge)] {
                    if shown {
                        let names = &mut show[group][type_name];
                        match names.as_array_mut() {
                            Some(names) => names.push(json!(property)),
                            None => *names = json!([property]),
                        }
                    }
                }
            }
            request.insert("show".into(), show);
        }
        if !self.params.is_empty() {
            request.insert("params".into(), self.arguments(schema));
        }
        Ok(Json::Object(request))
    }

    /// The parameters, as the kinds that the conditions use them for. If a condition is
    /// wrong they stay strings, and the evaluator reports the mistake.
    fn arguments(&self, schema: &Catalog) -> Json {
        let hops = self.steps.iter().chain(self.fields.get("finish"));
        let tests = hops.flat_map(|hop| {
            let test = hop["where"].as_str();
            let types = hop["types"].as_array().into_iter().flatten();
            types.filter_map(move |of| Some((test?, of.as_str()?)))
        });
        let tests: Vec<(&str, &str)> = tests.collect();
        let bound = conditions(&tests, schema).map(|all| all.parameters);
        let bound = bound.unwrap_or_default();
        let given = self.params.iter().map(|(name, text)| {
            let value = parameter(&bound, name, text);
            (
                name.clone(),
                value.as_ref().map_or(Json::Null, value_to_json),
            )
        });
        Json::Object(given.collect())
    }
}

/// `12`, or `Type.key=value` with the value read as the kind of the key.
fn place(text: &str, schema: &Catalog) -> Result<Json, Failure> {
    let Some((name, value)) = text.split_once('=') else {
        return Ok(json!({"id": text}));
    };
    let (type_name, key) = name
        .split_once('.')
        .ok_or_else(|| usage("a node is an ID, or `Type.key=value`"))?;
    let node_type = schema.node_type(type_name);
    let property = node_type.and_then(|node_type| node_type.properties.get(key));
    let typed = match property.map(|property| property.kind) {
        Some(Kind::Boolean) => value.parse().ok().map(Value::Bool),
        Some(Kind::Int) => value.parse().ok().map(Value::Int),
        Some(Kind::Float) => value.parse().ok().and_then(Float::new).map(Value::Float),
        _ => None,
    };
    // Text that does not fit stays a string, and the evaluator reports it.
    let value = value_to_json(&typed.unwrap_or_else(|| Value::String(value.to_owned())));
    Ok(json!({"type": type_name, "key": key, "value": value}))
}

/// A string without quotes, anything else as JSON, and nothing a terminal acts on.
fn plain(json: &Json) -> String {
    match json {
        Json::Null => "(missing)".to_owned(),
        Json::String(text) => printable(text),
        other => other.to_string(),
    }
}

fn shown(object: &Json) -> String {
    let properties = object["properties"].as_object().into_iter().flatten();
    let pairs = properties.map(|(name, value)| format!("{}={}", printable(name), plain(value)));
    pairs.collect::<Vec<_>>().join(" ")
}

fn ids(json: &Json) -> Vec<&str> {
    let ids = json.as_array().into_iter().flatten();
    ids.filter_map(Json::as_str).collect()
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn print_results(body: &Json, options: &Options) -> String {
    let mut header = vec!["depth", "node", "type", "position"];
    if !options.show.is_empty() {
        header.push("shown");
    }
    header.push("path edges");
    let results = body["results"].as_array().into_iter().flatten();
    let rows: Vec<Vec<String>> = results
        .map(|result| {
            let object = &body["objects"]["nodes"][result["node"].as_str().unwrap_or_default()];
            let cells = [&result["depth"], &result["node"], &object["type"]];
            let mut row: Vec<String> = cells.map(plain).to_vec();
            row.push(plain(&result["position"]));
            if !options.show.is_empty() {
                row.push(shown(object));
            }
            row.push(ids(&result["path"]["edges"]).join(", "));
            row
        })
        .collect();
    let mut out = table(&header, &rows);
    let _ = match body["total"].as_u64() {
        Some(total) if total > rows.len() as u64 => {
            let shown = match rows.len() {
                0 => "none is shown".to_owned(),
                1 => "the nearest is shown".to_owned(),
                n => format!("the nearest {n} are shown"),
            };
            let by_depth = body["total_by_depth"].as_array().into_iter().flatten();
            let by_depth = by_depth.enumerate().filter(|(_, n)| **n != 0);
            let by_depth = by_depth.map(|(depth, n)| format!("{n} at depth {depth}"));
            let by_depth = by_depth.collect::<Vec<_>>().join(", ");
            writeln!(out, "\n{total} results, {shown}: {by_depth}.")
        }
        _ => writeln!(out, "\n{}", count(rows.len(), "result")),
    };
    if body["complete"] == false {
        let depth = options.max_depth;
        let _ = writeln!(
            out,
            "The search stopped at --max-depth {depth}; there may be more."
        );
    }
    out
}

fn print_path(body: &Json, options: &Options) -> String {
    if body["path"].is_null() {
        let depth = usize::try_from(options.max_depth).unwrap_or(usize::MAX);
        return match body["complete"] == true {
            true => "No path, however long.\n".to_owned(),
            false => {
                let hops = count(depth, "hop");
                format!("No path within {hops}. A longer one may exist.\n")
            }
        };
    }
    let mut header = vec!["hop", "edge", "type", "node", "type"];
    if !options.show.is_empty() {
        header.push("shown");
    }
    let (nodes, edges) = (ids(&body["path"]["nodes"]), ids(&body["path"]["edges"]));
    let mut rows = Vec::new();
    for (hop, node) in nodes.iter().enumerate() {
        let node_object = &body["objects"]["nodes"][*node];
        let edge = hop.checked_sub(1).and_then(|before| edges.get(before));
        let edge_object = edge.map(|edge| &body["objects"]["edges"][*edge]);
        let mut row = vec![
            hop.to_string(),
            edge.map(|edge| (*edge).to_owned()).unwrap_or_default(),
            edge_object.map(|o| plain(&o["type"])).unwrap_or_default(),
            (*node).to_owned(),
            plain(&node_object["type"]),
        ];
        if !options.show.is_empty() {
            let both = [edge_object.map(shown), Some(shown(node_object))];
            let both: Vec<String> = both.into_iter().flatten().collect();
            row.push(both.join(" ").trim().to_owned());
        }
        rows.push(row);
    }
    let mut out = table(&header, &rows);
    let _ = writeln!(out, "\n{}", count(edges.len(), "hop"));
    out
}

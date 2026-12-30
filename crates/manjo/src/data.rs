//! The commands that work on a database in a folder.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use manjo_core::{Value, value_from_json};
use manjo_engine::{Database, NodeId};
use manjo_mcp::{Reader, Tools};
use manjo_mql::compile;
use manjo_mql::ir::Statement;
use serde_json::Value as Json;

use crate::cli::{Failure, Options, diagnosed, failed, more, read, table, value_cell};

/// Objects in one write. More take more memory, and fewer more time.
const BATCH: usize = 5000;

fn usage(message: &str) -> Failure {
    Failure::Usage(message.to_owned())
}

/// The values of options, and the one argument that is none.
fn options<const N: usize>(
    arguments: &[String],
    names: [&str; N],
) -> Result<(Option<PathBuf>, [Option<PathBuf>; N]), Failure> {
    let (mut free, mut found) = (None, [const { None }; N]);
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        if !argument.starts_with("--") {
            if free.replace(PathBuf::from(argument)).is_some() {
                return Err(usage("there is one argument too many"));
            }
            continue;
        }
        let Some(place) = names.iter().position(|name| name == argument) else {
            return Err(usage(&format!("unknown option `{argument}`")));
        };
        let value = arguments.next();
        let value = value.ok_or_else(|| usage(&format!("`{argument}` needs a value")))?;
        found[place] = Some(PathBuf::from(value));
    }
    Ok((free, found))
}

/// Opens a database that is there. A mistyped folder must not become a new one.
fn existing(folder: &Path) -> Result<Database, Failure> {
    if !folder.join("data.redb").is_file() {
        return Err(failed(format!("{} holds no database", folder.display())));
    }
    Database::open(folder).map_err(failed)
}

/// `manjo init`.
pub(crate) fn init(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder]) = options(arguments, ["--data-dir"])?;
    let (None, Some(folder)) = (free, folder) else {
        return Err(usage("`init` needs `--data-dir`"));
    };
    let shown = folder.display();
    if folder.join("data.redb").exists() {
        return Err(failed(format!("{shown} already holds a database")));
    }
    Database::open(&folder).map_err(failed)?;
    Ok(format!("a new database in {shown}\n"))
}

/// `manjo schema push`.
pub(crate) fn push(options: &Options) -> Result<String, Failure> {
    let folder = options.folder.as_ref();
    let folder = folder.ok_or_else(|| usage("`schema push` needs `--data-dir`"))?;
    let schema = read(&options.document)?;
    let changed = existing(folder)?.push(&schema, options.accept_data_loss);
    Ok(match changed.map_err(failed)? {
        true => "the schema has changed\n".to_owned(),
        false => "no changes\n".to_owned(),
    })
}

/// `manjo run` on a database. A write is committed.
pub(crate) fn execute(options: &Options, folder: &Path) -> Result<String, Failure> {
    let source = read(&options.document)?;
    let database = existing(folder)?;
    let snapshot = database.snapshot().map_err(failed)?;
    let bound = compile(&source, snapshot.catalog()).map_err(diagnosed(&source))?;
    drop(snapshot);
    let given = options.arguments(&bound);
    if let Statement::Write(_) = bound.statement {
        let receipt = database.write(&source, &given).map_err(failed)?;
        return Ok(format!("{:#}\n", receipt.to_json()));
    }
    let page = database.query(&source, &given).map_err(failed)?;
    if options.json {
        return Ok(format!("{:#}\n", page.to_json()));
    }
    let names: Vec<&str> = page
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    let cells = |row: &Vec<Option<Value>>| row.iter().map(|v| value_cell(v.as_ref())).collect();
    let rows: Vec<Vec<String>> = page.rows.iter().map(cells).collect();
    let more = more(
        rows.len(),
        page.has_more,
        page.cursor.as_deref(),
        page.limit,
    );
    Ok(table(&names, &rows) + &more)
}

/// `manjo mcp`: lets an agent read a database until it leaves.
pub(crate) fn mcp(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder, guide]) = options(arguments, ["--data-dir", "--guide"])?;
    let (None, Some(folder)) = (free, folder) else {
        return Err(usage("`mcp` needs `--data-dir`"));
    };
    let guide = guide.map(|guide| read(&guide)).transpose()?;
    let reader = Reader::open(&folder).map_err(failed)?;
    // Standard output belongs to the protocol.
    manjo_mcp::serve(Tools::new(reader, guide)).map_err(failed)?;
    Ok(String::new())
}

/// `manjo load`: makes a database from a dataset. Its objects get new IDs.
pub(crate) fn load(arguments: &[String]) -> Result<String, Failure> {
    let (dataset, [folder]) = options(arguments, ["--data-dir"])?;
    let (Some(dataset), Some(folder)) = (dataset, folder) else {
        return Err(usage("`load` needs a dataset and `--data-dir`"));
    };
    let schema = read(&dataset.join("schema.json"))?;
    let data = dataset.join("data.jsonl");
    let at = |line: usize, message: &dyn std::fmt::Display| {
        failed(format!("{} line {line}: {message}", data.display()))
    };
    let file = File::open(&data).map_err(|e| failed(format!("{}: {e}", data.display())))?;
    let database = Database::open(&folder).map_err(failed)?;
    let epoch = database.snapshot().map_err(failed)?.catalog_epoch();
    if epoch != 0 {
        return Err(failed(format!(
            "{} is not a new database",
            folder.display()
        )));
    }
    database.push(&schema, false).map_err(failed)?;

    // The IDs that the nodes got, by the ones they have in the file.
    let mut nodes: HashMap<u64, Option<NodeId>> = HashMap::new();
    let mut lines = BufReader::new(file).lines().enumerate().skip(1).peekable();
    let (mut node_count, mut edge_count) = (0_u64, 0_u64);
    while lines.peek().is_some() {
        let mut batch = Vec::with_capacity(BATCH);
        for (number, line) in lines.by_ref().take(BATCH) {
            let line = line.map_err(|error| at(number + 1, &error))?;
            if line.trim().is_empty() {
                continue;
            }
            let object = Object::parse(&line).map_err(|error| at(number + 1, &error))?;
            match object.ends {
                None => drop(nodes.insert(object.id, None)),
                Some(ends) => {
                    if let Some(end) = ends.iter().find(|end| !nodes.contains_key(end)) {
                        return Err(at(number + 1, &format!("no node {end} comes before it")));
                    }
                }
            }
            batch.push(object);
        }
        let made = database.write_tx(|tx| {
            let mut made = 0_u64;
            for object in &batch {
                let given = object.properties.iter();
                let given = given.map(|(name, value)| (name.as_str(), value.clone()));
                match object.ends {
                    None => {
                        nodes.insert(object.id, Some(tx.add_node(&object.of, given)?));
                        made += 1;
                    }
                    Some(ends) => {
                        let [from, to] = ends.map(|end| nodes[&end].expect("it was just added"));
                        tx.add_edge(&object.of, from, to, given)?;
                    }
                }
            }
            Ok(made)
        });
        let made = made.map_err(failed)?;
        node_count += made;
        edge_count += batch.len() as u64 - made;
    }
    let folder = folder.display();
    Ok(format!(
        "{node_count} nodes and {edge_count} edges in {folder}\n"
    ))
}

/// One line of a dataset.
struct Object {
    id: u64,
    of: String,
    /// `None` for a node.
    ends: Option<[u64; 2]>,
    properties: Vec<(String, Value)>,
}

impl Object {
    fn parse(line: &str) -> Result<Self, String> {
        let line: Json = serde_json::from_str(line).map_err(|error| error.to_string())?;
        let id = |key: &str| -> Result<u64, String> {
            let id = line[key].as_str().and_then(|id| id.parse().ok());
            id.ok_or_else(|| format!("`{key}` is not an ID"))
        };
        let of = line["type"].as_str().ok_or("`type` is missing")?.to_owned();
        let properties = line["properties"].as_object().into_iter().flatten();
        let properties = properties.map(|(name, value)| {
            let value = value_from_json(value).map_err(|_| format!("`{name}` has no value"))?;
            Ok((name.clone(), value))
        });
        let ends = match line.get("node") {
            Some(_) => None,
            None => Some([id("from")?, id("to")?]),
        };
        Ok(Self {
            id: if ends.is_none() { id("node")? } else { 0 },
            of,
            ends,
            properties: properties.collect::<Result<_, String>>()?,
        })
    }
}

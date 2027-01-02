//! The commands that work on a database in a folder.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use manjo_core::{Migration, Value, value_from_json};
use manjo_engine::{Database, NodeId, Page, Parameters, Profiled, Receipt, StoppedBy};
use manjo_mcp::{Reader, Tools};
use manjo_mql::compile;
use manjo_mql::ir::Statement;
use serde_json::{Value as Json, json};

use crate::cli::{Options, is_json, read};
use crate::failure::{Failure, diagnosed, failed, no_change, refused, refused_file};
use crate::output::{self, more, table, value_cell};

/// Objects in one write. More take more memory, and fewer more time.
const BATCH: usize = 5000;

pub(crate) fn usage(message: &str) -> Failure {
    Failure::Usage(message.to_owned())
}

/// The one argument that is no option, the values of options, and whether switches were
/// given.
type Given<const N: usize, const M: usize> = (Option<PathBuf>, [Option<PathBuf>; N], [bool; M]);

/// Reads arguments. Each can be given once.
pub(crate) fn options<const N: usize, const M: usize>(
    arguments: &[String],
    names: [&str; N],
    switches: [&str; M],
) -> Result<Given<N, M>, Failure> {
    let (mut free, mut found, mut set) = (None, [const { None }; N], [false; M]);
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        if !argument.starts_with("--") {
            if free.replace(PathBuf::from(argument)).is_some() {
                return Err(usage("there is one argument too many"));
            }
            continue;
        }
        if let Some(place) = switches.iter().position(|name| name == argument) {
            set[place] = true;
            continue;
        }
        let Some(place) = names.iter().position(|name| name == argument) else {
            return Err(usage(&format!("unknown option `{argument}`")));
        };
        let value = arguments.next();
        let value = value.ok_or_else(|| usage(&format!("`{argument}` needs a value")))?;
        if found[place].replace(PathBuf::from(value)).is_some() {
            return Err(usage(&format!("`{argument}` is given twice")));
        }
    }
    Ok((free, found, set))
}

/// Whether the value of `--format` asks for JSON.
pub(crate) fn json(format: Option<PathBuf>) -> Result<bool, Failure> {
    let format = format.unwrap_or("table".into());
    is_json(&format.to_string_lossy())
}

/// A mistyped folder must not become a new database.
pub(crate) fn there(folder: &Path) -> Result<&Path, Failure> {
    match folder.join("data.redb").is_file() {
        true => Ok(folder),
        false => Err(failed(format!("{} holds no database", folder.display()))),
    }
}

/// Opens a database that is there.
pub(crate) fn existing(folder: &Path) -> Result<Database, Failure> {
    Database::open(there(folder)?).map_err(refused(None))
}

fn folder<'o>(options: &'o Options, command: &str) -> Result<&'o Path, Failure> {
    let folder = options.folder.as_deref();
    folder.ok_or_else(|| usage(&format!("`{command}` needs `--data-dir`")))
}

/// `manjo init`.
pub(crate) fn init(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder], []) = options(arguments, ["--data-dir"], [])?;
    let (None, Some(folder)) = (free, folder) else {
        return Err(usage("`init` needs `--data-dir`"));
    };
    let shown = folder.display();
    if folder.join("data.redb").exists() {
        return Err(failed(format!("{shown} already holds a database")));
    }
    Database::open(&folder).map_err(refused(None))?;
    let login = crate::serve::first(&folder)?;
    Ok(format!("a new database in {shown}\n{login}"))
}

/// `manjo schema push`.
pub(crate) fn push(options: &Options) -> Result<String, Failure> {
    let folder = folder(options, "schema push")?;
    let schema = read(&options.document)?;
    let changed = existing(folder)?.push(&schema, options.accept_data_loss);
    Ok(match changed.map_err(refused(None))? {
        true => "the schema has changed\n".to_owned(),
        false => "no changes\n".to_owned(),
    })
}

/// `manjo schema pull`.
pub(crate) fn pull(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder], []) = options(arguments, ["--data-dir"], [])?;
    let (None, Some(folder)) = (free, folder) else {
        return Err(usage("`schema pull` needs `--data-dir`"));
    };
    let database = existing(&folder)?;
    let read = database.snapshot().map_err(refused(None))?;
    Ok(format!("{:#}\n", read.catalog().to_schema_document()))
}

/// `manjo migrate apply`.
pub(crate) fn migrate(options: &Options) -> Result<String, Failure> {
    let database = existing(folder(options, "migrate apply")?)?;
    let mut files = vec![options.document.clone()];
    if options.document.is_dir() {
        let shown = options.document.display();
        let entries = std::fs::read_dir(&options.document);
        let entries = entries.map_err(|error| failed(format!("{shown}: {error}")))?;
        let paths = entries.filter_map(|entry| Some(entry.ok()?.path()));
        files = paths
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .collect();
        if files.is_empty() {
            return Err(failed(format!("{shown} holds no migration files")));
        }
    }
    let mut all = Vec::new();
    for path in files {
        let file = read(&path)?;
        let number = Migration::parse(&file)
            .map_err(no_change(path.display()))?
            .number;
        all.push((number, path, file));
    }
    all.sort_by_key(|(number, ..)| *number);
    let (mut done, mut out) = (Vec::new(), String::new());
    for (number, path, file) in all {
        // Those before it stay applied.
        let applied = database.migrate(&file);
        let applied = applied.map_err(refused_file(path.display()))?;
        let what = if applied {
            "applied"
        } else {
            "was applied before"
        };
        out += &format!("{number} {what}\n");
        done.push(json!({"number": number, "applied": applied}));
    }
    let epoch = database.snapshot().map_err(refused(None))?.catalog_epoch();
    Ok(match options.json {
        true => format!(
            "{:#}\n",
            json!({"catalog_epoch": epoch, "migrations": done})
        ),
        false => out,
    })
}

fn page_text(page: &Page) -> String {
    let names: Vec<&str> = page
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    let cells = |row: &Vec<Option<Value>>| row.iter().map(|v| value_cell(v.as_ref())).collect();
    let rows: Vec<Vec<String>> = page.rows.iter().map(cells).collect();
    let cursor = page.cursor.as_deref();
    let early = match page.stopped_by {
        Some(StoppedBy::ExaminedEdges) => {
            Some(format!("after looking at {} edges", page.examined_edges))
        }
        Some(StoppedBy::Time) => Some("because its time was over".to_owned()),
        Some(StoppedBy::Take) | None => None,
    };
    let more = more(
        rows.len(),
        page.has_more,
        cursor,
        page.limit,
        early.as_deref(),
    );
    table(&names, &rows) + &more
}

fn receipt_text(receipt: &Receipt) -> String {
    let row = receipt.row.as_ref().map(|row| {
        let names: Vec<&str> = row.iter().map(|(name, _)| name.as_str()).collect();
        let cells = row.iter().map(|(_, value)| value_cell(value.as_ref()));
        table(&names, &[cells.collect()])
    });
    let undone = if receipt.is_dry_run() {
        "Nothing was kept.\n"
    } else {
        ""
    };
    output::receipt(row, &receipt.to_json()) + undone
}

/// The database of a document, its text, and its parameters. Whether it writes too.
fn prepare(
    options: &Options,
    folder: &Path,
) -> Result<(Database, String, Parameters, bool), Failure> {
    let source = read(&options.document)?;
    let database = existing(folder)?;
    let snapshot = database.snapshot().map_err(refused(None))?;
    let bound = compile(&source, snapshot.catalog()).map_err(diagnosed(&source))?;
    drop(snapshot);
    let given = options.arguments(&bound);
    let writes = matches!(bound.statement, Statement::Write(_));
    Ok((database, source, given, writes))
}

/// `manjo run` on a database. A write is committed.
pub(crate) fn execute(options: &Options, folder: &Path) -> Result<String, Failure> {
    let (database, source, given, writes) = prepare(options, folder)?;
    let refused = refused(Some(&source));
    if writes {
        let receipt = match options.dry_run {
            true => database.dry_run(&source, &given),
            false => database.write(&source, &given),
        };
        let receipt = receipt.map_err(refused)?;
        return Ok(match options.json {
            true => format!("{:#}\n", receipt.to_json()),
            false => receipt_text(&receipt),
        });
    }
    if options.dry_run {
        return Err(usage("`--dry-run` is for a write"));
    }
    let page = database.query(&source, &given).map_err(refused)?;
    Ok(match options.json {
        true => format!("{:#}\n", page.to_json()),
        false => page_text(&page),
    })
}

/// `manjo explain`.
pub(crate) fn explain(options: &Options) -> Result<String, Failure> {
    let folder = folder(options, "explain")?;
    let source = read(&options.document)?;
    let plan = existing(folder)?
        .explain(&source)
        .map_err(refused(Some(&source)))?;
    Ok(match options.json {
        true => format!("{:#}\n", plan.to_json()),
        false => plan.to_string(),
    })
}

/// `manjo profile`.
pub(crate) fn profile(options: &Options) -> Result<String, Failure> {
    let folder = folder(options, "profile")?;
    let (database, source, given, writes) = prepare(options, folder)?;
    if options.commit && !writes {
        return Err(usage("`--commit` is for a write"));
    }
    let profile = match options.commit {
        true => database.profile_and_commit(&source, &given),
        false => database.profile(&source, &given),
    };
    let profile = profile.map_err(refused(Some(&source)))?;
    if options.json {
        return Ok(format!("{:#}\n", profile.to_json()));
    }
    let result = match &profile.result {
        Profiled::Page(page) => page_text(page),
        Profiled::Receipt(receipt) => receipt_text(receipt),
    };
    Ok(format!("{}\n{result}", profile.explanation))
}

/// `manjo mcp`: lets an agent read a database until it leaves.
pub(crate) fn mcp(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder, guide], []) = options(arguments, ["--data-dir", "--guide"], [])?;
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
    let (dataset, [folder], []) = options(arguments, ["--data-dir"], [])?;
    let (Some(dataset), Some(folder)) = (dataset, folder) else {
        return Err(usage("`load` needs a dataset and `--data-dir`"));
    };
    let schema = read(&dataset.join("schema.json"))?;
    let data = dataset.join("data.jsonl");
    let at = |line: usize, message: &dyn std::fmt::Display| {
        failed(format!("{} line {line}: {message}", data.display()))
    };
    let file = File::open(&data).map_err(|e| failed(format!("{}: {e}", data.display())))?;
    let database = Database::open(&folder).map_err(refused(None))?;
    let is_empty = {
        let read = database.snapshot().map_err(refused(None))?;
        let mut has_none = true;
        for (name, _) in read.catalog().node_types() {
            has_none &= read.nodes(name).map_err(refused(None))?.next().is_none();
        }
        has_none
    };
    if !is_empty {
        let shown = folder.display();
        return Err(failed(format!("{shown} holds data already")));
    }
    // One that was migrated there has it.
    database.push(&schema, false).map_err(refused(None))?;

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
        let made = made.map_err(refused(None))?;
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

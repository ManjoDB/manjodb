//! The commands. Everything a command knows about MQL comes from the library
//! crates; this reads files and arguments, and prints.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use manjo_core::{
    Catalog, Change, Float, Target, Value, migration_file, parse_strict, rename_hints,
    value_from_json,
};
use manjo_mql::ir::{Bound, Constant, Parameter, Statement, Ty};
use manjo_mql::{Diagnostic, compile};
use manjo_ref::{Column, Database, Limits, Page, Receipt};

pub(crate) const USAGE: &str = "\
usage:
  manjo validate <document.manjoql> --schema <schema.json>
      Check a query or write against a schema, and print its signature.

  manjo run <document.manjoql> --fixture <directory> [--param name=value]... [--json]
      Run it on the data in <directory>/schema.json and <directory>/data.jsonl.
      The files are never changed.

  manjo run <document.manjoql> --data-dir <folder> [--param name=value]... [--json]
      Run it on the database in <folder>. A write is committed.

  manjo init --data-dir <folder>
      Make a new database without a schema.

  manjo schema push <schema.json> --data-dir <folder> [--accept-data-loss]
      Make the schema of a database equivalent to this one.

  manjo schema diff <desired.json> --from <current.json>
      List the steps that turn one schema into the other.

  manjo migrate generate <desired.json> --from <current.json> --name <name>
      --number <n> --epoch <current epoch>
      Write those steps as a migration file.

  manjo reach --fixture <directory> --start <node> --step <in|out>:<TYPE>... --max-depth <n>
      [--finish <in|out>:<TYPE>] [--ends-at 1,finish] [--show Type.property]
      [--where <condition>]... [--param name=value]...
      [--max-nodes <n>] [--include-start] [--json]
      List everything that can be reached. Steps repeat in order. A node is an
      ID or Type.key=value. One step can be --direction <in|out> --types <TYPE>.
      --where belongs to the --step or --finish before it, and calls the edge e:
      --step in:DEPENDS_ON --where 'e.environment = $env' --param env=prod

  manjo shortest-path ... --target <node> [--min-depth 1]
      Show one shortest path. --min-depth 1 finds a way back to the start.

  manjo load <directory> --data-dir <folder>
      Make a new database in <folder> from <directory>/schema.json and
      <directory>/data.jsonl.

  manjo mcp --data-dir <folder> [--guide <text.md>]
      Experimental. Let an AI agent read a database, over standard input and
      output. It cannot write. There is no login: whoever starts it can read
      everything. The guide tells the agent about the data.

  manjo --version | --help
";

/// How long a read may take (plan §9.8).
pub(crate) const READ_DEADLINE: Duration = Duration::from_secs(10);
/// The request ID of a write on a fixture, which is loaded anew each time.
const REQUEST: &str = "00000000-0000-7000-8000-000000000000";

/// Why a command did not finish.
pub(crate) enum Failure {
    /// The arguments make no sense.
    Usage(String),
    /// The command ran and failed.
    Failed(String),
}

pub(crate) fn failed(message: impl std::fmt::Display) -> Failure {
    Failure::Failed(message.to_string())
}

/// Runs one command and returns what to print.
pub(crate) fn run(arguments: &[String]) -> Result<String, Failure> {
    let Some((command, rest)) = arguments.split_first() else {
        return Ok(format!("manjo {}\n", env!("CARGO_PKG_VERSION")));
    };
    match command.as_str() {
        "--version" => Ok(format!("manjo {}\n", env!("CARGO_PKG_VERSION"))),
        "--help" => Ok(USAGE.to_owned()),
        "validate" => validate(&Options::parse(rest, &["--schema"])?),
        "run" => {
            let allowed = ["--fixture", "--data-dir", "--param", "--json"];
            let options = Options::parse(rest, &allowed)?;
            match (&options.fixture, &options.folder) {
                (Some(_), Some(_)) => Err(Failure::Usage(
                    "give `--fixture` or `--data-dir`, not both".to_owned(),
                )),
                (None, Some(folder)) => crate::data::execute(&options, folder),
                _ => execute(&options),
            }
        }
        "init" => crate::data::init(rest),
        "load" => crate::data::load(rest),
        "mcp" => crate::data::mcp(rest),
        "reach" => crate::paths::run(rest, false),
        "shortest-path" => crate::paths::run(rest, true),
        "schema" => match rest.split_first() {
            Some((word, rest)) if word == "diff" => diff(&Options::parse(rest, &["--from"])?),
            Some((word, rest)) if word == "push" => {
                let allowed = ["--data-dir", "--accept-data-loss"];
                crate::data::push(&Options::parse(rest, &allowed)?)
            }
            _ => Err(Failure::Usage(
                "the schema commands are `schema diff` and `schema push`".to_owned(),
            )),
        },
        "migrate" => match rest.split_first() {
            Some((word, rest)) if word == "generate" => generate(&Options::parse(
                rest,
                &["--from", "--name", "--number", "--epoch"],
            )?),
            _ => Err(Failure::Usage(
                "the migrate command is `migrate generate`".to_owned(),
            )),
        },
        other => Err(Failure::Usage(format!("unknown command `{other}`"))),
    }
}

#[derive(Default)]
pub(crate) struct Options {
    pub(crate) document: PathBuf,
    schema: Option<PathBuf>,
    fixture: Option<PathBuf>,
    pub(crate) folder: Option<PathBuf>,
    from: Option<PathBuf>,
    name: Option<String>,
    number: Option<u64>,
    epoch: Option<u64>,
    params: BTreeMap<String, String>,
    pub(crate) json: bool,
    pub(crate) accept_data_loss: bool,
}

impl Options {
    fn parse(arguments: &[String], allowed: &[&str]) -> Result<Self, Failure> {
        let usage = |message: String| Failure::Usage(message);
        let mut options = Self::default();
        let mut document = None;
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            if !argument.starts_with("--") {
                if document.replace(PathBuf::from(argument)).is_some() {
                    return Err(usage("give one document".to_owned()));
                }
                continue;
            }
            if !allowed.contains(&argument.as_str()) {
                return Err(usage(format!("unknown option `{argument}`")));
            }
            if argument == "--json" {
                options.json = true;
                continue;
            }
            if argument == "--accept-data-loss" {
                options.accept_data_loss = true;
                continue;
            }
            let value = arguments
                .next()
                .ok_or_else(|| usage(format!("`{argument}` needs a value")))?;
            match argument.as_str() {
                "--data-dir" => options.folder = Some(value.into()),
                "--schema" => options.schema = Some(value.into()),
                "--fixture" => options.fixture = Some(value.into()),
                "--from" => options.from = Some(value.into()),
                "--name" => options.name = Some(value.clone()),
                "--number" | "--epoch" => {
                    let number = value
                        .parse()
                        .map_err(|_| usage(format!("`{argument}` is a whole number")))?;
                    if argument == "--number" {
                        options.number = Some(number);
                    } else {
                        options.epoch = Some(number);
                    }
                }
                _ => {
                    add_parameter(&mut options.params, value)?;
                }
            }
        }
        options.document = document.ok_or_else(|| usage("no document given".to_owned()))?;
        Ok(options)
    }

    /// The parameters, as the kinds that the document uses them for.
    pub(crate) fn arguments(&self, bound: &Bound) -> BTreeMap<String, Option<Value>> {
        let given = self.params.iter();
        given
            .map(|(name, text)| (name.clone(), parameter(&bound.parameters, name, text)))
            .collect()
    }
}

pub(crate) fn read(path: &Path) -> Result<String, Failure> {
    std::fs::read_to_string(path).map_err(|e| failed(format!("{}: {e}", path.display())))
}

pub(crate) fn catalog(path: &Path) -> Result<Catalog, Failure> {
    Catalog::from_schema_document(&read(path)?)
        .map_err(|e| failed(format!("{}: {e}", path.display())))
}

/// The steps from `--from` to the document, with a note on standard error for
/// each pair that looks like a rename.
fn changes(options: &Options) -> Result<Vec<Change>, Failure> {
    let Some(from) = &options.from else {
        return Err(Failure::Usage(
            "give the current schema with `--from`".to_owned(),
        ));
    };
    let current = catalog(from)?;
    let changes = current.diff(&catalog(&options.document)?).map_err(failed)?;
    for hint in rename_hints(&current, &changes) {
        eprintln!("note: {hint}");
    }
    Ok(changes)
}

/// One step on one line.
fn describe(change: &Change) -> String {
    let step = change.to_json();
    let word = |key: &str| step[key].as_str().unwrap_or_default().to_owned();
    let on = step["on"]["node"]
        .as_str()
        .or_else(|| step["on"]["relationship"].as_str());
    let mut line = word("op");
    let mut add = |text: String| {
        line.push(' ');
        line.push_str(&text);
    };
    match on {
        Some(type_name) if step["name"].is_string() => add(format!("{type_name}.{}", word("name"))),
        Some(type_name) => add(type_name.to_owned()),
        None => add(word("type")),
    }
    for key in ["kind", "value"] {
        if step[key].is_string() {
            add(word(key));
        }
    }
    let pair = |pair: &serde_json::Value| {
        let name = |key: &str| pair[key].as_str().unwrap_or_default().to_owned();
        format!("{} -> {}", name("from"), name("to"))
    };
    if step["from"].is_string() {
        add(pair(&step));
    }
    for endpoint in step["endpoints"].as_array().into_iter().flatten() {
        add(format!("({})", pair(endpoint)));
    }
    for key in ["optional", "unique"] {
        if step[key] == true {
            add(key.to_owned());
        }
    }
    if step["undeclared"].is_string() {
        add("undeclared allowed".to_owned());
    }
    let loses = match change {
        Change::DropProperty {
            on: Target::Node(_),
            ..
        } => Some("any node has it"),
        Change::DropProperty { .. } => Some("any edge has it"),
        Change::RemoveEndpoint { .. } => Some("edges use the pair"),
        Change::DropType(Target::Node(_)) => Some("it has nodes"),
        Change::DropType(Target::Relationship(_)) => Some("it has edges"),
        _ => None,
    };
    if let Some(when) = loses {
        line.push_str(&format!("  (loses data if {when})"));
    }
    line
}

fn diff(options: &Options) -> Result<String, Failure> {
    let changes = changes(options)?;
    if changes.is_empty() {
        return Ok("no changes\n".to_owned());
    }
    Ok(changes.iter().map(|c| describe(c) + "\n").collect())
}

fn generate(options: &Options) -> Result<String, Failure> {
    let (Some(name), Some(number), Some(epoch)) = (&options.name, options.number, options.epoch)
    else {
        let message = "`migrate generate` needs `--name`, `--number`, and `--epoch`";
        return Err(Failure::Usage(message.to_owned()));
    };
    let changes = changes(options)?;
    if changes.is_empty() {
        return Err(failed(
            "the schemas are equivalent; there is nothing to migrate",
        ));
    }
    let file = migration_file(number, name, epoch, &changes);
    Ok(format!("{file:#}\n"))
}

pub(crate) fn diagnosed(source: &str) -> impl Fn(Diagnostic) -> Failure {
    move |diagnostic| failed(diagnostic.render(source))
}

fn validate(options: &Options) -> Result<String, Failure> {
    let Some(schema) = &options.schema else {
        return Err(Failure::Usage("`validate` needs `--schema`".to_owned()));
    };
    let source = read(&options.document)?;
    let bound = compile(&source, &catalog(schema)?).map_err(diagnosed(&source))?;
    Ok(format!("{:#}\n", bound.signature()))
}

/// Adds the `name=value` of a `--param`.
pub(crate) fn add_parameter(
    all: &mut BTreeMap<String, String>,
    given: &str,
) -> Result<(), Failure> {
    let usage = |message: &str| Failure::Usage(message.to_owned());
    let (name, value) = given
        .split_once('=')
        .ok_or_else(|| usage("a parameter is `name=value`"))?;
    let name = name.trim_start_matches('$').to_owned();
    match all.insert(name, value.to_owned()) {
        Some(_) => Err(usage("a parameter is given twice")),
        None => Ok(()),
    }
}

/// The text of `--param`, as the kind it is used for. Text that does not fit stays
/// a string, and binding the arguments reports it.
pub(crate) fn parameter(parameters: &[Parameter], name: &str, text: &str) -> Option<Value> {
    let ty = parameters.iter().find(|p| p.name == name).map(|p| p.ty);
    let parsed = match ty {
        Some(Ty::Boolean) => text.parse().ok().map(Value::Bool),
        Some(Ty::Int) => text.parse().ok().map(Value::Int),
        Some(Ty::Float) => text.parse().ok().and_then(Float::new).map(Value::Float),
        // Undeclared: JSON if it is a wire value, so numbers can be given.
        Some(Ty::Unknown) => match parse_strict(text) {
            Ok(json) if json.is_null() => return None,
            Ok(json) => value_from_json(&json).ok(),
            Err(_) => None,
        },
        _ => None,
    };
    Some(parsed.unwrap_or_else(|| Value::String(text.to_owned())))
}

fn execute(options: &Options) -> Result<String, Failure> {
    let Some(fixture) = &options.fixture else {
        return Err(Failure::Usage(
            "`run` needs `--fixture` or `--data-dir`".to_owned(),
        ));
    };
    let source = read(&options.document)?;
    let data = fixture.join("data.jsonl");
    let loaded = catalog(&fixture.join("schema.json"))?;
    let mut database = Database::load(loaded.clone(), [0; 16], &read(&data)?)
        .map_err(|e| failed(format!("{}: {e}", data.display())))?;

    let bound = compile(&source, &loaded).map_err(diagnosed(&source))?;
    let params = options.arguments(&bound);

    let limits = Limits::default();
    Ok(match bound.statement {
        Statement::Read(_) => {
            let limits = Limits {
                deadline: Some(Instant::now() + READ_DEADLINE),
                ..limits
            };
            let page = database
                .read(&source, &params, limits)
                .map_err(diagnosed(&source))?;
            if options.json {
                format!("{:#}\n", page.to_json())
            } else {
                print_page(&page)
            }
        }
        Statement::Write(_) => {
            let receipt = database
                .write(REQUEST, &source, &params, limits)
                .map_err(diagnosed(&source))?;
            if options.json {
                format!("{:#}\n", receipt.to_json())
            } else {
                print_receipt(&receipt)
            }
        }
    })
}

/// A value on one line, with nothing a terminal would act on.
fn cell(value: &Option<Constant>) -> String {
    match value {
        None => value_cell(None),
        Some(Constant::Value(value)) => value_cell(Some(value)),
        Some(Constant::Node(id)) => id.to_string(),
        Some(Constant::Edge(id)) => id.to_string(),
    }
}

pub(crate) fn value_cell(value: Option<&Value>) -> String {
    match value {
        None => "(missing)".to_owned(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Int(i)) => i.to_string(),
        Some(Value::Float(f)) => format!("{:?}", f.get()),
        Some(Value::String(text)) => printable(text),
    }
}

pub(crate) fn printable(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let escaped = c.is_control().then(|| c.escape_default());
            let plain = (!c.is_control()).then_some(c);
            escaped.into_iter().flatten().chain(plain)
        })
        .collect()
}

fn records(columns: &[Column], rows: &[Vec<Option<Constant>>]) -> String {
    let header: Vec<String> = columns.iter().map(|c| printable(&c.name)).collect();
    let header: Vec<&str> = header.iter().map(String::as_str).collect();
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().map(cell).collect())
        .collect();
    table(&header, &rows)
}

/// Cells in columns as wide as they need.
pub(crate) fn table(header: &[&str], rows: &[Vec<String>]) -> String {
    let header: Vec<String> = header.iter().map(|&name| name.to_owned()).collect();
    let widths: Vec<usize> = header
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let cells = rows.iter().map(|row| row[i].chars().count());
            cells.chain([name.chars().count()]).max().unwrap_or(0)
        })
        .collect();
    let line = |cells: &[String]| {
        let padded: Vec<String> = cells
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        format!("{}\n", padded.join("  ").trim_end())
    };
    let rule: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    let mut out = line(&header) + &line(&rule);
    for row in rows {
        out += &line(row);
    }
    out
}

fn print_page(page: &Page) -> String {
    let more = more(
        page.rows.len(),
        page.has_more,
        page.cursor.as_deref(),
        page.limit,
    );
    records(&page.columns, &page.rows) + &more
}

/// What stands below the rows: their number, and how to get the next ones.
pub(crate) fn more(count: usize, has_more: bool, cursor: Option<&str>, limit: u32) -> String {
    let plural = if count == 1 { "" } else { "s" };
    let mut out = format!("\n{count} row{plural}\n");
    match cursor {
        Some(cursor) => {
            let _ = writeln!(
                out,
                "More rows: end the query with `take {limit} after $cursor`, and add --param cursor={cursor}"
            );
        }
        None if has_more => out += "More rows exist, and `distinct` has no cursor yet.\n",
        None => {}
    }
    out
}

fn print_receipt(receipt: &Receipt) -> String {
    let mut out = String::new();
    if let Some(row) = &receipt.row {
        out += &records(&receipt.columns, std::slice::from_ref(row));
        out.push('\n');
    }
    for (name, counts) in receipt.nodes.iter().chain(&receipt.edges) {
        let parts: Vec<String> = [
            (counts.created, "created"),
            (counts.updated, "updated"),
            (counts.removed, "removed"),
        ]
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
        let _ = writeln!(out, "{}: {}", printable(name), parts.join(", "));
    }
    if receipt.nodes.is_empty() && receipt.edges.is_empty() {
        out += "Nothing changes.\n";
    }
    out += "The fixture files are not changed.\n";
    out
}

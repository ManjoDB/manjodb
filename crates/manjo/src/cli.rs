//! The commands. Everything a command knows about MQL comes from the library
//! crates; this reads files and arguments, and prints.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use manjo_core::{Catalog, Float, Value, parse_strict, value_from_json};
use manjo_mql::ir::{Bound, Constant, Statement, Ty};
use manjo_mql::{Diagnostic, compile};
use manjo_ref::{Column, Database, Limits, Page, Receipt};

pub(crate) const USAGE: &str = "\
usage:
  manjo validate <document.manjoql> --schema <schema.json>
      Check a query or write against a schema, and print its signature.

  manjo run <document.manjoql> --fixture <directory> [--param name=value]... [--json]
      Run it on the data in <directory>/schema.json and <directory>/data.jsonl.
      The files are never changed.

  manjo --version | --help
";

/// The request ID of a write on a fixture, which is loaded anew each time.
const REQUEST: &str = "00000000-0000-7000-8000-000000000000";

/// Why a command did not finish.
pub(crate) enum Failure {
    /// The arguments make no sense.
    Usage(String),
    /// The command ran and failed.
    Failed(String),
}

fn failed(message: impl std::fmt::Display) -> Failure {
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
        "run" => execute(&Options::parse(rest, &["--fixture", "--param", "--json"])?),
        other => Err(Failure::Usage(format!("unknown command `{other}`"))),
    }
}

#[derive(Default)]
struct Options {
    document: PathBuf,
    schema: Option<PathBuf>,
    fixture: Option<PathBuf>,
    params: BTreeMap<String, String>,
    json: bool,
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
            let value = arguments
                .next()
                .ok_or_else(|| usage(format!("`{argument}` needs a value")))?;
            match argument.as_str() {
                "--schema" => options.schema = Some(value.into()),
                "--fixture" => options.fixture = Some(value.into()),
                _ => {
                    let (name, value) = value
                        .split_once('=')
                        .ok_or_else(|| usage("a parameter is `name=value`".to_owned()))?;
                    let name = name.trim_start_matches('$').to_owned();
                    if options.params.insert(name, value.to_owned()).is_some() {
                        return Err(usage("a parameter is given twice".to_owned()));
                    }
                }
            }
        }
        options.document = document.ok_or_else(|| usage("no document given".to_owned()))?;
        Ok(options)
    }
}

fn read(path: &Path) -> Result<String, Failure> {
    std::fs::read_to_string(path).map_err(|e| failed(format!("{}: {e}", path.display())))
}

fn catalog(path: &Path) -> Result<Catalog, Failure> {
    Catalog::from_schema_document(&read(path)?)
        .map_err(|e| failed(format!("{}: {e}", path.display())))
}

fn diagnosed(source: &str) -> impl Fn(Diagnostic) -> Failure {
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

/// The text of `--param`, as the kind the document uses it for. Text that does
/// not fit stays a string, and binding the arguments reports it.
fn parameter(bound: &Bound, name: &str, text: &str) -> Option<Value> {
    let ty = bound
        .parameters
        .iter()
        .find(|p| p.name == name)
        .map(|p| p.ty);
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
        return Err(Failure::Usage("`run` needs `--fixture`".to_owned()));
    };
    let source = read(&options.document)?;
    let data = fixture.join("data.jsonl");
    let loaded = catalog(&fixture.join("schema.json"))?;
    let mut database = Database::load(loaded.clone(), [0; 16], &read(&data)?)
        .map_err(|e| failed(format!("{}: {e}", data.display())))?;

    let bound = compile(&source, &loaded).map_err(diagnosed(&source))?;
    let params: BTreeMap<String, Option<Value>> = options
        .params
        .iter()
        .map(|(name, text)| (name.clone(), parameter(&bound, name, text)))
        .collect();

    let limits = Limits::default();
    Ok(match bound.statement {
        Statement::Read(_) => {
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
    let text = match value {
        None => return "(missing)".to_owned(),
        Some(Constant::Value(Value::Bool(b))) => return b.to_string(),
        Some(Constant::Value(Value::Int(i))) => return i.to_string(),
        Some(Constant::Value(Value::Float(f))) => return format!("{:?}", f.get()),
        Some(Constant::Value(Value::String(text))) => text,
        Some(Constant::Node(id)) => return id.to_string(),
        Some(Constant::Edge(id)) => return id.to_string(),
    };
    printable(text)
}

fn printable(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let escaped = c.is_control().then(|| c.escape_default());
            let plain = (!c.is_control()).then_some(c);
            escaped.into_iter().flatten().chain(plain)
        })
        .collect()
}

fn table(columns: &[Column], rows: &[Vec<Option<Constant>>]) -> String {
    let header: Vec<String> = columns.iter().map(|c| printable(&c.name)).collect();
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().map(cell).collect())
        .collect();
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
    for row in &rows {
        out += &line(row);
    }
    out
}

fn print_page(page: &Page) -> String {
    let mut out = table(&page.columns, &page.rows);
    let count = page.rows.len();
    let plural = if count == 1 { "" } else { "s" };
    let _ = write!(out, "\n{count} row{plural}\n");
    match &page.cursor {
        Some(cursor) => {
            let _ = writeln!(
                out,
                "More rows: end the query with `take {} after $cursor`, and add --param cursor={cursor}",
                page.limit
            );
        }
        None if page.has_more => out += "More rows exist, and `distinct` has no cursor yet.\n",
        None => {}
    }
    out
}

fn print_receipt(receipt: &Receipt) -> String {
    let mut out = String::new();
    if let Some(row) = &receipt.row {
        out += &table(&receipt.columns, std::slice::from_ref(row));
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

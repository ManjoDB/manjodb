//! The commands. Everything a command knows about MQL comes from the library
//! crates; this reads files and arguments, and prints.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use manjo_core::{
    Catalog, Change, Float, Target, Value, migration_file, parse_strict, rename_hints,
    value_from_json,
};
use manjo_mql::compile;
use manjo_mql::ir::{Bound, Parameter, Statement, Ty};
use manjo_ref::{Database, Limits};

use crate::failure::{Failure, diagnosed, failed, no_change, no_schema};
use crate::output::{self, fixture_page, records};

pub(crate) const USAGE: &str = "\
usage:
  A database is a folder, and one program at a time can use it.
  Everywhere below, --format json prints what the API gives, also for an error.

  manjo init --data-dir <folder>
      Make a new database without a schema, and a login `admin` for its server.

Queries and writes
  manjo run <document.manjoql> --data-dir <folder> [--param name=value]... [--dry-run]
      Run it on a database. A write is committed, unless it is a dry run.
  manjo run <document.manjoql> --fixture <directory> [--param name=value]...
      Run it on <directory>/schema.json and <directory>/data.jsonl, with the
      reference evaluator. The files are never changed.
  manjo explain <document.manjoql> --data-dir <folder>
      Show how it would run.
  manjo profile <document.manjoql> --data-dir <folder> [--param name=value]... [--commit]
      Run it, and show what each part did. A write is undone without --commit.
  manjo validate <document.manjoql> --schema <schema.json>
      Check it against a schema, and print its signature.

Paths
  manjo reach (--data-dir <folder> | --fixture <directory>)
      --start <node> --step <in|out>:<TYPE>... --max-depth <n>
      [--finish <in|out>:<TYPE>] [--ends-at 1,finish] [--show Type.property]
      [--where <condition>]... [--param name=value]...
      [--nearest <n> | --max-nodes <n>] [--include-start]
      List everything that can be reached. Steps repeat in order. --nearest shows
      only the nearest, and counts all. With 0 it only counts. A node is an
      ID or Type.key=value. One step can be --direction <in|out> --types <TYPE>.
      --where belongs to the --step or --finish before it, and calls the edge e:
      --step in:DEPENDS_ON --where 'e.environment = $env' --param env=prod
  manjo shortest-path ... --target <node> [--min-depth 1]
      Show one shortest path. --min-depth 1 finds a way back to the start.

Schema
  manjo schema pull --data-dir <folder>
      Print the schema of a database.
  manjo schema push <schema.json> --data-dir <folder> [--accept-data-loss]
      Make the schema of a database equivalent to this one. For development:
      it leaves no migration.
  manjo schema diff <desired.json> --from <current.json>
      List the steps that turn one schema into the other.
  manjo migrate generate <desired.json> --from <current.json> --name <name>
      --number <n> --epoch <current epoch>
      Write those steps as a migration file.
  manjo migrate apply <file-or-directory> --data-dir <folder>
      Apply a migration file, or all in a directory, by their numbers. Those that
      were applied before are left out.

Care
  manjo check --data-dir <folder> [--full] [--rebuild-derived]
      Look for damage: in a sample, or in everything. --rebuild-derived makes
      indexes and lists again from the records, and keeps the old file.
  manjo backup create <new-folder> --data-dir <folder> [--verify]
  manjo backup verify <backup> [--quick]
      Restore it beside itself, check everything, and remove that again. --quick
      only looks for changed bytes.
  manjo backup restore <backup> --to <new-folder>
  manjo export <new-folder> --data-dir <folder>
      Write everything as text, for another version of ManjoDB or another
      program. It has no memory of requests, so stop all writers before moving.
  manjo import --from-export <export> --data-dir <new-folder>
      Make a database from that. If it is interrupted, the same command goes on.
  manjo load <directory> --data-dir <folder>
      Fill a database that has no data from <directory>/schema.json and
      <directory>/data.jsonl. The objects get new IDs.

Server
  manjo serve --data-dir <folder> [--port <n>]
      Let programs on this computer use the database, at http://127.0.0.1:7421.
      Every request needs a token. Ctrl+C stops it.
  manjo token create <label> --role <reader|writer|admin> --data-dir <folder>
      Make a login, and print its token. It is shown only now.
  manjo token list --data-dir <folder>
  manjo token revoke <label> --data-dir <folder>
      These work while a server runs. It notices within a second.

Agents
  manjo mcp --data-dir <folder> [--guide <text.md>]
      Experimental. Let an AI agent read a database, over standard input and
      output. It cannot write. There is no login: whoever starts it can read
      everything. The guide tells the agent about the data.

  manjo --version | --help

exit codes:
  0  success                        5  over a budget, or busy
  1  wrong usage, or a file         6  nobody knows whether it ran
  2  wrong query or schema          7  damaged data
  3  refused by the data            8  storage failed
  4  not allowed                    10 a mistake in ManjoDB
";

/// How long a read may take (plan §9.8).
pub(crate) const READ_DEADLINE: Duration = Duration::from_secs(10);
/// The request ID of a write on a fixture, which is loaded anew each time.
const REQUEST: &str = "00000000-0000-7000-8000-000000000000";

/// Runs one command and returns what to print.
pub(crate) fn run(arguments: &[String]) -> Result<String, Failure> {
    let Some((command, rest)) = arguments.split_first() else {
        return Ok(format!("manjo {}\n", env!("CARGO_PKG_VERSION")));
    };
    let of = |commands: &str| Failure::Usage(format!("the {command} commands are {commands}"));
    let (word, after) = match rest.split_first() {
        Some((word, after)) => (word.as_str(), after),
        None => ("", rest),
    };
    match (command.as_str(), word) {
        ("--version", _) => Ok(format!("manjo {}\n", env!("CARGO_PKG_VERSION"))),
        ("--help", _) => Ok(USAGE.to_owned()),
        ("validate", _) => validate(&Options::parse(rest, &["--schema"])?),
        ("run", _) => {
            let allowed = ["--fixture", "--data-dir", "--param", "--dry-run"];
            let options = Options::parse(rest, &allowed)?;
            match (&options.fixture, &options.folder) {
                (Some(_), Some(_)) => Err(Failure::Usage(
                    "give `--fixture` or `--data-dir`, not both".to_owned(),
                )),
                (None, Some(folder)) => crate::data::execute(&options, folder),
                _ => execute(&options),
            }
        }
        ("explain", _) => crate::data::explain(&Options::parse(rest, &["--data-dir"])?),
        ("profile", _) => {
            let allowed = ["--data-dir", "--param", "--commit"];
            crate::data::profile(&Options::parse(rest, &allowed)?)
        }
        ("init", _) => crate::data::init(rest),
        ("load", _) => crate::data::load(rest),
        ("serve", _) => crate::serve::serve(rest),
        ("token", "create") => crate::serve::create(after),
        ("token", "list") => crate::serve::list(after),
        ("token", "revoke") => crate::serve::revoke(after),
        ("token", _) => Err(of("`token create`, `token list`, and `token revoke`")),
        ("mcp", _) => crate::data::mcp(rest),
        ("reach", _) => crate::paths::run(rest, false),
        ("shortest-path", _) => crate::paths::run(rest, true),
        ("schema", "diff") => diff(&Options::parse(after, &["--from"])?),
        ("schema", "push") => {
            let allowed = ["--data-dir", "--accept-data-loss"];
            crate::data::push(&Options::parse(after, &allowed)?)
        }
        ("schema", "pull") => crate::data::pull(after),
        ("schema", _) => Err(of("`schema pull`, `schema push`, and `schema diff`")),
        ("migrate", "generate") => {
            let allowed = ["--from", "--name", "--number", "--epoch"];
            generate(&Options::parse(after, &allowed)?)
        }
        ("migrate", "apply") => crate::data::migrate(&Options::parse(after, &["--data-dir"])?),
        ("migrate", _) => Err(of("`migrate generate` and `migrate apply`")),
        ("check", _) => crate::care::check(rest),
        ("backup", "create") => crate::care::backup(after),
        ("backup", "verify") => crate::care::verify(after),
        ("backup", "restore") => crate::care::restore(after),
        ("backup", _) => Err(of("`backup create`, `backup verify`, and `backup restore`")),
        ("export", _) => crate::care::export(rest),
        ("import", _) => crate::care::import(rest),
        (other, _) => Err(Failure::Usage(format!("unknown command `{other}`"))),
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
    pub(crate) dry_run: bool,
    pub(crate) commit: bool,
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
            if argument != "--format" && !allowed.contains(&argument.as_str()) {
                return Err(usage(format!("unknown option `{argument}`")));
            }
            let switch = match argument.as_str() {
                "--accept-data-loss" => Some(&mut options.accept_data_loss),
                "--dry-run" => Some(&mut options.dry_run),
                "--commit" => Some(&mut options.commit),
                _ => None,
            };
            if let Some(switch) = switch {
                *switch = true;
                continue;
            }
            let value = arguments
                .next()
                .ok_or_else(|| usage(format!("`{argument}` needs a value")))?;
            match argument.as_str() {
                "--format" => options.json = is_json(value)?,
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
    Catalog::from_schema_document(&read(path)?).map_err(no_schema(path.display()))
}

/// The value of `--format`.
pub(crate) fn is_json(format: &str) -> Result<bool, Failure> {
    match format {
        "json" => Ok(true),
        "table" => Ok(false),
        _ => Err(Failure::Usage("`--format` is `table` or `json`".to_owned())),
    }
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
    let changes = current
        .diff(&catalog(&options.document)?)
        .map_err(no_change(options.document.display()))?;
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
    if options.dry_run {
        let message = "`--dry-run` is for a database; a fixture is never changed";
        return Err(Failure::Usage(message.to_owned()));
    }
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
                fixture_page(&page)
            }
        }
        Statement::Write(_) => {
            let receipt = database
                .write(REQUEST, &source, &params, limits)
                .map_err(diagnosed(&source))?;
            if options.json {
                format!("{:#}\n", receipt.to_json())
            } else {
                let row = receipt.row.as_ref();
                let row = row.map(|row| records(&receipt.columns, std::slice::from_ref(row)));
                output::receipt(row, &receipt.to_json()) + "The fixture files are not changed.\n"
            }
        }
    })
}

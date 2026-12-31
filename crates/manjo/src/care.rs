//! The commands that keep a database safe: checking it, and copies of it.

use std::path::Path;

use manjo_engine::{Database, Depth, Element, Manifest, Report};
use serde_json::{Value as Json, json};

use crate::data::{existing, json as is_json, options, there, usage};
use crate::failure::{Failure, Fault, INTEGRITY, damaged};
use crate::output::counts;

fn report_json(report: &Report, depth: Depth) -> Json {
    let problems = report.problems.iter().map(|problem| {
        let mut body = json!({"kind": problem.kind.name(), "message": problem.what,
                              "can_be_rebuilt": problem.kind.is_derived()});
        match problem.element {
            Some(Element::Node(id)) => body["node"] = json!(id.to_string()),
            Some(Element::Edge(id)) => body["edge"] = json!(id.to_string()),
            None => {}
        }
        body
    });
    json!({
        "depth": if depth == Depth::Full { "full" } else { "quick" },
        "sound": report.is_sound(),
        "can_be_rebuilt": report.can_be_rebuilt(),
        "problems": problems.collect::<Json>(),
        "more_problems": report.more,
        "checked": report.checked,
        "not_checked": report.unchecked,
    })
}

fn report_text(report: &Report) -> String {
    let mut out = String::new();
    for problem in &report.problems {
        out += &format!("{}: {problem}\n", problem.kind.name());
    }
    if report.more > 0 {
        out += &format!("and {} more problems\n", report.more);
    }
    out += match (report.is_sound(), report.can_be_rebuilt()) {
        (true, _) => "Nothing is wrong with what was checked.\n",
        (false, true) => "`manjo check --rebuild-derived` can make this again.\n",
        (false, false) => "Restore a backup. This cannot be made again.\n",
    };
    let checked: Vec<String> = report
        .checked
        .iter()
        .map(|(what, n)| format!("{n} {what}"))
        .collect();
    out += &format!("Checked: {}\n", checked.join(", "));
    for what in &report.unchecked {
        out += &format!("Not checked: {what}\n");
    }
    out
}

/// `manjo check`. Problems are a failure, and the report is the message.
pub(crate) fn check(arguments: &[String]) -> Result<String, Failure> {
    let switches = ["--full", "--rebuild-derived"];
    let (free, [folder, format], [full, rebuild]) =
        options(arguments, ["--data-dir", "--format"], switches)?;
    let (None, Some(folder)) = (free, folder) else {
        return Err(usage("`check` needs `--data-dir`"));
    };
    let as_json = is_json(format)?;
    if rebuild {
        let kept = Database::rebuild(there(&folder)?).map_err(damaged)?;
        return Ok(match (as_json, kept) {
            (true, kept) => format!(
                "{:#}\n",
                json!({"rebuilt": kept.is_some(), "old_file": kept})
            ),
            (false, None) => "Nothing is wrong, and nothing was changed.\n".to_owned(),
            (false, Some(kept)) => {
                format!("Rebuilt and checked. The old file is {}\n", kept.display())
            }
        });
    }
    let depth = if full { Depth::Full } else { Depth::Quick };
    let report = Database::open(there(&folder)?).and_then(|database| database.inspect(depth));
    let report = report.map_err(damaged)?;
    let shown = match as_json {
        true => format!("{:#}\n", report_json(&report, depth)),
        false => report_text(&report),
    };
    match report.is_sound() {
        true => Ok(shown),
        false => {
            // It is what was asked for, so it is no diagnostic.
            print!("{shown}");
            Err(Failure::Failed(Fault {
                exit: INTEGRITY,
                message: "the database is damaged".to_owned(),
                body: None,
            }))
        }
    }
}

fn describe(manifest: &Manifest) -> String {
    let (nodes, edges) = (
        counts(&manifest.nodes, "node"),
        counts(&manifest.edges, "edge"),
    );
    format!("{nodes} and {edges}, as of commit {}", manifest.commit_seq)
}

fn done(manifest: &Manifest, as_json: bool, what: &str) -> String {
    match as_json {
        true => format!("{:#}\n", manifest.to_json()),
        false => format!("{what}: {}\n", describe(manifest)),
    }
}

/// `manjo backup create`.
pub(crate) fn backup(arguments: &[String]) -> Result<String, Failure> {
    let names = ["--data-dir", "--format"];
    let (to, [folder, format], [verify]) = options(arguments, names, ["--verify"])?;
    let (Some(to), Some(folder)) = (to, folder) else {
        return Err(usage("`backup create` needs a new folder and `--data-dir`"));
    };
    let as_json = is_json(format)?;
    let manifest = existing(&folder)?.backup(&to).map_err(damaged)?;
    if verify {
        Database::verify(&to, Depth::Full).map_err(damaged)?;
        return Ok(done(&manifest, as_json, "backed up and verified"));
    }
    let shown = to.display();
    let hint = format!("Not verified yet: manjo backup verify {shown}\n");
    let hint = if as_json { String::new() } else { hint };
    Ok(done(&manifest, as_json, "backed up") + &hint)
}

/// `manjo backup verify`.
pub(crate) fn verify(arguments: &[String]) -> Result<String, Failure> {
    let (backup, [format], [quick]) = options(arguments, ["--format"], ["--quick"])?;
    let backup = backup.ok_or_else(|| usage("`backup verify` needs a backup"))?;
    let depth = if quick { Depth::Quick } else { Depth::Full };
    let manifest = Database::verify(folder_there(&backup)?, depth).map_err(damaged)?;
    let what = if quick { "unchanged" } else { "verified" };
    Ok(done(&manifest, is_json(format)?, what))
}

/// `manjo backup restore`.
pub(crate) fn restore(arguments: &[String]) -> Result<String, Failure> {
    let (backup, [to, format], []) = options(arguments, ["--to", "--format"], [])?;
    let (Some(backup), Some(to)) = (backup, to) else {
        return Err(usage("`backup restore` needs a backup and `--to`"));
    };
    let manifest = Database::restore(folder_there(&backup)?, to).map_err(damaged)?;
    Ok(done(&manifest, is_json(format)?, "restored and checked"))
}

/// `manjo export`.
pub(crate) fn export(arguments: &[String]) -> Result<String, Failure> {
    let (to, [folder, format], []) = options(arguments, ["--data-dir", "--format"], [])?;
    let (Some(to), Some(folder)) = (to, folder) else {
        return Err(usage("`export` needs a new folder and `--data-dir`"));
    };
    let manifest = existing(&folder)?.export(to).map_err(damaged)?;
    Ok(done(&manifest, is_json(format)?, "exported"))
}

/// `manjo import`.
pub(crate) fn import(arguments: &[String]) -> Result<String, Failure> {
    let names = ["--from-export", "--data-dir", "--format"];
    let (free, [export, to, format], []) = options(arguments, names, [])?;
    let (None, Some(export), Some(to)) = (free, export, to) else {
        return Err(usage("`import` needs `--from-export` and `--data-dir`"));
    };
    let manifest = Database::import(folder_there(&export)?, to).map_err(damaged)?;
    Ok(done(&manifest, is_json(format)?, "imported and compared"))
}

/// A mistyped folder is a mistake in the command, and no damage.
fn folder_there(folder: &Path) -> Result<&Path, Failure> {
    match folder.is_dir() {
        true => Ok(folder),
        false => Err(crate::failure::failed(format!(
            "there is no folder {}",
            folder.display()
        ))),
    }
}

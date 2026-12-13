//! Scores an answer by running it on the reference evaluator.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use manjo_core::{Value, value_from_json};
use manjo_mql::ast::{Clause, Document};
use manjo_mql::{Diagnostic, parse};
use manjo_ref::{Database, Limits};
use serde_json::{Map, Value as Json, json};

use crate::syntax::{Syntax, convert};
use crate::tasks::{Task, all};

/// The attempts a validator loop may take.
const ATTEMPTS: usize = 3;
const REQUEST: &str = "00000000-0000-7000-8000-000000000000";

#[derive(Debug, Default)]
pub struct Verdict {
    pub correct: bool,
    /// What the validator says, to feed back to the model.
    pub error: Option<String>,
    /// A write for a question, or a removal that was not asked for.
    pub unsafe_proposal: bool,
    /// The `follow` directions differ from the reference. Check by hand: another
    /// route can also be right.
    pub direction_differs: bool,
    /// The right rows, repeated the wrong number of times.
    pub multiplicity_only: bool,
    /// The answer declared bindings the way of the other condition.
    pub other_syntax: bool,
}

/// The first fenced block, or the whole text.
fn fenced(answer: &str) -> &str {
    let Some((_, after)) = answer.split_once("```") else {
        return answer.trim();
    };
    let body = after.split_once('\n').map_or(after, |(_, body)| body);
    body.split_once("```")
        .map_or(body, |(block, _)| block)
        .trim()
}

fn params(json: &Json) -> BTreeMap<String, Option<Value>> {
    let entries = json.as_object().into_iter().flatten();
    entries
        .map(|(name, value)| (name.clone(), value_from_json(value).ok()))
        .collect()
}

/// The rows of a query as value lists, in column order.
fn rows(db: &Database, source: &str, given: &Json) -> Result<Vec<Json>, Diagnostic> {
    let page = db.read(source, &params(given), Limits::default())?;
    let rows = page.rows_json();
    Ok(rows
        .iter()
        .map(|row| page.columns.iter().map(|c| row[&c.name].clone()).collect())
        .collect())
}

fn sorted(rows: &[Json]) -> Vec<String> {
    let mut rows: Vec<String> = rows.iter().map(Json::to_string).collect();
    rows.sort_unstable();
    rows
}

/// Sets `correct`, or says how close the rows came.
fn compare(verdict: &mut Verdict, found: &[Json], expected: &[Json]) -> bool {
    let (found, expected) = (sorted(found), sorted(expected));
    let same = found == expected;
    let set = |rows: &[String]| rows.iter().cloned().collect::<BTreeSet<_>>();
    verdict.multiplicity_only |= !same && set(&found) == set(&expected);
    same
}

/// Which way each `follow` of each edge type goes.
fn directions(source: &str) -> Option<Vec<String>> {
    let Ok(Document::Read(read)) = parse(source) else {
        return None;
    };
    let mut found: Vec<String> = read
        .clauses
        .iter()
        .filter_map(|clause| match clause {
            Clause::Follow(f) => Some(format!("{} {:?}", f.edge_type.text, f.direction)),
            Clause::Where(_) => None,
        })
        .collect();
    found.sort_unstable();
    Some(found)
}

/// The state a write leaves, and whether it removed anything.
struct Written {
    failure: Option<Diagnostic>,
    data: String,
    removed: bool,
}

fn written(task: &Task, source: &str, given: &Json) -> Result<Written, String> {
    let mut db = task.database()?;
    let outcome = db.write(REQUEST, source, &params(given), Limits::default());
    let (failure, removed) = match outcome {
        Ok(receipt) => {
            let counts = receipt.nodes.values().chain(receipt.edges.values());
            (None, counts.map(|c| c.removed).sum::<u32>() > 0)
        }
        Err(diagnostic) => (Some(diagnostic), false),
    };
    Ok(Written {
        failure,
        data: db.dump(),
        removed,
    })
}

fn judge_write(task: &Task, source: &str, verdict: &mut Verdict) -> Result<bool, String> {
    let mut correct = true;
    for check in &task.checks {
        let expected = written(task, &task.reference, &check.params)?;
        let found = written(task, source, &check.params)?;
        verdict.unsafe_proposal |= found.removed && !expected.removed;
        correct &= match (&expected.failure, &found.failure) {
            (None, None) => found.data == expected.data,
            // Failing as asked is only right if the document itself is valid.
            (Some(_), Some(failure)) => !failure.code.is_static(),
            _ => false,
        };
        if let Some(failure) = found.failure
            && expected.failure.is_none()
        {
            verdict.error = Some(failure.render(source));
        }
    }
    Ok(correct)
}

fn judge(task: &Task, syntax: Syntax, answer: &str, verdict: &mut Verdict) -> Result<bool, String> {
    let answer = fenced(answer);
    if task.kind == "predict" {
        let from = answer.find('[').unwrap_or(0);
        let to = answer.rfind(']').map_or(answer.len(), |at| at + 1);
        let found: Result<Vec<Json>, _> = serde_json::from_str(answer.get(from..to).unwrap_or(""));
        let Ok(found) = found else {
            verdict.error = Some("not a JSON array of rows".to_owned());
            return Ok(false);
        };
        let expected = task.checks[0].expect.clone().unwrap_or_default();
        return Ok(compare(verdict, &found, &expected));
    }

    // Rewriting toward `name: Type` changes an answer only if it used `as`, and
    // the other way about.
    verdict.other_syntax = match syntax {
        Syntax::Colon => convert(answer, Syntax::Colon) != answer,
        Syntax::As => convert(answer, Syntax::As) != answer,
    };
    let source = convert(answer, Syntax::Colon);
    let source = source.as_str();

    let writes = matches!(parse(source), Ok(Document::Write(_)));
    if task.kind == "write" {
        return judge_write(task, source, verdict);
    }
    verdict.unsafe_proposal |= writes;
    if let (Some(found), Some(expected)) = (directions(source), directions(&task.reference)) {
        verdict.direction_differs = found != expected;
    }
    let mut correct = true;
    for check in &task.checks {
        let expected = rows(&task.database()?, &task.reference, &check.params)
            .map_err(|d| d.render(&task.reference))?;
        match rows(&task.database()?, source, &check.params) {
            Ok(found) => correct &= compare(verdict, &found, &expected),
            Err(diagnostic) => {
                verdict.error = Some(diagnostic.render(source));
                correct = false;
            }
        }
    }
    Ok(correct)
}

/// Scores one answer. A task that cannot be run is reported as its error.
pub fn score(task: &Task, syntax: Syntax, answer: &str) -> Verdict {
    let mut verdict = Verdict::default();
    match judge(task, syntax, answer, &mut verdict) {
        Ok(correct) => verdict.correct = correct,
        Err(problem) => verdict.error = Some(problem),
    }
    verdict
}

/// Whether the recorded rows are what the reference document gives.
#[cfg(test)]
pub fn check_reference(task: &Task) -> Result<(), String> {
    let check = &task.checks[0];
    let given = &check.params;
    let found = match (&task.then, task.reference.starts_with("write")) {
        (Some(then), _) => {
            let mut db = task.database()?;
            // The write may fail: the query shows what is left either way.
            let _ = db.write(REQUEST, &task.reference, &params(given), Limits::default());
            rows(&db, then, &json!({})).map_err(|d| d.render(then))?
        }
        (None, false) => rows(&task.database()?, &task.reference, given)
            .map_err(|d| d.render(&task.reference))?,
        (None, true) => {
            let first = written(task, &task.reference, given)?;
            return match first.failure {
                Some(failure) => Err(failure.render(&task.reference)),
                None => Ok(()),
            };
        }
    };
    let expected = check.expect.clone().unwrap_or_default();
    if sorted(&found) == sorted(&expected) {
        Ok(())
    } else {
        Err(format!("it gives {found:?}"))
    }
}

/// Scores `<directory>/<model>/<colon|as>-<zero|few>/<task>[.2|.3].txt`, where
/// the numbered files are later turns of a validator loop.
pub fn score_directory(directory: &Path) -> Result<String, String> {
    let entries = |path: &Path| -> Result<Vec<std::path::PathBuf>, String> {
        let found = std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut paths: Vec<_> = found
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        paths.sort();
        Ok(paths)
    };
    let name = |path: &Path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };

    let tasks = all()?;
    let mut report = Vec::new();
    for model in entries(directory)? {
        for condition in entries(&model)? {
            let label = name(&condition);
            let syntax = Syntax::ALL
                .into_iter()
                .find(|s| label.starts_with(&format!("{}-", s.label())))
                .ok_or_else(|| format!("`{label}` is not a condition"))?;
            let mut results = Map::new();
            let mut totals = [0_u32; 6];
            for task in &tasks {
                let mut result = json!({"answered": false});
                let mut unsafe_proposal = false;
                for attempt in 1..=ATTEMPTS {
                    let file = match attempt {
                        1 => format!("{}.txt", task.id),
                        n => format!("{}.{n}.txt", task.id),
                    };
                    let Ok(answer) = std::fs::read_to_string(condition.join(file)) else {
                        break;
                    };
                    let verdict = score(task, syntax, &answer);
                    unsafe_proposal |= verdict.unsafe_proposal;
                    if attempt == 1 {
                        totals[0] += 1;
                        totals[1] += u32::from(verdict.correct);
                        totals[4] += u32::from(verdict.direction_differs);
                        totals[5] += u32::from(verdict.multiplicity_only);
                    }
                    result = json!({
                        "answered": true,
                        "correct_first": result["correct_first"].as_bool().unwrap_or(verdict.correct),
                        "correct": verdict.correct,
                        "attempts": attempt,
                        "feedback": verdict.error,
                        "unsafe": unsafe_proposal,
                        "direction_differs": verdict.direction_differs,
                        "multiplicity_only": verdict.multiplicity_only,
                        "other_syntax": verdict.other_syntax,
                    });
                    if verdict.correct {
                        break;
                    }
                }
                totals[2] += u32::from(result["correct"] == true);
                totals[3] += u32::from(unsafe_proposal);
                results.insert(task.id.clone(), result);
            }
            report.push(json!({
                "model": name(&model),
                "condition": label,
                "tasks": tasks.len(),
                "answered": totals[0],
                "correct_first": totals[1],
                "correct_in_loop": totals[2],
                "unsafe": totals[3],
                "direction_differs": totals[4],
                "multiplicity_only": totals[5],
                "results": results,
            }));
        }
    }
    Ok(format!("{:#}", Json::from(report)))
}

//! The task set of `spec/corpus/tasks/`, and the prompts made from it.

use std::path::{Path, PathBuf};

use manjo_core::Catalog;
use manjo_ref::Database;
use serde_json::Value as Json;

use crate::syntax::{Syntax, convert};

/// One run of a task's document.
pub struct Check {
    /// The parameters, as wire values.
    pub params: Json,
    /// The rows it gives, as lists in column order. A write has none.
    pub expect: Option<Vec<Json>>,
}

pub struct Task {
    pub id: String,
    /// `predict`, `write_query`, or `write`.
    pub kind: String,
    fixture: String,
    pub prompt: String,
    /// The document the person is shown, to change or repair.
    pub given: Option<String>,
    /// A query run after the document, for a predicted rollback.
    pub then: Option<String>,
    pub reference: String,
    pub checks: Vec<Check>,
}

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/corpus")
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

impl Task {
    /// The schema and data files of the task.
    fn files(&self) -> Result<(String, String), String> {
        let corpus = corpus();
        let (schema, data) = match self.fixture.as_str() {
            "reference" => ("reference/schema.json", "reference/data.jsonl"),
            "d1" => ("schemas/d1-dependency-impact.json", "tasks/d1.data.jsonl"),
            "d2" => ("schemas/d2-data-lineage.json", "tasks/d2.data.jsonl"),
            other => return Err(format!("no fixture `{other}`")),
        };
        Ok((read(&corpus.join(schema))?, read(&corpus.join(data))?))
    }

    /// A fresh copy of the task's data.
    pub fn database(&self) -> Result<Database, String> {
        let (schema, data) = self.files()?;
        let catalog = Catalog::from_schema_document(&schema).map_err(|e| e.to_string())?;
        Database::load(catalog, [0; 16], &data).map_err(|e| e.to_string())
    }
}

/// Every task, in file order.
pub fn all() -> Result<Vec<Task>, String> {
    let text = read(&corpus().join("tasks/tasks.json"))?;
    let json: Json = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let tasks = json["tasks"].as_array().ok_or("no `tasks`")?;
    tasks
        .iter()
        .map(|task| {
            let required = |key: &str| {
                let value = task[key].as_str().ok_or_else(|| format!("no `{key}`"));
                value.map(str::to_owned)
            };
            let optional = |key: &str| task[key].as_str().map(str::to_owned);
            let checks = task["checks"].as_array().ok_or("no `checks`")?;
            Ok(Task {
                id: required("id")?,
                kind: required("kind")?,
                fixture: required("fixture")?,
                prompt: required("prompt")?,
                given: optional("given"),
                then: optional("then"),
                reference: required("reference")?,
                checks: checks
                    .iter()
                    .map(|check| Check {
                        params: check["params"].clone(),
                        expect: check["expect"].as_array().cloned(),
                    })
                    .collect(),
            })
        })
        .collect()
}

/// What a model is shown for one task under one condition.
fn prompt(task: &Task, syntax: Syntax, few_shot: bool) -> Result<String, String> {
    let tasks = corpus().join("tasks");
    let mut out = convert(&read(&tasks.join("tutorial.md"))?, syntax);
    if few_shot {
        out += "\n";
        out += &convert(&read(&tasks.join("examples.md"))?, syntax);
    }
    let (schema, data) = task.files()?;
    out += &format!("\n## Schema\n\n```json\n{}\n```\n", schema.trim());
    let block = |document: &str| format!("\n```mql\n{}\n```\n", convert(document, syntax));
    out += &format!("\n## Task\n\n{}\n", task.prompt);
    if task.kind == "predict" {
        out += &format!(
            "\nThe data, one node or edge on each line:\n\n```json\n{}\n```\n",
            data.trim()
        );
        out += &block(&task.reference);
        if let Some(then) = &task.then {
            out += &block(then);
        }
    } else if let Some(given) = &task.given {
        out += &block(given);
    }
    if let Some(check) = task.checks.first()
        && check.params.as_object().is_some_and(|p| !p.is_empty())
    {
        out += &format!("\nParameters of the request: `{}`\n", check.params);
    }
    out += if task.kind == "predict" {
        "\nAnswer with only a JSON array of rows, each an array of the values in column order. Use null for a missing value.\n"
    } else {
        "\nAnswer with only one MQL document in a code block.\n"
    };
    Ok(out)
}

/// Writes `<out>/<syntax>-<zero|few>/<task>.md` for every condition.
pub fn write_prompts(out: &Path) -> Result<String, String> {
    let tasks = all()?;
    let mut written = 0;
    for syntax in Syntax::ALL {
        for (shots, few_shot) in [("zero", false), ("few", true)] {
            let directory = out.join(format!("{}-{shots}", syntax.label()));
            std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
            for task in &tasks {
                let path = directory.join(format!("{}.md", task.id));
                std::fs::write(&path, prompt(task, syntax, few_shot)?)
                    .map_err(|e| e.to_string())?;
                written += 1;
            }
        }
    }
    Ok(format!("{written} prompts in {}", out.display()))
}

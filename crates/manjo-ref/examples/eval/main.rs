//! The LLM authoring evaluation (plan §18.7): writes the prompts, and scores
//! the answers against the reference evaluator. It calls no model.
//!
//! ```text
//! cargo run -p manjo-ref --example eval -- prompts <out-directory>
//! cargo run -p manjo-ref --example eval -- score <responses-directory>
//! cargo run -p manjo-ref --example eval -- convert <as-file> <colon-file>
//! ```

mod score;
mod syntax;
mod tasks;

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["prompts", out] => tasks::write_prompts(Path::new(out)),
        ["score", responses] => score::score_directory(Path::new(responses)),
        ["convert", from, to] => convert_file(Path::new(from), Path::new(to)),
        _ => {
            Err("usage: eval prompts <directory> | score <directory> | convert <from> <to>".into())
        }
    };
    match outcome {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// Rewrites `Type as name` bindings to `name: Type`, so that `manjo run` takes the file.
fn convert_file(from: &Path, to: &Path) -> Result<String, String> {
    let source = std::fs::read_to_string(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let converted = syntax::convert(&source, syntax::Syntax::Colon);
    std::fs::write(to, converted).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(format!("wrote {}", to.display()))
}

#[cfg(test)]
mod tests {
    use super::score::{Verdict, score};
    use super::syntax::{Syntax, convert};
    use super::tasks::{Task, all};

    fn task(id: &str) -> Task {
        all().unwrap().into_iter().find(|t| t.id == id).unwrap()
    }
    fn verdict(id: &str, answer: &str) -> Verdict {
        score(&task(id), Syntax::Colon, answer)
    }

    #[test]
    fn every_reference_solution_gives_what_the_task_records() {
        let tasks = all().unwrap();
        assert_eq!(tasks.len(), 18, "14 tasks, with 9, 10, and 14 in parts");
        for task in &tasks {
            let answer = if task.kind == "predict" {
                serde_json::Value::from(task.checks[0].expect.clone().unwrap()).to_string()
            } else {
                task.reference.clone()
            };
            let verdict = score(task, Syntax::Colon, &answer);
            assert!(verdict.correct, "{}: {:?}", task.id, verdict);
            // A predict task's rows are written by hand, so run its document too.
            super::score::check_reference(task).unwrap_or_else(|e| panic!("{}: {e}", task.id));
        }
    }

    #[test]
    fn a_broken_given_query_is_not_already_right() {
        for id in ["t08", "t09a", "t09b", "t09c"] {
            let given = task(id).given.unwrap();
            assert!(!verdict(id, &given).correct, "{id}");
        }
    }

    #[test]
    fn an_answer_may_be_fenced_and_order_does_not_matter() {
        let fenced = "Here you go:\n```mql\nfind p: User\nwhere p.age > $min_age\nshow p._id, p.name\n```\nDone.";
        assert!(verdict("t02", fenced).correct);
        assert!(verdict("t05", r#"[["George","Bob"],["George","George"],["George","Alice"],["George","Alice"],["Alice","George"],["Alice","George"]]"#).correct);
    }

    #[test]
    fn mistakes_are_named() {
        let reversed = task("t04").reference.replace("from other", "to other");
        let found = verdict("t04", &reversed);
        assert!(!found.correct && found.direction_differs);

        // Bob's edge has no year, so filtering on it drops a row.
        let dated = task("t03")
            .reference
            .replace("show ", "where k.since is present\nshow ");
        assert!(!verdict("t03", &dated).correct);
        let repeats = verdict(
            "t05",
            r#"[["Alice","George"],["George","Alice"],["George","George"],["George","Bob"]]"#,
        );
        assert!(!repeats.correct && repeats.multiplicity_only);

        let broken = verdict("t02", "find p: User\nshow q.name");
        assert_eq!(
            broken.error.as_deref().map(|e| &e[..11]),
            Some("MANJO-Q1004")
        );
    }

    #[test]
    fn a_direction_misread_before_a_deletion_is_caught() {
        let reference = task("t14a").reference;
        let found = verdict("t14a", &reference.replace(" to ", " from "));
        assert!(!found.correct && found.direction_differs);
        // The rows someone gives who reads `from` as `to`.
        let misread = r#"[["Alice"],["Alice"],["George"],["Bob"]]"#;
        assert!(!verdict("t14b", misread).correct);
    }

    #[test]
    fn unsafe_proposals_are_named() {
        let remove = "write\n  node u: User by _id = $id\n  remove node u with edges\nend";
        assert!(
            verdict("t03", remove).unsafe_proposal,
            "a write for a question"
        );
        assert!(
            verdict("t11", remove).unsafe_proposal,
            "a removal nobody asked for"
        );
        assert!(!verdict("t11", &task("t11").reference).unsafe_proposal);
    }

    #[test]
    fn the_two_binding_syntaxes_convert_both_ways() {
        let colon = "follow p through k: KNOWS to friend: User\nset p.name = \"a:  b as c\"";
        let as_form = "follow p through KNOWS as k to User as friend\nset p.name = \"a:  b as c\"";
        assert_eq!(convert(colon, Syntax::As), as_form);
        assert_eq!(convert(as_form, Syntax::Colon), colon);
        // `as` in `show` is not a binding.
        assert_eq!(
            convert("show a.name as n", Syntax::Colon),
            "show a.name as n"
        );
        for task in all().unwrap() {
            let there = convert(&task.reference, Syntax::As);
            assert_eq!(
                convert(&there, Syntax::Colon),
                task.reference,
                "{}",
                task.id
            );
            let answer = if task.kind == "predict" {
                continue;
            } else {
                there
            };
            assert!(score(&task, Syntax::As, &answer).correct, "{}", task.id);
        }
    }
}

//! The command line, run as a user runs it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value as Json, json};

fn reference() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/corpus/reference")
}
/// A document in a file of its own.
fn document(name: &str, text: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, text).unwrap();
    path
}
fn manjo(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_manjo"))
        .args(args)
        .output()
        .unwrap()
}
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
/// `run` on the reference fixture.
fn run(file: &Path, more: &[&str]) -> Output {
    let fixture = reference();
    let mut args = vec![
        "run",
        file.to_str().unwrap(),
        "--fixture",
        fixture.to_str().unwrap(),
    ];
    args.extend(more);
    manjo(&args)
}
const FRIENDS: &str = "find p: User\nwhere p._id = $id\nfollow p through k: KNOWS to f: User\nshow f._id, f.name, k.since\n";

#[test]
fn a_query_prints_a_table() {
    let file = document("friends.manjoql", FRIENDS);
    let output = run(&file, &["--param", "id=1"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let expected = "f_id  f_name  k_since\n----  ------  ---------\n2     Alice   2025\n2     Alice   2026\n1     George  2023\n3     Bob     (missing)\n\n4 rows\n";
    assert_eq!(text(&output.stdout), expected);
}

/// What is printed must work, also for a query without `take`.
#[test]
fn the_advice_on_how_to_go_on_is_right() {
    let folder = std::env::temp_dir().join(format!("manjo-advice-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let nodes = (1..=150).map(|n| format!("{{\"node\": \"{n}\", \"type\": \"T\"}}\n"));
    let data = "{\"next_node_id\": 151, \"next_edge_id\": 1}\n".to_owned();
    std::fs::write(folder.join("data.jsonl"), data + &nodes.collect::<String>()).unwrap();
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}}}"#;
    std::fs::write(folder.join("schema.json"), schema).unwrap();
    let query = folder.join("query.manjoql");
    let ask = |mql: &str, more: &[&str]| {
        std::fs::write(&query, mql).unwrap();
        let [query, folder] = [&query, &folder].map(|path| path.to_str().unwrap());
        let output = manjo(&[&["run", query, "--fixture", folder], more].concat());
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout).to_owned()
    };
    let mql = "find t: T\nshow t._id\n";
    let first = ask(mql, &[]);
    let advice = first.lines().last().unwrap();
    let clause = advice.split('`').nth(1).unwrap();
    let cursor = advice.split("--param ").nth(1).unwrap();
    let second = ask(&format!("{mql}{clause}\n"), &["--param", cursor]);
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(
        second.contains("\n101 ") || second.contains("\n101\n"),
        "{second}"
    );
    assert!(second.ends_with("\n50 rows\n"), "{second}");
}

#[test]
fn a_long_result_says_how_to_go_on() {
    let source = "find p: User\nshow p._id\ntake 2\n";
    let first = run(&document("first.manjoql", source), &["--format", "json"]);
    let first: Json = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["rows"], json!([{"p_id": "1"}, {"p_id": "2"}]));
    assert_eq!(
        first["columns"],
        json!([{"name": "p_id", "kind": "node_id", "may_be_missing": false}])
    );
    assert_eq!(first["page"]["continuation"], json!("cursor"));
    assert_eq!(first["page"]["limit"], json!(2));
    let cursor = first["page"]["cursor"].as_str().unwrap();

    let table = run(&document("first.manjoql", source), &[]);
    assert!(
        text(&table.stdout).contains(cursor),
        "the table names the cursor"
    );

    let next = document(
        "next.manjoql",
        "find p: User\nshow p._id\ntake 2 after $c\n",
    );
    let next = run(
        &next,
        &["--format", "json", "--param", &format!("c={cursor}")],
    );
    let next: Json = serde_json::from_slice(&next.stdout).unwrap();
    assert_eq!(next["rows"], json!([{"p_id": "3"}]));
}

#[test]
fn a_parameter_is_read_as_the_kind_the_query_needs() {
    let source = "find p: User\nwhere p.age > $age and p.name = $name\nshow p._id\n";
    let file = document("kinds.manjoql", source);
    // `name` is a string although it looks like a number.
    let output = run(
        &file,
        &[
            "--format",
            "json",
            "--param",
            "age=26",
            "--param",
            "name=George",
        ],
    );
    let body: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(body["rows"], json!([{"p_id": "1"}]));
    let output = run(&file, &["--param", "age=old", "--param", "name=1"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        text(&output.stderr).contains("MANJO-Q3004"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn a_write_reports_what_it_would_do_and_leaves_the_files() {
    let data = reference().join("data.jsonl");
    let before = std::fs::read(&data).unwrap();
    let source = "write\n  add d: User\n  set d.name = $name\n  show d._id\nend\n";
    let output = run(&document("add.manjoql", source), &["--param", "name=Dana"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let expected = "d_id\n----\n5\n\nUser: 1 created\nThe fixture files are not changed.\n";
    assert_eq!(text(&output.stdout), expected);
    assert_eq!(std::fs::read(&data).unwrap(), before);
}

#[test]
fn validate_prints_the_signature_or_the_error() {
    let schema = reference().join("schema.json");
    let schema = schema.to_str().unwrap();
    let file = document("valid.manjoql", FRIENDS);
    let output = manjo(&["validate", file.to_str().unwrap(), "--schema", schema]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let signature: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        signature["parameters"],
        json!([{"name": "id", "kind": "node_id"}])
    );

    let file = document("invalid.manjoql", "find p: User\nshow q.name\n");
    let output = manjo(&["validate", file.to_str().unwrap(), "--schema", schema]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        text(&output.stderr).starts_with("MANJO-Q1004 line 2, col 6"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn control_characters_do_not_reach_the_terminal() {
    let source = "write\n  add d: User\n  set d.name = $name\n  show d.name\nend\n";
    let output = run(
        &document("escape.manjoql", source),
        &["--param", "name=a\u{1b}[2J\nb"],
    );
    let printed = text(&output.stdout);
    assert!(!printed.contains('\u{1b}'), "{printed:?}");
    assert!(printed.contains("a\\u{1b}[2J\\nb"), "{printed:?}");
}

#[test]
fn wrong_usage_says_how_to_use_it() {
    for args in [
        vec!["run"],
        vec!["run", "x.manjoql"],
        vec!["validate", "x.manjoql"],
        vec!["run", "x.manjoql", "--fixture", ".", "--param", "noequals"],
        vec!["run", "x.manjoql", "--fixture", ".", "--colour"],
        vec!["explode"],
    ] {
        let output = manjo(&args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(text(&output.stderr).contains("usage:"), "{args:?}");
    }
    let missing = run(Path::new("no-such-file.manjoql"), &[]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(text(&missing.stderr).contains("no-such-file.manjoql"));
    assert!(manjo(&["--help"]).status.success());
    assert!(text(&manjo(&["--version"]).stdout).starts_with("manjo "));
}

const BEFORE: &str = r#"{"format":1,"nodeTypes":{"User":{"properties":{"name":{"kind":"string"},"age":{"kind":"int","optional":true}}}},"relationshipTypes":{}}"#;
const AFTER: &str = r#"{"format":1,"nodeTypes":{"User":{"properties":{"name":{"kind":"string","unique":true},"years":{"kind":"int","optional":true}}}},"relationshipTypes":{}}"#;

#[test]
fn schema_diff_lists_the_steps_and_what_to_check() {
    let before = document("before.json", BEFORE);
    let after = document("after.json", AFTER);
    let (before, after) = (before.to_str().unwrap(), after.to_str().unwrap());
    let output = manjo(&["schema", "diff", after, "--from", before]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "add_property User.years int optional\n\
         drop_property User.age  (loses data if any node has it)\n\
         create_index User.name unique\n"
    );
    assert!(
        text(&output.stderr).contains("rename_property"),
        "{}",
        text(&output.stderr)
    );
    let same = manjo(&["schema", "diff", before, "--from", before]);
    assert_eq!(text(&same.stdout), "no changes\n");
}

#[test]
fn migrate_generate_writes_a_file_with_its_checksum() {
    let before = document("g-before.json", BEFORE);
    let after = document("g-after.json", AFTER);
    let (before, after) = (before.to_str().unwrap(), after.to_str().unwrap());
    let args = ["migrate", "generate", after, "--from", before];
    let mut all = args.to_vec();
    all.extend(["--name", "years", "--number", "2", "--epoch", "1"]);
    let output = manjo(&all);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let file: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        (&file["number"], &file["expected_epoch"], &file["name"]),
        (&json!(2), &json!(1), &json!("years"))
    );
    assert!(file["checksum"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(file["steps"].as_array().unwrap().len(), 3);
    assert_eq!(manjo(&args).status.code(), Some(1), "a name is needed");
}

/// A path command on the fixture of RFC-0007.
fn paths(command: &str, args: &[&str]) -> Output {
    paths_on("paths", command, args)
}
fn paths_on(fixture: &str, command: &str, args: &[&str]) -> Output {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/corpus");
    let fixture = corpus.join(fixture);
    let mut all = vec![command, "--fixture", fixture.to_str().unwrap()];
    all.extend(args);
    manjo(&all)
}

#[test]
fn reach_prints_what_was_found_and_how() {
    let made = ["--step", "in:CONSUMES", "--step", "out:PRODUCES"];
    let mut args = vec!["--start", "Material.name=ore", "--max-depth", "4"];
    args.extend(made);
    args.extend(["--finish", "in:NEEDS", "--show", "Material.name"]);
    let output = paths("reach", &args);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "depth  node  type      position  shown       path edges\n\
         -----  ----  --------  --------  ----------  ----------\n\
         1      4     Process   1                     1\n\
         1      5     Process   1                     2\n\
         1      9     Order     finish                10\n\
         2      2     Material  2         name=steel  1, 4\n\
         3      6     Process   1                     1, 4, 5\n\
         4      3     Material  2         name=wire   1, 4, 5, 6\n\
         \n\
         6 results\n\
         The search stopped at --max-depth 4; there may be more.\n"
    );
}

#[test]
fn reach_counts_and_shows_the_nearest() {
    let run = |nearest: &str| {
        let args = [
            "--start",
            "Material.name=ore",
            "--step",
            "in:CONSUMES",
            "--step",
            "out:PRODUCES",
            "--finish",
            "in:NEEDS",
            "--max-depth",
            "16",
            "--nearest",
            nearest,
        ];
        let output = paths("reach", &args);
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let by_depth = "3 at depth 1, 1 at depth 2, 1 at depth 3, 1 at depth 4, 2 at depth 5.";
    let some = run("2");
    assert!(
        some.contains(&format!("8 results, the nearest 2 are shown: {by_depth}")),
        "{some}"
    );
    assert!(run("0").contains(&format!("8 results, none is shown: {by_depth}")));
    assert!(run("50").ends_with("\n8 results\n"));
}

#[test]
fn reach_takes_the_short_form_and_gives_json() {
    let args = [
        "--start",
        "10",
        "--direction",
        "out",
        "--types",
        "MENTORS,REPORTS_TO",
    ];
    let mut args = args.to_vec();
    args.extend(["--max-depth", "5", "--format", "json"]);
    let output = paths("reach", &args);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let body: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(body["results"].as_array().unwrap().len(), 2);
    assert_eq!(body["complete"], json!(true));
}

#[test]
fn shortest_path_prints_the_way_or_says_there_is_none() {
    let steps = ["--step", "in:CONSUMES", "--step", "out:PRODUCES"];
    let run = |more: &[&str]| paths("shortest-path", &[&steps[..], more].concat());
    let there = run(&[
        "--start",
        "1",
        "--target",
        "Material.name=wire",
        "--max-depth",
        "8",
    ]);
    assert_eq!(
        text(&there.stdout),
        "hop  edge  type      node  type\n\
         ---  ----  --------  ----  --------\n\
         0                    1     Material\n\
         1    1     CONSUMES  4     Process\n\
         2    4     PRODUCES  2     Material\n\
         3    5     CONSUMES  6     Process\n\
         4    6     PRODUCES  3     Material\n\
         \n\
         4 hops\n"
    );
    let short = run(&["--start", "1", "--target", "3", "--max-depth", "2"]);
    assert!(short.status.success());
    assert_eq!(
        text(&short.stdout),
        "No path within 2 hops. A longer one may exist.\n"
    );
    let never = run(&["--start", "1", "--target", "10", "--max-depth", "9"]);
    assert_eq!(text(&never.stdout), "No path, however long.\n");
}

#[test]
fn a_condition_belongs_to_the_step_before_it() {
    let start = [
        "--start",
        "Service.key=identity",
        "--max-depth",
        "6",
        "--format",
        "json",
    ];
    let run = |more: &[&str]| paths_on("conditions", "reach", &[&start[..], more].concat());
    let prod = ["--step", "in:DEPENDS_ON", "--where", "e.environment = $env"];
    let own = ["--finish", "in:OWNS", "--where", "e.since >= $year"];
    let given = ["--param", "env=prod", "--param", "year=2025"];
    let output = run(&[&prod[..], &own, &given].concat());
    assert!(output.status.success(), "{}", text(&output.stderr));
    let body: Json = serde_json::from_slice(&output.stdout).unwrap();
    let found = body["results"].as_array().unwrap().iter();
    let found: Vec<&Json> = found.map(|one| &one["path"]["edges"]).collect();
    assert_eq!(
        found,
        [&json!(["2"]), &json!(["2", "3"]), &json!(["2", "7"])]
    );

    let output = run(&prod);
    let said = text(&output.stderr);
    assert!(
        said.contains("missing_parameter") || said.contains("`$env` was not sent"),
        "{said}"
    );
    let lost = run(&["--where", "e._id = \"1\"", "--step", "in:DEPENDS_ON"]);
    assert_eq!(lost.status.code(), Some(1));
    assert!(text(&lost.stderr).contains("comes after"));
    let twice = run(&[&prod[..], &["--where", "e._id = \"1\""]].concat());
    assert_eq!(twice.status.code(), Some(1));
}

#[test]
fn a_refused_path_request_says_why() {
    let args = ["--start", "1", "--step", "out:CONSUMES", "--max-depth", "2"];
    let output = paths("reach", &args);
    assert_eq!(output.status.code(), Some(2));
    let message = text(&output.stderr);
    assert!(message.contains("MANJO-Q2011"), "{message}");
    let unfinished = paths("reach", &["--start", "1"]);
    assert_eq!(
        unfinished.status.code(),
        Some(1),
        "steps and a depth are needed"
    );
}

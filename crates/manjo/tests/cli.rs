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

#[test]
fn a_long_result_says_how_to_go_on() {
    let source = "find p: User\nshow p._id\ntake 2\n";
    let first = run(&document("first.manjoql", source), &["--json"]);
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
    let next = run(&next, &["--json", "--param", &format!("c={cursor}")]);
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
        &["--json", "--param", "age=26", "--param", "name=George"],
    );
    let body: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(body["rows"], json!([{"p_id": "1"}]));
    let output = run(&file, &["--param", "age=old", "--param", "name=1"]);
    assert_eq!(output.status.code(), Some(1));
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
    assert_eq!(output.status.code(), Some(1));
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
        assert_eq!(output.status.code(), Some(2), "{args:?}");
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
    assert_eq!(manjo(&args).status.code(), Some(2), "a name is needed");
}

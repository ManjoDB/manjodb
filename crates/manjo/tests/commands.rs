//! The commands on a database, and an exit code for every way to end. The codes that
//! cannot come up yet are tested in `failure.rs`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value as Json, json};

const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {"User": {"properties": {"name": {"kind": "string", "unique": true}}}},
  "relationshipTypes": {"KNOWS": {"endpoints": [{"from": "User", "to": "User"}],
    "properties": {"since": {"kind": "int", "optional": true}}}}}"#;
const ADD: &str = "write\n  add u: User\n  set u.name = $name\n  show u._id\nend\n";
const FIND: &str = "find u: User\nshow u._id, u.name\n";

/// A folder for one test, where the program runs.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let place = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("commands")
            .join(name);
        let _ = std::fs::remove_dir_all(&place);
        std::fs::create_dir_all(&place).unwrap();
        let place = Self(place);
        place.write("schema.json", SCHEMA);
        place.write("add.manjoql", ADD);
        place.write("find.manjoql", FIND);
        place
    }
    /// With a database `db` that has two users.
    fn filled(name: &str) -> Self {
        let place = Self::new(name);
        place.ok("init --data-dir db");
        place.ok("schema push schema.json --data-dir db");
        place.ok("run add.manjoql --data-dir db --param name=Ann");
        place.ok("run add.manjoql --data-dir db --param name=Ben");
        place
    }
    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }
    fn run(&self, line: &str) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_manjo"));
        command.args(line.split(' ')).current_dir(&self.0);
        command.output().unwrap()
    }
    /// What it prints when all goes well.
    fn ok(&self, line: &str) -> String {
        let output = self.run(line);
        let said = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(0), "{line}\n{said}");
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }
    fn json(&self, line: &str) -> Json {
        serde_json::from_str(&self.ok(&format!("{line} --format json"))).unwrap()
    }
    /// What it says when it ends with this code.
    fn fails(&self, code: i32, line: &str) -> String {
        let output = self.run(line);
        let said = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(code), "{line}\n{said}");
        said
    }
    fn names(&self, folder: &str) -> Json {
        let page = self.json(&format!("run find.manjoql --data-dir {folder}"));
        let rows = page["rows"].as_array().unwrap().iter();
        rows.map(|row| row["u_name"].clone()).collect()
    }
}

#[test]
fn writes_are_kept_unless_they_are_tried_out() {
    let place = Place::filled("writes");
    let said = place.ok("run add.manjoql --data-dir db --param name=Cid");
    assert_eq!(said, "u_id\n----\n3\n\nUser: 1 created\n");
    let said = place.ok("run add.manjoql --data-dir db --param name=Dan --dry-run");
    assert!(
        said.ends_with("User: 1 created\nNothing was kept.\n"),
        "{said}"
    );
    let body = place.json("run add.manjoql --data-dir db --param name=Dan --dry-run");
    assert_eq!(body["commit_outcome"], "not_committed");
    assert_eq!(place.names("db"), json!(["Ann", "Ben", "Cid"]));
    let table = place.ok("run find.manjoql --data-dir db");
    assert_eq!(
        table,
        "u_id  u_name\n----  ------\n1     Ann\n2     Ben\n3     Cid\n\n3 rows\n"
    );

    // A profile measures a write, and undoes it unless it is told not to.
    let said = place.ok("profile add.manjoql --data-dir db --param name=Dan");
    assert!(said.contains("Nothing was kept."), "{said}");
    assert_eq!(place.names("db"), json!(["Ann", "Ben", "Cid"]));
    let body = place.json("profile add.manjoql --data-dir db --param name=Dan --commit");
    assert_eq!(body["result"]["commit_outcome"], "committed");
    assert_eq!(place.names("db"), json!(["Ann", "Ben", "Cid", "Dan"]));
    let body = place.json("profile find.manjoql --data-dir db");
    assert_eq!(body["result"]["rows"].as_array().unwrap().len(), 4);
    assert!(
        body["operators"][0]["counted"]["rows_out"].is_number(),
        "{body}"
    );
    let plan = place.json("explain find.manjoql --data-dir db");
    assert_eq!(plan["operators"][0]["counted"], Json::Null);
    assert!(
        place
            .ok("explain find.manjoql --data-dir db")
            .starts_with("read, schema")
    );
}

#[test]
fn paths_work_on_a_database() {
    let place = Place::filled("paths");
    let connect = "write\n  node a: User by name = \"Ann\"\n  node b: User by name = \"Ben\"\n  connect a through k: KNOWS to b\n  set k.since = 2020\nend\n";
    place.write("connect.manjoql", connect);
    place.ok("run connect.manjoql --data-dir db");
    let hop = "--data-dir db --start User.name=Ann --step out:KNOWS --max-depth 3";
    let found = place.json(&format!("reach {hop}"));
    assert_eq!(found["results"][0]["node"], "2");
    let table = place.ok(&format!("shortest-path {hop} --target User.name=Ben"));
    assert!(table.ends_with("1 hop\n"), "{table}");
    place.fails(
        3,
        "reach --data-dir db --start User.name=Zoe --step out:KNOWS --max-depth 3",
    );
    place.fails(
        2,
        "reach --data-dir db --start 1 --step out:HATES --max-depth 3",
    );
    place.fails(
        1,
        "reach --data-dir db --fixture db --start 1 --step out:KNOWS --max-depth 3",
    );
}

#[test]
fn a_schema_grows_by_migrations() {
    let place = Place::new("migrations");
    place.ok("init --data-dir db");
    place.write("empty.json", r#"{"format": 1}"#);
    let grown = SCHEMA.replace(
        "\"unique\": true}}",
        "\"unique\": true}, \"age\": {\"kind\": \"int\", \"optional\": true}}",
    );
    place.write("grown.json", &grown);
    std::fs::create_dir(place.0.join("migrations")).unwrap();
    let first = place
        .ok("migrate generate schema.json --from empty.json --name first --number 1 --epoch 0");
    place.write("migrations/10-first.json", &first);
    let second =
        place.ok("migrate generate grown.json --from schema.json --name age --number 2 --epoch 1");
    // By number, and not by name.
    place.write("migrations/02-age.json", &second);
    assert_eq!(
        place.ok("migrate apply migrations --data-dir db"),
        "1 applied\n2 applied\n"
    );
    let again = place.json("migrate apply migrations --data-dir db");
    assert_eq!(again["catalog_epoch"], 2);
    assert_eq!(
        again["migrations"][1],
        json!({"number": 2, "applied": false})
    );
    let pulled = place.ok("schema pull --data-dir db");
    place.write("pulled.json", &pulled);
    assert_eq!(
        place.ok("schema diff grown.json --from pulled.json"),
        "no changes\n"
    );
    // One that was changed after it was applied.
    place.write(
        "migrations/02-age.json",
        &second.replace("\"age\"", "\"old\""),
    );
    let said = place.fails(3, "migrate apply migrations --data-dir db");
    assert!(said.contains("02-age.json"), "{said}");
}

#[test]
fn copies_are_made_checked_and_used() {
    let place = Place::filled("copies");
    let said = place.ok("backup create safe --data-dir db");
    assert!(said.starts_with("backed up: 2 nodes and 0 edges"), "{said}");
    assert!(said.contains("Not verified yet"), "{said}");
    place.ok("backup create safe2 --data-dir db --verify");
    place.ok("run add.manjoql --data-dir db --param name=Cid");
    place.ok("backup verify safe");
    let manifest = place.json("backup verify safe --quick");
    assert_eq!(
        (&manifest["kind"], &manifest["counts"]["nodes"]["User"]),
        (&json!("backup"), &json!(2))
    );
    place.ok("backup restore safe --to back");
    assert_eq!(place.names("back"), json!(["Ann", "Ben"]));
    place.ok("export text --data-dir db");
    place.ok("import --from-export text --data-dir moved");
    assert_eq!(place.names("moved"), place.names("db"));
    // An export is also what `--fixture` takes.
    let page = place.json("run find.manjoql --fixture text");
    assert_eq!(page["rows"].as_array().unwrap().len(), 3);
    // Nothing is written over.
    place.fails(8, "backup create safe --data-dir db");
    place.fails(8, "backup restore safe --to back");
    place.fails(8, "import --from-export text --data-dir back");
    assert_eq!(place.names("back"), json!(["Ann", "Ben"]));

    // Damage has an exit code of its own.
    let path = place.0.join("safe/entries.bin");
    let mut bytes = std::fs::read(&path).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    place.fails(7, "backup verify safe --quick");
    place.fails(7, "backup verify safe");
    place.fails(7, "backup restore safe --to never");
    std::fs::remove_file(place.0.join("safe2/manifest.json")).unwrap();
    place.fails(7, "backup verify safe2");
    place.write("text/data.jsonl", "{}\n");
    place.fails(7, "import --from-export text --data-dir never");
    place.fails(1, "backup verify nowhere");
}

#[test]
fn a_check_finds_damage_and_repairs_what_it_can() {
    use manjo_engine::Database;
    use manjo_graph::store::{Read as _, Store as _, Write as _};
    let place = Place::filled("check");
    let said = place.ok("check --data-dir db");
    assert!(said.contains("Not checked: "), "{said}");
    let report = place.json("check --data-dir db --full");
    assert_eq!(
        (&report["sound"], &report["checked"]["nodes"]),
        (&json!(true), &json!(2))
    );
    let said = place.ok("check --data-dir db --rebuild-derived");
    assert!(said.contains("nothing was changed"), "{said}");
    let damage = |family: u8| {
        let db = Database::open(place.0.join("db")).unwrap();
        let key = {
            let read = db.store().read().unwrap();
            let mut all = read.range(&[family], Some(&[family + 1])).unwrap();
            all.next().unwrap().unwrap().0.as_ref().to_vec()
        };
        db.store().write(|write| write.delete(&key)).unwrap();
    };
    damage(7);
    let output = place.run("check --data-dir db --full --format json");
    assert_eq!(output.status.code(), Some(7));
    let report: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["can_be_rebuilt"], json!(true));
    assert_eq!(report["problems"][0]["kind"], "index");
    assert_eq!(report["problems"][0]["node"], "1");
    place.fails(7, "check --data-dir db");
    let said = place.ok("check --data-dir db --rebuild-derived");
    assert!(said.contains("data.damaged-1.redb"), "{said}");
    place.ok("check --data-dir db --full");
    // A record comes back only from a backup.
    damage(3);
    let output = place.run("check --data-dir db --full");
    assert_eq!(output.status.code(), Some(7));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Restore a backup")
    );
    place.fails(7, "check --data-dir db --rebuild-derived");
}

#[test]
fn every_end_has_its_exit_code() {
    let place = Place::filled("codes");
    // 1: the command, or a file.
    let said = place.fails(1, "run find.manjoql");
    assert!(said.contains("usage:"), "{said}");
    for line in [
        "run none.manjoql --data-dir db",
        "run find.manjoql --data-dir nowhere",
        "run find.manjoql --data-dir db --format xml",
        "run find.manjoql --data-dir db --dry-run",
        "profile find.manjoql --data-dir db --commit",
        "init --data-dir db",
        "backup",
        "backup create safe",
        "import text --data-dir new",
        "check",
        "load db --data-dir db",
    ] {
        place.fails(1, line);
    }
    assert!(!place.0.join("nowhere").exists());
    // 2: the document, the schema, or a parameter.
    place.write("wrong.manjoql", "find u: User\nshow v.name\n");
    let said = place.fails(2, "run wrong.manjoql --data-dir db");
    assert!(said.starts_with("MANJO-Q1004 line 2, col 6: "), "{said}");
    place.fails(2, "explain wrong.manjoql --data-dir db");
    place.fails(2, "run add.manjoql --data-dir db");
    place.write("wrong.json", "{}");
    place.fails(2, "schema push wrong.json --data-dir db");
    // 3: what is there.
    place.fails(3, "run add.manjoql --data-dir db --param name=Ann");
    let output = place.run("run add.manjoql --data-dir db --param name=Ann --format json");
    assert_eq!(output.status.code(), Some(3));
    let error: Json = serde_json::from_slice(&output.stderr).unwrap();
    let error = &error["error"];
    assert_eq!(
        json!([
            error["name"],
            error["category"],
            error["commit_outcome"],
            error["spans"][0]["start"]["line"]
        ]),
        json!(["unique_violation", "constraint", "not_committed", 3])
    );
    // 5: a budget. The rows of a read may have 10 MiB.
    std::fs::create_dir(place.0.join("long")).unwrap();
    place.write("long/schema.json", SCHEMA);
    let mut lines = "{\"next_node_id\": 201, \"next_edge_id\": 1}\n".to_owned();
    for n in 1..=200 {
        let name = format!("{n} {}", "long ".repeat(12_000));
        let node = json!({"node": n.to_string(), "type": "User", "properties": {"name": name}});
        lines += &format!("{node}\n");
    }
    place.write("long/data.jsonl", &lines);
    let said = place.fails(1, "load long --data-dir db");
    assert!(said.contains("holds data already"), "{said}");
    place.write("long.manjoql", "find u: User\nshow u.name\ntake 1000\n");
    place.write("unindexed.json", &SCHEMA.replace(", \"unique\": true", ""));
    std::fs::copy(
        place.0.join("unindexed.json"),
        place.0.join("long/schema.json"),
    )
    .unwrap();
    place.ok("load long --data-dir longdb");
    let said = place.fails(5, "run long.manjoql --data-dir longdb");
    assert!(said.contains("MANJO-Q4001"), "{said}");
    // 7: see the tests of copies and of `check`. 8: another program has it.
    let open = manjo_engine::Database::open(place.0.join("db")).unwrap();
    let said = place.fails(8, "run find.manjoql --data-dir db");
    assert!(said.contains("another program"), "{said}");
    drop(open);
    // 0
    assert!(place.ok("--help").contains("exit codes:"));
}

/// I12 for the commands: those that can change a database, and all others, by what
/// `--help` lists.
#[test]
fn only_the_listed_commands_change_a_database() {
    const CHANGE: [&str; 7] = [
        // For those who have a login that may write.
        "serve",
        "run",
        "profile",
        "schema push",
        "migrate apply",
        "load",
        "check",
    ];
    // They make a new one.
    const MAKE: [&str; 3] = ["init", "backup restore", "import"];
    // Neither opens a database.
    const APART: [&str; 6] = [
        "validate",
        "schema diff",
        "migrate generate",
        "token create",
        "token list",
        "token revoke",
    ];
    const READ: [&str; 8] = [
        "explain find.manjoql --data-dir db",
        "reach --data-dir db --start 1 --step out:KNOWS --max-depth 3",
        "shortest-path --data-dir db --start 1 --target 2 --step out:KNOWS --max-depth 3",
        "schema pull --data-dir db",
        "backup create safe --data-dir db",
        "backup verify safe",
        "export text --data-dir db",
        // It waits for requests, and its own tests show that none of them writes.
        "mcp",
    ];
    let place = Place::filled("ways");
    let help = place.ok("--help");
    let command = |line: &str| -> String {
        let words: Vec<&str> = line.split(' ').collect();
        let groups = ["schema", "migrate", "backup", "token"];
        let count = if groups.contains(&words[0]) { 2 } else { 1 };
        words[..count].join(" ")
    };
    let mut shown: Vec<String> = help
        .lines()
        .filter_map(|line| line.strip_prefix("  manjo "))
        .filter(|line| !line.starts_with("--"))
        .map(command)
        .collect();
    let mut listed: Vec<String> = [&CHANGE[..], &MAKE, &APART]
        .concat()
        .iter()
        .map(|c| (*c).to_owned())
        .collect();
    listed.extend(READ.map(command));
    for all in [&mut shown, &mut listed] {
        all.sort();
        all.dedup();
    }
    assert_eq!(shown, listed);

    let content = |n: usize| {
        place.ok(&format!("export before-{n} --data-dir db"));
        std::fs::read(place.0.join(format!("before-{n}/data.jsonl"))).unwrap()
    };
    let before = content(0);
    for (n, line) in READ.iter().enumerate().filter(|(_, line)| **line != "mcp") {
        place.ok(line);
        assert_eq!(content(n + 1), before, "{line}");
    }
    // These change it only when they are told to.
    for (n, line) in [
        "run find.manjoql --data-dir db",
        "run add.manjoql --data-dir db --param name=Eve --dry-run",
        "profile add.manjoql --data-dir db --param name=Eve",
        "check --data-dir db --full",
    ]
    .iter()
    .enumerate()
    {
        place.ok(line);
        assert_eq!(content(n + 20), before, "{line}");
    }
}

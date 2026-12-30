//! `manjo load` and `manjo mcp`, as an agent host uses them: a process, and a
//! conversation over its standard input and output.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use serde_json::{Value as Json, json};

fn manjo(arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_manjo"))
        .args(arguments)
        .output()
        .unwrap()
}

/// A dataset folder, and a new database made from it.
fn loaded(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("mcp")
        .join(name);
    let _ = std::fs::remove_dir_all(&folder);
    let dataset = folder.join("dataset");
    std::fs::create_dir_all(&dataset).unwrap();
    let schema = include_str!("../../../spec/corpus/schemas/d1-dependency-impact.json");
    std::fs::write(dataset.join("schema.json"), schema).unwrap();
    let data = include_str!("../../../spec/corpus/tasks/d1.data.jsonl");
    std::fs::write(dataset.join("data.jsonl"), data).unwrap();
    std::fs::write(folder.join("guide.md"), "Edges point from the consumer.").unwrap();
    let database = folder.join("database");
    let done = manjo(&[
        "load",
        dataset.to_str().unwrap(),
        "--data-dir",
        database.to_str().unwrap(),
    ]);
    let said = String::from_utf8(done.stdout).unwrap();
    assert!(
        said.starts_with("6 nodes and 7 edges"),
        "{said}{:?}",
        String::from_utf8(done.stderr)
    );
    folder
}

/// A client that sends lines and reads lines.
struct Client {
    program: Child,
    answers: BufReader<ChildStdout>,
    next: u64,
    /// What each request of the current protocol carries.
    meta: Option<Json>,
}

impl Client {
    fn new(folder: &Path, meta: Option<Json>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_manjo"));
        command
            .arg("mcp")
            .arg("--data-dir")
            .arg(folder.join("database"));
        command.arg("--guide").arg(folder.join("guide.md"));
        let mut program = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let answers = BufReader::new(program.stdout.take().unwrap());
        Self {
            program,
            answers,
            next: 1,
            meta,
        }
    }

    fn send(&mut self, message: &Json) {
        let input = self.program.stdin.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
    }

    fn ask(&mut self, method: &str, mut params: Json) -> Json {
        if let Some(meta) = &self.meta {
            params["_meta"] = meta.clone();
        }
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(
                self.answers.read_line(&mut line).unwrap() > 0,
                "it ended at {method}"
            );
            let answer: Json = serde_json::from_str(&line).unwrap();
            if answer["id"] == id {
                assert_eq!(answer["error"], Json::Null, "{method}: {answer}");
                return answer["result"].clone();
            }
        }
    }

    fn call(&mut self, name: &str, arguments: Json) -> Json {
        self.ask("tools/call", json!({"name": name, "arguments": arguments}))
    }

    /// What a client of the older protocol says first.
    fn greet(&mut self) -> Json {
        let client = json!({"name": "test", "version": "1"});
        let hello = self.ask(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client}),
        );
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        hello
    }

    /// Lists the tools and calls all five.
    fn uses_every_tool(&mut self) {
        let tools = self.ask("tools/list", json!({}))["tools"].clone();
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        let wanted = [
            "describe_schema",
            "find_nodes",
            "run_read_query",
            "reach",
            "shortest_path",
        ];
        assert_eq!(names, wanted);
        for tool in tools.as_array().unwrap() {
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
            assert!(tool["outputSchema"]["required"].is_array());
            // What a schema refers to has to be in it.
            let refers = tool["inputSchema"].to_string().contains("#/$defs/place");
            assert_eq!(refers, tool["inputSchema"]["$defs"]["place"].is_object());
        }
        let schema = self.call("describe_schema", json!({}));
        assert_eq!(
            schema["structuredContent"]["guide"],
            "Edges point from the consumer."
        );
        // Older clients read only the text.
        let text = schema["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Json>(text).unwrap(),
            schema["structuredContent"]
        );
        let found = self.call("find_nodes", json!({"text": "identity"}));
        assert_eq!(
            found["structuredContent"]["candidates"][0]["keys"]["key"],
            "identity"
        );
        let rows = self.call("run_read_query", json!({"mql": "find t: Team\nshow t.key"}));
        assert_eq!(
            rows["structuredContent"]["rows"].as_array().unwrap().len(),
            2
        );
        let start = json!({"type": "Service", "key": "key", "value": "identity"});
        let steps = json!([{"direction": "in", "types": ["DEPENDS_ON"]}]);
        let request = json!({"start": start, "steps": steps, "max_depth": 6});
        let reached = self.call("reach", request.clone());
        assert!(reached["structuredContent"]["total"].as_u64() > Some(0));
        let mut request = request;
        request["target"] = json!({"id": reached["structuredContent"]["results"][0]["node"]});
        let path = self.call("shortest_path", request);
        assert_eq!(path["structuredContent"]["outcome"], "found");
        // An error is something for the agent to read, and not a broken connection.
        let wrong = self.call("run_read_query", json!({"mql": "select 1"}));
        assert_eq!(wrong["isError"], true);
        let text = wrong["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Json>(text).unwrap()["error"]["line"],
            1
        );
    }

    /// The program ends when the client closes its input.
    fn leaves(mut self) {
        drop(self.program.stdin.take());
        assert!(self.program.wait().unwrap().success());
    }
}

#[test]
fn a_client_of_today_uses_every_tool() {
    let folder = loaded("today");
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let mut client = Client::new(&folder, Some(meta));
    let found = client.ask("server/discover", json!({}));
    let versions = found["supportedVersions"].as_array().unwrap();
    assert!(versions.contains(&json!("2026-07-28")), "{found}");
    assert!(
        found["instructions"]
            .as_str()
            .unwrap()
            .contains("describe_schema")
    );
    client.uses_every_tool();
    client.leaves();
}

#[test]
fn an_older_client_uses_every_tool() {
    let folder = loaded("older");
    let mut client = Client::new(&folder, None);
    let hello = client.greet();
    assert_eq!(hello["protocolVersion"], "2025-06-18");
    assert_eq!(hello["serverInfo"]["name"], "manjodb");
    client.uses_every_tool();
    client.leaves();
}

#[test]
fn it_does_not_make_or_share_a_database() {
    let folder = loaded("alone");
    let missing = folder.join("nothing");
    let done = manjo(&["mcp", "--data-dir", missing.to_str().unwrap()]);
    assert!(!done.status.success() && !missing.exists());
    assert!(
        done.stdout.is_empty(),
        "standard output belongs to the protocol"
    );
    // One program at a time, so two agents cannot start it on the same folder.
    let mut first = Client::new(&folder, None);
    first.greet();
    let second = manjo(&[
        "mcp",
        "--data-dir",
        folder.join("database").to_str().unwrap(),
    ]);
    let said = String::from_utf8(second.stderr).unwrap();
    assert!(said.contains("another program"), "{said}");
    first.leaves();
    // And a dataset never goes into a database that is in use.
    let dataset = folder.join("dataset");
    let again = manjo(&[
        "load",
        dataset.to_str().unwrap(),
        "--data-dir",
        folder.join("database").to_str().unwrap(),
    ]);
    let said = String::from_utf8(again.stderr).unwrap();
    assert!(said.contains("not a new database"), "{said}");
}

#[test]
fn a_dataset_with_a_mistake_is_refused_with_its_line() {
    let folder = loaded("mistake");
    let data = folder.join("dataset").join("data.jsonl");
    let mut text = std::fs::read_to_string(&data).unwrap();
    let lines = text.lines().count();
    text += "{\"edge\":\"99\",\"type\":\"OWNS\",\"from\":\"77\",\"to\":\"1\"}\n";
    std::fs::write(&data, text).unwrap();
    let (dataset, other) = (folder.join("dataset"), folder.join("other"));
    let done = manjo(&[
        "load",
        dataset.to_str().unwrap(),
        "--data-dir",
        other.to_str().unwrap(),
    ]);
    let said = String::from_utf8(done.stderr).unwrap();
    let place = format!("line {}: no node 77", lines + 1);
    assert!(!done.status.success() && said.contains(&place), "{said}");
}

#[test]
fn a_database_can_be_made_and_used_from_the_command_line() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("mcp")
        .join("made");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = |name: &str, text: &str| {
        std::fs::write(folder.join(name), text).unwrap();
        folder.join(name).to_str().unwrap().to_owned()
    };
    let schema = r#"{"format":1,"nodeTypes":{"Team":{"properties":{"key":{"kind":"string","unique":true}}}},"relationshipTypes":{}}"#;
    let schema = file("schema.json", schema);
    let add = file(
        "add.manjoql",
        "write\n  add t: Team\n  set t.key = $key\nend",
    );
    let list = file("list.manjoql", "find t: Team\nshow t.key");
    let database = folder.join("database").to_str().unwrap().to_owned();
    let run = |arguments: &[&str]| {
        let all = [arguments, &["--data-dir", &database]].concat();
        let done = manjo(&all);
        let said = String::from_utf8([done.stdout, done.stderr].concat()).unwrap();
        (done.status.success(), said)
    };
    let (worked, said) = run(&["run", &list]);
    assert!(!worked && said.contains("holds no database"), "{said}");
    assert!(
        !Path::new(&database).exists(),
        "a mistyped folder stays away"
    );
    assert!(run(&["init"]).0);
    assert!(!run(&["init"]).0, "never over one that is there");
    assert_eq!(
        run(&["schema", "push", &schema]),
        (true, "the schema has changed\n".into())
    );
    assert_eq!(
        run(&["schema", "push", &schema]),
        (true, "no changes\n".into())
    );
    let (worked, said) = run(&["run", &add, "--param", "key=payments"]);
    assert!(worked, "{said}");
    let (worked, said) = run(&["run", &list]);
    assert!(
        worked && said.contains("payments") && said.contains("1 row"),
        "{said}"
    );
}

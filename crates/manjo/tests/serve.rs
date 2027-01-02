//! `manjo serve` and `manjo token`, as a program of its own that can be killed.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value as Json, json};

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let place = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("serve")
            .join(name);
        let _ = std::fs::remove_dir_all(&place);
        std::fs::create_dir_all(&place).unwrap();
        let schema =
            r#"{"format": 1, "nodeTypes": {"User": {"properties": {"name": {"kind": "string"}}}}}"#;
        std::fs::write(place.join("schema.json"), schema).unwrap();
        let place = Self(place);
        place.ok("init --data-dir db");
        place.ok("schema push schema.json --data-dir db");
        place
    }
    fn command(&self, line: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_manjo"));
        command.args(line.split(' ')).current_dir(&self.0);
        command
    }
    fn run(&self, line: &str) -> Output {
        self.command(line).output().unwrap()
    }
    fn ok(&self, line: &str) -> String {
        let output = self.run(line);
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{line}\n{said}");
        String::from_utf8(output.stdout).unwrap()
    }
    fn fails(&self, line: &str) -> String {
        let output = self.run(line);
        assert!(!output.status.success(), "{line}");
        String::from_utf8(output.stderr).unwrap()
    }
    fn token(&self) -> String {
        let token = std::fs::read_to_string(self.0.join("db/admin.token"));
        token.unwrap().trim().to_owned()
    }
    fn serve(&self) -> Serving {
        let mut command = self.command("serve --data-dir db --port 0");
        let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
        let mut log = BufReader::new(child.stderr.take().unwrap());
        let mut first = String::new();
        log.read_line(&mut first).unwrap();
        let port = first
            .trim()
            .rsplit(':')
            .next()
            .and_then(|port| port.parse().ok());
        let port = port.unwrap_or_else(|| panic!("{first}"));
        // Somebody has to read the log, or the server would wait for that.
        std::thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
        Serving { child, port }
    }
}

struct Serving {
    child: Child,
    port: u16,
}
impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The status and the body, or `None` if the server has gone.
fn ask(port: u16, token: &str, method: &str, path: &str, body: &Json) -> Option<(u16, Json)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .ok()?;
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all((head + &body).as_bytes()).ok()?;
    let mut text = String::new();
    stream.read_to_string(&mut text).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, serde_json::from_str(body).ok()?))
}

fn request(n: u64) -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let time = format!("{:012x}", since.as_millis());
    format!("{}-{}-7cc3-9d1e-{n:012x}", &time[..8], &time[8..])
}

#[test]
fn a_new_database_can_be_served_at_once() {
    let place = Place::new("new");
    let serving = place.serve();
    let add = json!({"request_id": request(1), "params": {"name": "Ann"},
        "mql": "write\n  add u: User\n  set u.name = $name\nend"});
    let token = place.token();
    let (status, receipt) = ask(serving.port, &token, "POST", "/v1/write", &add).unwrap();
    assert_eq!(
        (status, &receipt["commit_outcome"]),
        (200, &json!("committed"))
    );

    // Logins change while it runs.
    let reader = place.ok("token create web --role reader --data-dir db");
    let reader = reader.trim();
    assert!(reader.starts_with("manjo_") && reader.len() == 49);
    let find = json!({"mql": "find u: User\nshow u.name"});
    std::thread::sleep(Duration::from_secs(1));
    let found = ask(serving.port, reader, "POST", "/v1/query", &find).unwrap();
    assert_eq!(
        (found.0, &found.1["rows"]),
        (200, &json!([{"u_name": "Ann"}]))
    );
    assert_eq!(
        ask(serving.port, reader, "POST", "/v1/write", &add)
            .unwrap()
            .0,
        403
    );
    let listed = place.ok("token list --data-dir db");
    assert!(
        listed.contains("admin  admin   valid") && listed.contains("web    reader  valid"),
        "{listed}"
    );
    place.ok("token revoke web --data-dir db");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        ask(serving.port, reader, "POST", "/v1/query", &find)
            .unwrap()
            .0,
        401
    );
    assert!(
        place
            .fails("token create web --role reader --data-dir db")
            .contains("only once")
    );
    assert!(
        place
            .fails("token create x --role king --data-dir db")
            .contains("--role")
    );

    // Nobody else can use it meanwhile.
    std::fs::write(place.0.join("find.manjoql"), "find u: User\nshow u.name\n").unwrap();
    assert!(
        place
            .fails("run find.manjoql --data-dir db")
            .contains("another program")
    );
    assert!(
        place
            .fails("serve --data-dir db --port 0")
            .contains("another program")
    );
    drop(serving);
    assert!(place.ok("run find.manjoql --data-dir db").contains("Ann"));

    // A backup has no logins.
    place.ok("backup create safe --data-dir db");
    place.ok("backup restore safe --to other");
    assert!(!place.0.join("other/tokens.json").exists());
    assert!(!place.0.join("other/admin.token").exists());
    assert!(
        place
            .ok("token list --data-dir other")
            .trim_end()
            .ends_with("-----")
    );
}

#[test]
fn a_server_needs_a_database_and_a_port() {
    let place = Place::new("needs");
    assert!(
        place
            .fails("serve --data-dir nothing")
            .contains("holds no database")
    );
    assert!(
        place
            .fails("serve --data-dir db --port 99999")
            .contains("--port")
    );
    assert!(place.fails("serve").contains("--data-dir"));
    // There is no way to let other computers in.
    assert!(
        place
            .fails("serve --data-dir db --listen 0.0.0.0:7421")
            .contains("unknown option")
    );
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let said = place.fails(&format!("serve --data-dir db --port {port}"));
    assert!(said.contains(&format!("port {port}")), "{said}");
}

/// Programs write without a pause, and the server is killed again and again.
#[test]
fn what_was_confirmed_survives_a_kill() {
    let place = Place::new("killed");
    let token = place.token();
    let (number, confirmed) = (AtomicU64::new(0), Mutex::new(Vec::new()));
    let unsure: Mutex<Vec<Json>> = Mutex::new(Vec::new());
    for round in 0..12_u64 {
        let mut serving = place.serve();
        let port = serving.port;
        // Those whose answer was lost are sent again, to the new server.
        for add in unsure.lock().unwrap().drain(..) {
            let (status, receipt) = ask(port, &token, "POST", "/v1/write", &add).unwrap();
            assert_eq!(status, 200, "{receipt}");
            confirmed
                .lock()
                .unwrap()
                .push(add["params"]["name"].clone());
        }
        let gone = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !gone.load(Ordering::Relaxed) {
                        let n = number.fetch_add(1, Ordering::Relaxed);
                        let add = json!({"request_id": request(n), "params": {"name": format!("user-{n}")},
                            "mql": "write\n  add u: User\n  set u.name = $name\nend"});
                        match ask(port, &token, "POST", "/v1/write", &add) {
                            Some((200, _)) => confirmed.lock().unwrap().push(add["params"]["name"].clone()),
                            Some((status, error)) => panic!("{status} {error}"),
                            None => unsure.lock().unwrap().push(add),
                        }
                    }
                });
            }
            std::thread::sleep(Duration::from_millis(40 + round * 23));
            serving.child.kill().unwrap();
            serving.child.wait().unwrap();
            gone.store(true, Ordering::Relaxed);
        });
    }
    let serving = place.serve();
    for add in unsure.into_inner().unwrap() {
        assert_eq!(
            ask(serving.port, &token, "POST", "/v1/write", &add)
                .unwrap()
                .0,
            200
        );
        confirmed
            .lock()
            .unwrap()
            .push(add["params"]["name"].clone());
    }
    drop(serving);
    place.ok("check --full --data-dir db");
    place.ok("export text --data-dir db");
    let all = std::fs::read_to_string(place.0.join("text/data.jsonl")).unwrap();
    let mut there: Vec<Json> = all
        .lines()
        .map(|line| serde_json::from_str::<Json>(line).unwrap())
        .filter(|line| line["node"].is_string())
        .map(|line| line["properties"]["name"].clone())
        .collect();
    let mut confirmed = confirmed.into_inner().unwrap();
    for names in [&mut there, &mut confirmed] {
        names.sort_by_key(Json::to_string);
    }
    assert!(confirmed.len() > 100, "{}", confirmed.len());
    assert_eq!(there, confirmed, "each exactly once");
}

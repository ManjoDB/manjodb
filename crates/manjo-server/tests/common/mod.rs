//! A server on a folder of its own, and a small HTTP client that can also misbehave.
#![allow(dead_code, reason = "no test uses all of it")]

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use manjo_engine::{Database, Value};
use manjo_server::{Limits, Role, Server};
use serde_json::{Value as Json, json};
use tokio::sync::oneshot;

pub const SCHEMA: &str = r#"{"format": 1,
    "nodeTypes": {"Service": {"properties": {"name": {"kind": "string", "unique": true}}}},
    "relationshipTypes": {"CALLS": {"endpoints": [{"from": "Service", "to": "Service"}]}}}"#;

pub struct Place {
    pub folder: PathBuf,
    pub port: u16,
    pub reader: String,
    pub writer: String,
    pub log: Arc<Mutex<Vec<String>>>,
    stop: Option<oneshot::Sender<()>>,
    running: Option<JoinHandle<()>>,
}

impl Place {
    pub fn new(limits: Limits) -> Self {
        Self::with(limits, |db| {
            db.push(SCHEMA, false).unwrap();
            fill(db);
        })
    }

    /// On a new database that `make` has filled.
    pub fn with(limits: Limits, make: impl FnOnce(&Database)) -> Self {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "server-{}-{}",
            std::process::id(),
            NUMBER.fetch_add(1, Ordering::Relaxed)
        );
        let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let db = Database::open(&folder).unwrap();
        make(&db);
        drop(db);
        let reader = manjo_server::create(&folder, "reader", Role::Reader).unwrap();
        let writer = manjo_server::create(&folder, "writer", Role::Writer).unwrap();
        let mut place = Self {
            folder,
            port: 0,
            reader,
            writer,
            log: Arc::default(),
            stop: None,
            running: None,
        };
        place.start(limits);
        place
    }

    pub fn start(&mut self, limits: Limits) {
        let log = Arc::clone(&self.log);
        let log = Arc::new(move |line: &str| log.lock().unwrap().push(line.to_owned()));
        let server = Server::open(&self.folder, 0, limits, log).unwrap();
        self.port = server.port();
        let (stop, stopped) = oneshot::channel();
        self.stop = Some(stop);
        self.running = Some(std::thread::spawn(|| {
            server.run(async { drop(stopped.await) }).unwrap();
        }));
    }

    /// Asks it to stop, and waits until it has.
    pub fn stop(&mut self) {
        drop(self.stop.take());
        if let Some(running) = self.running.take() {
            running.join().unwrap();
        }
    }

    pub fn log(&self) -> String {
        self.log.lock().unwrap().join("\n")
    }

    pub fn get(&self, path: &str) -> (u16, Json) {
        self.send("GET", path, &self.writer, None)
    }
    pub fn post(&self, path: &str, body: &Json) -> (u16, Json) {
        self.send("POST", path, &self.writer, Some(&body.to_string()))
    }
    pub fn send(&self, method: &str, path: &str, token: &str, body: Option<&str>) -> (u16, Json) {
        let mut head = vec![
            format!("Host: 127.0.0.1:{}", self.port),
            format!("Authorization: Bearer {token}"),
        ];
        if body.is_some() {
            head.push("Content-Type: application/json".to_owned());
        }
        self.raw(method, path, &head, body.unwrap_or_default())
    }
    /// Exactly these headers, and the length.
    pub fn raw(&self, method: &str, path: &str, head: &[String], body: &str) -> (u16, Json) {
        read(self.open(method, path, head, body)).expect("an answer")
    }
    pub fn open(&self, method: &str, path: &str, head: &[String], body: &str) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(100)))
            .unwrap();
        let mut text = format!("{method} {path} HTTP/1.1\r\n");
        for line in head {
            text += &format!("{line}\r\n");
        }
        text += &format!(
            "Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(text.as_bytes()).unwrap();
        stream
    }
    /// As `post`, and leaves the answer to come.
    pub fn begin(&self, path: &str, body: &Json) -> TcpStream {
        let head = [
            format!("Host: localhost:{}", self.port),
            format!("Authorization: Bearer {}", self.writer),
            "Content-Type: application/json".to_owned(),
        ];
        self.open("POST", path, &head, &body.to_string())
    }
}

fn fill(db: &Database) {
    // `s0` calls `s1`, which calls `s2`, and so on. All call `hub`.
    db.write_tx(|tx| {
        let hub = tx.add_node("Service", [("name", Value::String("hub".into()))])?;
        let mut last = None;
        for n in 0..50 {
            let node = tx.add_node("Service", [("name", Value::String(format!("s{n}")))])?;
            tx.add_edge("CALLS", node, hub, [])?;
            if let Some(last) = last.replace(node) {
                tx.add_edge("CALLS", last, node, [])?;
            }
        }
        Ok(())
    })
    .unwrap();
}

impl Drop for Place {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// The status and the body, or `None` if the connection broke before.
pub fn read(mut stream: TcpStream) -> Option<(u16, Json)> {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8(bytes).unwrap();
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    assert!(!head.to_lowercase().contains("access-control"), "{head}");
    Some((
        status,
        serde_json::from_str(body).unwrap_or_else(|_| panic!("no JSON: {text}")),
    ))
}

/// A request ID for each number.
pub fn request(n: u64) -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let time = format!("{:012x}", since.as_millis());
    format!("{}-{}-7cc3-9d1e-{n:012x}", &time[..8], &time[8..])
}
pub fn add(id: &str, name: &str) -> Json {
    json!({"request_id": id, "params": {"name": name},
           "mql": "write\n  add s: Service\n  set s.name = $name\n  show s._id\nend"})
}

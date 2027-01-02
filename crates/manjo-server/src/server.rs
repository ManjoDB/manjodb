//! The door, the addresses, and the limits.

use std::collections::BTreeMap;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, Response, StatusCode, header};
use manjo_core::{parse_strict, value_from_json};
use manjo_engine::{Bounds, Database, Lookup, Memory, Options, Parameters, Stop, Within};
use serde_json::{Map, Value as Json, json};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

use crate::answer::{Answer, Fault};
use crate::logins::{Login, Logins, Role};

/// Where it listens, if nobody says otherwise.
pub const PORT: u16 = 7421;
const CAPABILITIES: &str = include_str!("../../../spec/capabilities.json");

/// The limits of a server (RFC-0012 §5).
#[derive(Clone, Debug)]
pub struct Limits {
    /// How long a request may take, if it does not say.
    pub usual_time: Duration,
    /// How long a request may ask for.
    pub most_time: Duration,
    /// The size of a body.
    pub body_bytes: usize,
    /// How many edges a read may look at, unless it only counts.
    pub examined_edges: u64,
    /// What searches along paths may use together.
    pub memory: usize,
    /// How many reads run at the same time.
    pub reads: usize,
    /// How many more may wait for that.
    pub waiting_reads: usize,
    /// How many searches that count all they reach run at the same time. They can take
    /// seconds, so they have places of their own, and others do not wait for them.
    pub counts: usize,
    /// How many more may wait for that.
    pub waiting_counts: usize,
    /// How many writes may run or wait.
    pub writes: usize,
    /// How long reads have when the server stops.
    pub last_call: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            usual_time: Duration::from_secs(10),
            most_time: Duration::from_secs(60),
            body_bytes: 8 << 20,
            examined_edges: Options::default().examined_edges,
            memory: 1 << 30,
            reads: 16,
            waiting_reads: 64,
            counts: 4,
            waiting_counts: 32,
            writes: 65,
            last_call: Duration::from_secs(5),
        }
    }
}

/// Takes each line of the log.
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// A server that is about to start.
pub struct Server {
    shared: Arc<Shared>,
    listener: std::net::TcpListener,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server").finish_non_exhaustive()
    }
}

struct Shared {
    db: Database,
    logins: Logins,
    limits: Limits,
    log: Log,
    port: u16,
    memory: Memory,
    reads: Places,
    counts: Places,
    writes: Arc<Semaphore>,
    /// Turns true when whatever still runs has to end.
    hurry: watch::Sender<bool>,
}

/// A number of places, and a line of those who wait for one.
struct Places {
    free: Arc<Semaphore>,
    waiting: AtomicUsize,
    most_waiting: usize,
}

impl Places {
    fn new(places: usize, most_waiting: usize) -> Self {
        Self {
            free: Arc::new(Semaphore::new(places)),
            waiting: AtomicUsize::new(0),
            most_waiting,
        }
    }

    /// Waits for a place until then. Whoever leaves the line makes room in it.
    async fn take(&self, until: Instant) -> Result<OwnedSemaphorePermit, Fault> {
        struct Waiting<'p>(&'p AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }
        if let Ok(place) = Arc::clone(&self.free).try_acquire_owned() {
            return Ok(place);
        }
        let before = self.waiting.fetch_add(1, Ordering::Relaxed);
        let _waiting = Waiting(&self.waiting);
        if before >= self.most_waiting {
            return Err(Fault::overloaded("too many requests like this are waiting"));
        }
        let place = Arc::clone(&self.free).acquire_owned();
        match tokio::time::timeout_at(until.into(), place).await {
            Ok(Ok(place)) => Ok(place),
            _ => Err(Fault::overloaded("others took all of the time")),
        }
    }
}

/// Why a server did not start, or ended badly.
pub type ServeError = Box<dyn std::error::Error + Send + Sync>;

impl Server {
    /// Opens the database in a folder, and takes the port. It can be 0 for any that is
    /// free. Only this computer can reach it.
    ///
    /// # Errors
    ///
    /// If there is no database, another program uses it or the port, or the logins
    /// cannot be read.
    pub fn open(folder: &Path, port: u16, limits: Limits, log: Log) -> Result<Self, ServeError> {
        if !folder.join("data.redb").is_file() {
            return Err(format!("{} holds no database", folder.display()).into());
        }
        let options = Options {
            read_time: limits.most_time,
            writer_wait: limits.most_time,
            write_time: limits.most_time,
            examined_edges: limits.examined_edges,
            ..Options::default()
        };
        let db = Database::open_with(folder, options)?;
        let logins = Logins::open(folder)?;
        let listener = std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
        let listener = listener.map_err(|error| format!("port {port}: {error}"))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let shared = Shared {
            db,
            logins,
            log,
            port,
            memory: Memory::new(limits.memory),
            reads: Places::new(limits.reads, limits.waiting_reads),
            counts: Places::new(limits.counts, limits.waiting_counts),
            writes: Arc::new(Semaphore::new(limits.writes)),
            hurry: watch::channel(false).0,
            limits,
        };
        Ok(Self {
            shared: Arc::new(shared),
            listener,
        })
    }

    /// Where it listens.
    pub fn port(&self) -> u16 {
        self.shared.port
    }

    /// Answers requests until `stop` is ready. Then it takes no new ones, lets those
    /// that run finish for a while, and closes the database.
    ///
    /// # Errors
    ///
    /// If the system refuses threads or the connection.
    pub fn run(self, stop: impl Future<Output = ()> + Send + 'static) -> Result<(), ServeError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let shared = Arc::clone(&self.shared);
        runtime.block_on(async move {
            let listener = TcpListener::from_std(self.listener)?;
            let app = Router::new()
                .fallback(handle)
                .with_state(Arc::clone(&shared));
            let last_call = shared.limits.last_call;
            let stopping = Arc::clone(&shared);
            let stop = async move {
                stop.await;
                (stopping.log)("stopping");
                tokio::spawn(async move {
                    tokio::time::sleep(last_call).await;
                    stopping.hurry.send_replace(true);
                });
            };
            axum::serve(listener, app)
                .with_graceful_shutdown(stop)
                .await?;
            Ok::<_, std::io::Error>(())
        })?;
        // Whatever still runs holds the database, which closes with the last of them.
        runtime.shutdown_timeout(Duration::from_secs(5));
        Ok(())
    }
}

/// Ends when the system asks the program to: Ctrl+C, and on Linux also `kill`.
pub async fn asked_to_stop() {
    let interrupted = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let ended = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut ended) => drop(ended.recv().await),
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let ended = std::future::pending::<()>();
    tokio::select! {
        () = interrupted => {}
        () = ended => {}
    }
}

/// What a request wants. Each has one address and one method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wish {
    Health,
    Capabilities,
    Schema,
    Query,
    Count,
    Validate,
    Explain,
    Reach,
    Shortest,
    Find,
    Write,
    Sync,
    Ask,
}

const ADDRESSES: [(&str, Method, Wish); 12] = [
    ("/v1/health", Method::GET, Wish::Health),
    ("/v1/capabilities", Method::GET, Wish::Capabilities),
    ("/v1/schema", Method::GET, Wish::Schema),
    ("/v1/query", Method::POST, Wish::Query),
    ("/v1/count", Method::POST, Wish::Count),
    ("/v1/validate", Method::POST, Wish::Validate),
    ("/v1/explain", Method::POST, Wish::Explain),
    ("/v1/paths/reach", Method::POST, Wish::Reach),
    ("/v1/paths/shortest", Method::POST, Wish::Shortest),
    ("/v1/nodes/find", Method::POST, Wish::Find),
    ("/v1/write", Method::POST, Wish::Write),
    ("/v1/sync", Method::POST, Wish::Sync),
];
/// What became of a write. The ID of the request follows.
const WRITES: &str = "/v1/writes/";

impl Wish {
    fn role(self) -> Role {
        match self {
            Self::Write | Self::Sync | Self::Ask => Role::Writer,
            _ => Role::Reader,
        }
    }

    /// Whether it can change data, and its errors say whether it has.
    fn writes(self) -> bool {
        matches!(self, Self::Write | Self::Sync)
    }

    fn address(self) -> &'static str {
        let found = ADDRESSES.iter().find(|(_, _, wish)| *wish == self);
        found.map_or("/v1/writes/…", |(address, _, _)| address)
    }

    /// Finds it by address and method. `Err` says whether there is such an address.
    fn of(method: &Method, path: &str) -> Result<Self, bool> {
        let found = match path.strip_prefix(WRITES) {
            Some(id) if !id.is_empty() && !id.contains('/') => Some((Method::GET, Self::Ask)),
            _ => {
                let found = ADDRESSES.iter().find(|(address, _, _)| *address == path);
                found.map(|(_, method, wish)| (method.clone(), *wish))
            }
        };
        match found {
            Some((right, wish)) if right == *method => Ok(wish),
            Some(_) => Err(true),
            None => Err(false),
        }
    }
}

/// Stops the work if nobody waits for it any more. The HTTP library drops whatever
/// handles a request when its connection ends.
struct Leaving(Stop);
impl Drop for Leaving {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Writes the line of a request, also of one whose client has gone.
struct Line {
    shared: Arc<Shared>,
    began: Instant,
    address: &'static str,
    label: String,
    /// Whether it is about a write.
    writes: bool,
    said: bool,
}

impl Line {
    fn say(&mut self, status: &str, error: Option<&str>) {
        self.said = true;
        let took = self.began.elapsed().as_millis();
        let error = error.map_or(String::new(), |name| format!(" {name}"));
        let (address, label) = (self.address, &self.label);
        (self.shared.log)(&format!(
            "{} {address} {label} {status}{error} {took}ms",
            time()
        ));
    }
}
impl Drop for Line {
    fn drop(&mut self) {
        if !self.said {
            self.say("gone", None);
        }
    }
}

async fn handle(State(shared): State<Arc<Shared>>, request: Request<Body>) -> Response<Body> {
    let mut line = Line {
        shared: Arc::clone(&shared),
        began: Instant::now(),
        address: "unknown-address",
        label: "-".to_owned(),
        writes: false,
        said: false,
    };
    let answer = match serve(&shared, request, &mut line).await {
        Ok(answer) => answer,
        Err(fault) => fault.about(line.writes).answer(None),
    };
    line.say(answer.status.as_str(), answer.error);
    answer.send()
}

/// Who asks. Everything that is wrong before that is found here (RFC-0012 §3, §4).
fn admit(shared: &Shared, headers: &HeaderMap, wish: Option<Wish>) -> Result<Option<Login>, Fault> {
    let one = |name| {
        let mut all = headers.get_all(name).iter();
        let first = all.next().and_then(|value| value.to_str().ok());
        first.filter(|_| all.next().is_none())
    };
    let host = one(header::HOST).and_then(|host| host.rsplit_once(':'));
    let own = host.is_some_and(|(name, port)| {
        ["127.0.0.1", "localhost", "[::1]"].contains(&name.to_ascii_lowercase().as_str())
            && port == shared.port.to_string()
    });
    if !own {
        return Err(Fault::new(
            "forbidden",
            "`Host` has to name this computer and this port",
        ));
    }
    if headers.contains_key(header::ORIGIN) {
        let message = "web pages cannot use this server; let the server of the application ask";
        return Err(Fault::new("forbidden", message));
    }
    if wish == Some(Wish::Health) {
        return Ok(None);
    }
    let token = one(header::AUTHORIZATION).and_then(|value| value.split_once(' '));
    let token = token.filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"));
    let login = token.and_then(|(_, token)| shared.logins.whose(token.trim()));
    let message = "a valid token is needed: `Authorization: Bearer manjo_…`";
    login
        .map(Some)
        .ok_or_else(|| Fault::new("unauthenticated", message))
}

async fn serve(
    shared: &Arc<Shared>,
    request: Request<Body>,
    line: &mut Line,
) -> Result<Answer, Fault> {
    let (head, body) = request.into_parts();
    let wish = Wish::of(&head.method, head.uri.path());
    if let Ok(wish) = wish {
        line.address = wish.address();
        line.writes = wish.writes();
    }
    let login = admit(shared, &head.headers, wish.ok())?;
    if let Some(login) = &login {
        line.label.clone_from(&login.label);
    }
    let wish = wish.map_err(|known| match known {
        true => Fault::invalid("this address takes another method")
            .with_status(StatusCode::METHOD_NOT_ALLOWED),
        false => Fault::invalid("there is no such address").with_status(StatusCode::NOT_FOUND),
    })?;
    let Some(login) = login else {
        return Ok(Answer::ok(json!({"status": "ok"})));
    };
    if login.role < wish.role() {
        let message = format!("a {} cannot do this", login.role.name());
        return Err(Fault::new("forbidden", message));
    }

    let mut fields = match head.method == Method::POST {
        true => body_of(shared, &head.headers, body).await?,
        false => Map::new(),
    };
    let time = match wish {
        Wish::Ask => asked_wait(head.uri.query().unwrap_or_default())?,
        _ => time_of(shared, &mut fields)?,
    };
    let edges = edges_of(wish, &mut fields)?;
    let id = match wish {
        Wish::Ask => head.uri.path().strip_prefix(WRITES).map(str::to_owned),
        _ => None,
    };
    let work = Work {
        wish,
        fields,
        id,
        login: login.label,
        edges,
        until: line.began + time.min(shared.limits.most_time),
    };
    work.run(shared).await
}

/// The fields of the body. The parser refuses repeated names.
async fn body_of(
    shared: &Shared,
    headers: &HeaderMap,
    body: Body,
) -> Result<Map<String, Json>, Fault> {
    let kind = headers
        .get(header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok());
    let kind = kind
        .and_then(|kind| kind.split(';').next())
        .unwrap_or_default();
    if !kind.trim().eq_ignore_ascii_case("application/json") {
        return Err(Fault::invalid("the body has to be `application/json`"));
    }
    let most = shared.limits.body_bytes;
    let said = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok()?.parse().ok());
    let too_large = || {
        Fault::new(
            "payload_too_large",
            format!("a body has at most {most} bytes"),
        )
    };
    if said.is_some_and(|length: usize| length > most) {
        return Err(too_large());
    }
    let bytes = tokio::time::timeout(shared.limits.usual_time, to_bytes(body, most)).await;
    let bytes = bytes.map_err(|_| Fault::invalid("the body takes too long to arrive"))?;
    let bytes = bytes.map_err(|_| too_large())?;
    let text = std::str::from_utf8(&bytes).map_err(|_| Fault::invalid("the body is not UTF-8"))?;
    match parse_strict(text) {
        Ok(Json::Object(fields)) => Ok(fields),
        Ok(_) => Err(Fault::invalid("the body is an object")),
        Err(error) => Err(Fault::invalid(format!(
            "the body is not JSON as RFC-0005 has it: {error}"
        ))),
    }
}

/// How long the request may take.
fn time_of(shared: &Shared, fields: &mut Map<String, Json>) -> Result<Duration, Fault> {
    let most = shared.limits.most_time;
    match fields.remove("timeout_ms") {
        None => Ok(shared.limits.usual_time.min(most)),
        Some(time) => {
            let time = time.as_u64().filter(|time| *time >= 1);
            let time =
                time.ok_or_else(|| Fault::invalid("`timeout_ms` is a whole number from 1"))?;
            Ok(Duration::from_millis(time))
        }
    }
}

/// `?wait_ms=` of a question about a write.
fn asked_wait(query: &str) -> Result<Duration, Fault> {
    match query.split_once('=') {
        None if query.is_empty() => Ok(Duration::ZERO),
        Some(("wait_ms", time)) => {
            let time = time.parse().map(Duration::from_millis);
            time.map_err(|_| Fault::invalid("`wait_ms` is a whole number"))
        }
        _ => Err(Fault::invalid(
            "this address takes `?wait_ms=` and nothing else",
        )),
    }
}

fn edges_of(wish: Wish, fields: &mut Map<String, Json>) -> Result<Option<u64>, Fault> {
    // The others do not look at edges, so for them it is a field that is not known.
    if ![Wish::Query, Wish::Count, Wish::Reach, Wish::Shortest].contains(&wish) {
        return Ok(None);
    }
    let Some(edges) = fields.remove("max_examined_edges") else {
        return Ok(None);
    };
    let edges = edges.as_u64().filter(|edges| *edges >= 1);
    let message = "`max_examined_edges` is a whole number from 1";
    edges.map(Some).ok_or_else(|| Fault::invalid(message))
}

/// A request that may be done.
struct Work {
    wish: Wish,
    fields: Map<String, Json>,
    id: Option<String>,
    login: String,
    edges: Option<u64>,
    until: Instant,
}

impl Work {
    async fn run(self, shared: &Arc<Shared>) -> Result<Answer, Fault> {
        let writes = self.wish.role() == Role::Writer;
        let write = self.wish.writes();
        let id = self
            .fields
            .get("request_id")
            .and_then(Json::as_str)
            .map(str::to_owned);
        let turn = self.turn(shared, writes).await;
        let turn = match turn {
            Ok(turn) => turn,
            Err(fault) => return Ok(fault.about(write).answer(id.as_deref())),
        };
        let stop = Stop::default();
        // Dropped when the client goes, and then the work ends too.
        let _leaving = Leaving(stop.clone());
        let mut hurry = shared.hurry.subscribe();
        let bounds = Bounds {
            until: Some(self.until),
            examined_edges: self.edges,
            stop: Some(stop.clone()),
            memory: Some(shared.memory.clone()),
            principal: Some(self.login.clone()),
        };
        let inside = Arc::clone(shared);
        // The engine blocks, so it works on a thread of its own.
        let mut work = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            let done = self.work(&inside, &inside.db.within(bounds));
            if let (true, Ok(receipt)) = (self.wish.writes(), &done)
                && receipt["commit_outcome"] == "committed"
            {
                let (time, label, seq) = (time(), &self.login, &receipt["commit_seq"]);
                (inside.log)(&format!("{time} committed {label} {seq}"));
            }
            done
        });
        // Without what it gives, which is a lock.
        let hurried = async { drop(hurry.wait_for(|hurry| *hurry).await) };
        let done = tokio::select! {
            done = &mut work => done,
            () = hurried => {
                stop.stop();
                work.await
            }
        };
        // A panic. Nobody knows how far a write had come.
        let done = done.unwrap_or_else(|_| Err(Fault::internal()));
        Ok(match done {
            Ok(body) => Answer::ok(body),
            Err(fault) => fault.about(write).answer(id.as_deref()),
        })
    }

    /// Waits until it may run.
    async fn turn(
        &self,
        shared: &Arc<Shared>,
        writes: bool,
    ) -> Result<OwnedSemaphorePermit, Fault> {
        if writes {
            // The engine keeps the line of writers, and lets one in at a time.
            let turn = Arc::clone(&shared.writes).try_acquire_owned();
            return turn.map_err(|_| Fault::overloaded("too many writes are waiting"));
        }
        let counts = match self.wish {
            Wish::Count => true,
            Wish::Reach => self.fields.contains_key("nearest"),
            _ => false,
        };
        let places = if counts {
            &shared.counts
        } else {
            &shared.reads
        };
        places.take(self.until).await
    }

    fn work(&self, shared: &Shared, db: &Within<'_>) -> Result<Json, Fault> {
        let whole = || Json::Object(self.fields.clone());
        let engine = |error| Fault::of(error, None);
        match self.wish {
            Wish::Health => Ok(json!({"status": "ok"})),
            Wish::Capabilities => Ok(capabilities(shared)),
            Wish::Schema => {
                let snapshot = shared.db.snapshot().map_err(engine)?;
                let schema = snapshot.catalog().to_schema_document();
                Ok(json!({"catalog_epoch": snapshot.catalog_epoch(), "schema": schema}))
            }
            Wish::Reach => db.reach(&whole()).map_err(engine),
            Wish::Shortest => db.shortest_path(&whole()).map_err(engine),
            Wish::Find => db.find_nodes(&whole()).map_err(engine),
            Wish::Query => {
                let mql = self.mql(&["mql", "params"])?;
                let page = db.query(mql, &self.params()?);
                page.map(|page| page.to_json())
                    .map_err(|error| Fault::of(error, Some(mql)))
            }
            Wish::Count => {
                let mql = self.mql(&["mql", "params"])?;
                let counted = db.count(mql, &self.params()?);
                counted.map_err(|error| Fault::of(error, Some(mql)))
            }
            Wish::Validate => {
                let mql = self.mql(&["mql"])?;
                let snapshot = shared.db.snapshot().map_err(engine)?;
                let bound = manjo_mql::compile(mql, snapshot.catalog());
                let bound = bound.map_err(|found| {
                    let error = manjo_engine::Error::from(found);
                    Fault::of(error, Some(mql))
                })?;
                Ok(json!({"signature": bound.signature()}))
            }
            Wish::Explain => {
                let mql = self.mql(&["mql"])?;
                let plan = shared.db.explain(mql);
                plan.map(|plan| plan.to_json())
                    .map_err(|error| Fault::of(error, Some(mql)))
            }
            Wish::Write => {
                let mql = self.mql(&["mql", "params", "request_id", "dry_run"])?;
                let given = self.params()?;
                let receipt = match self.request_id()? {
                    None => db.dry_run(mql, &given),
                    Some(id) => db.write_once(id, mql, &given),
                };
                let receipt = receipt.map_err(|error| Fault::of(error, Some(mql)))?;
                Ok(receipt.to_json())
            }
            Wish::Sync => {
                let id = self.request_id()?;
                let mut lists = self.fields.clone();
                lists.retain(|name, _| !["request_id", "dry_run"].contains(&name.as_str()));
                let lists = Json::Object(lists);
                let receipt = match id {
                    None => db.dry_run_sync(&lists),
                    Some(id) => db.sync(id, &lists),
                };
                Ok(receipt.map_err(engine)?.to_json())
            }
            Wish::Ask => {
                let id = self.id.as_deref().unwrap_or_default();
                let left = self.until.saturating_duration_since(Instant::now());
                let (state, receipt) = match db.lookup(id, left) {
                    Lookup::Committed(receipt) => ("committed", receipt.to_json()),
                    Lookup::NotCommitted => ("not_committed", Json::Null),
                    Lookup::Pending => ("pending", Json::Null),
                    Lookup::Unknown(_) => ("unknown", Json::Null),
                };
                Ok(json!({"state": state, "receipt": receipt}))
            }
        }
    }

    /// The ID of a write, or `None` for a dry run.
    fn request_id(&self) -> Result<Option<&str>, Fault> {
        let dry_run = match self.fields.get("dry_run") {
            None | Some(Json::Bool(false)) => false,
            Some(Json::Bool(true)) => true,
            Some(_) => return Err(Fault::invalid("`dry_run` is true or false")),
        };
        match self.fields.get("request_id") {
            Some(Json::String(id)) => Ok((!dry_run).then_some(id)),
            Some(_) => Err(Fault::invalid("`request_id` is a text")),
            None if dry_run => Ok(None),
            None => {
                let message = "`request_id` is required, so that the write can be sent again";
                Err(Fault::invalid(message))
            }
        }
    }

    /// The document, if the request has no other fields than these.
    fn mql(&self, known: &[&str]) -> Result<&str, Fault> {
        if let Some(name) = self
            .fields
            .keys()
            .find(|name| !known.contains(&name.as_str()))
        {
            return Err(Fault::invalid(format!("the request has no field `{name}`")));
        }
        let mql = self.fields.get("mql").and_then(Json::as_str);
        mql.ok_or_else(|| Fault::invalid("`mql` is the text of a document"))
    }

    fn params(&self) -> Result<Parameters, Fault> {
        let given = match self.fields.get("params") {
            None => return Ok(BTreeMap::new()),
            Some(Json::Object(given)) => given,
            Some(_) => return Err(Fault::invalid("`params` is an object")),
        };
        let values = given.iter().map(|(name, value)| {
            let value = match value {
                Json::Null => None,
                value => Some(value_from_json(value).map_err(|error| {
                    Fault::new("invalid_value", format!("the value of `{name}`: {error}"))
                })?),
            };
            Ok((name.clone(), value))
        });
        values.collect()
    }
}

fn capabilities(shared: &Shared) -> Json {
    let file: Json = serde_json::from_str(CAPABILITIES).unwrap_or_default();
    let limits = &shared.limits;
    let engine = Options::default();
    json!({
        "server_version": env!("CARGO_PKG_VERSION"),
        "protocol": "v1",
        "profiles": ["mql.v0_1"],
        "capabilities": file["capabilities"],
        "limits": {
            "timeout_ms": u64::try_from(limits.most_time.as_millis()).unwrap_or(u64::MAX),
            "max_examined_edges": limits.examined_edges,
            "max_counted_edges": engine.counted_edges,
            "body_bytes": limits.body_bytes,
        },
    })
}

/// The time now, as `2027-01-02T15:04:05.678Z`.
fn time() -> String {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    written(since.as_secs(), since.subsec_millis())
}

fn written(seconds: u64, millis: u32) -> String {
    // The days since 1 March of the year 0, in years that end with February. So the day
    // that is not always there is the last one.
    let days = seconds / 86_400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year + era * 400 + next;
    let (hour, minute, second) = (seconds / 3_600 % 24, seconds / 60 % 60, seconds % 60);
    format!("{year:04}-{month:02}-{date:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

#[cfg(test)]
mod tests {
    use super::written;

    #[test]
    fn dates_are_right() {
        for (seconds, date) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (951_782_400, "2000-02-29T00:00:00.000Z"),
            (951_868_800, "2000-03-01T00:00:00.000Z"),
            (1_798_761_599, "2026-12-31T23:59:59.000Z"),
            (1_798_761_600, "2027-01-01T00:00:00.000Z"),
            (4_107_542_400, "2100-03-01T00:00:00.000Z"),
        ] {
            assert_eq!(written(seconds, 0), date);
        }
    }
}

//! Exports: all objects as text, and making a database from that (RFC-0008 §6, §7).

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead as _, BufReader, BufWriter, Read as _, Write};
use std::path::Path;

use manjo_core::{
    Catalog, CatalogId, EdgeId, NodeId, parse_strict, value_from_json, value_to_json,
};
use manjo_graph::check::Depth;
use manjo_graph::copy::Contents;
use manjo_graph::import::{Ending, finish};
use manjo_graph::layout::{MigrationRecord, Properties, PropertyKey};
use manjo_graph::store::{Read, Store};
use manjo_graph::{Element, Graph, Identity, Request, Snapshot, Transaction, unrecorded_id};
use manjo_store_redb::Redb;
use serde_json::{Map, Value as Json, json};

use crate::backup::CACHE;
use crate::database::{DATA, Database, prepare, random};
use crate::error::{Code, Error, Result};
use crate::manifest::{
    CopyKind, FileInfo, Hashed, Manifest, damage, flush, io, make_copy, make_folder, open, remove,
    unusable, write_whole,
};

const DATA_FILE: &str = "data.jsonl";
const SCHEMA_FILE: &str = "schema.json";
const MIGRATIONS_FILE: &str = "migrations.json";

/// The file of a database that is being imported.
const IMPORTING: &str = "importing.redb";
/// Says which export it comes from.
const SOURCE: &str = "importing.txt";
const NEW_SOURCE: &str = "importing.txt.new";
/// All that an interrupted import can leave.
const LEFT: [&str; 5] = [
    IMPORTING,
    "importing.redb.lock",
    "importing.redb.new",
    SOURCE,
    NEW_SOURCE,
];

/// The most objects in one commit of an import, and about how many bytes of text.
const CHUNK: usize = 5000;
const CHUNK_BYTES: usize = 4 << 20;
/// No line of an export is longer: an object has at most 256 properties of 64 KiB.
const LINE: u64 = 256 << 20;

fn read_error(error: manjo_graph::Error) -> Error {
    Error::from(error).of_read()
}

/// The names of what a record holds only by ID.
struct Names<'c> {
    types: HashMap<CatalogId, &'c str>,
    properties: HashMap<CatalogId, &'c str>,
}

impl<'c> Names<'c> {
    fn new(catalog: &'c Catalog) -> Self {
        let (mut types, mut properties) = (HashMap::new(), HashMap::new());
        let node_types = catalog.node_types().map(|(n, t)| (n, t.id, &t.properties));
        let edge_types = catalog.relationship_types();
        let edge_types = edge_types.map(|(n, t)| (n, t.id, &t.properties));
        for (name, id, all) in node_types.chain(edge_types) {
            types.insert(id, name);
            properties.extend(all.iter().map(|(name, property)| (property.id, &name[..])));
        }
        Self { types, properties }
    }

    fn type_name(&self, id: CatalogId) -> Result<&'c str> {
        let name = self.types.get(&id).copied();
        name.ok_or_else(|| damage(format!("an object has the unknown type {}", id.get())))
    }

    fn properties(&self, properties: &Properties) -> Result<Json> {
        let all = properties.iter().map(|(key, value)| {
            let name = match key {
                PropertyKey::Undeclared(name) => name.clone(),
                PropertyKey::Declared(id) => {
                    let name = self.properties.get(id);
                    let unknown = || damage(format!("the unknown property {}", id.get()));
                    (*name.ok_or_else(unknown)?).to_owned()
                }
            };
            Ok((name, value_to_json(value)))
        });
        // In the order of the names.
        all.collect::<Result<Map<_, _>>>().map(Json::Object)
    }
}

/// Writes the lines of `data.jsonl`. Returns the counts by type.
fn write_data<R: Read, W: Write>(
    read: &Snapshot<R>,
    out: &mut Hashed<W>,
    path: &Path,
) -> Result<[BTreeMap<String, u64>; 2]> {
    let names = Names::new(read.catalog());
    let mut line = |json: Json| out.put(format!("{json}\n").as_bytes()).map_err(io(path));
    let mut counts = [HashMap::new(), HashMap::new()];
    let (next_node, next_edge) = read.next_ids().map_err(read_error)?;
    line(json!({"next_node_id": next_node, "next_edge_id": next_edge}))?;
    for node in read.nodes().map_err(read_error)? {
        let (id, node) = node.map_err(read_error)?;
        let of = names.type_name(node.type_id)?;
        *counts[0].entry(of).or_insert(0) += 1;
        let properties = names.properties(&node.properties)?;
        line(json!({"node": id.to_string(), "type": of, "properties": properties}))?;
    }
    for edge in read.edges().map_err(read_error)? {
        let (id, edge) = edge.map_err(read_error)?;
        let of = names.type_name(edge.type_id)?;
        *counts[1].entry(of).or_insert(0) += 1;
        let properties = names.properties(&edge.properties)?;
        line(
            json!({"edge": id.to_string(), "type": of, "from": edge.from.to_string(),
                    "to": edge.to.to_string(), "properties": properties}),
        )?;
    }
    Ok(counts.map(|counts| {
        let counts = counts
            .into_iter()
            .map(|(name, count)| (name.to_owned(), count));
        counts.collect()
    }))
}

/// The two small files.
fn small_files<R: Read>(read: &Snapshot<R>) -> Result<[(&'static str, String); 2]> {
    let schema = read.catalog().to_schema_document().to_string();
    // It has limits that a schema built up by migrations could exceed.
    if let Err(error) = Catalog::from_schema_document(&schema) {
        let message = format!("the schema does not fit a schema document: {error}");
        return Err(Error::new(Code::InvalidSchemaDocument, message).of_read());
    }
    let migrations = read
        .applied()
        .map_err(read_error)?
        .into_iter()
        .map(|record| {
            let checksum = format!("sha256:{}", crate::manifest::hex(&record.checksum));
            json!({"number": record.number, "checksum": checksum, "epoch": record.epoch})
        });
    let migrations = json!({"epoch": read.epoch(), "migrations": migrations.collect::<Json>()});
    Ok([
        (SCHEMA_FILE, format!("{schema}\n")),
        (MIGRATIONS_FILE, format!("{migrations}\n")),
    ])
}

fn info(text: &str) -> FileInfo {
    let mut hashed = Hashed::new(());
    hashed.note(text.as_bytes());
    hashed.info()
}

impl Database {
    /// Writes the schema, the migrations, and all objects as text into a new folder,
    /// from one state, while others go on writing. The same data always gives the same
    /// bytes; only the manifest has the time in it. Any version of ManjoDB that knows
    /// the format can import it.
    ///
    /// It has no receipts. Stop the programs that write before moving a database like
    /// this: a write that is sent again after the move would run twice.
    ///
    /// The folder must not be there, or be empty, or hold what is left of an export that
    /// was interrupted. A folder without a `manifest.json` is no export.
    ///
    /// ```
    /// # use manjo_engine::{Database, Error};
    /// # let place = std::env::temp_dir().join(format!("manjo-export-{}", std::process::id()));
    /// # let db = Database::open_in_memory()?;
    /// # db.push(r#"{"format": 1, "nodeTypes": {"Service": {}}}"#, false)?;
    /// db.export(place.join("text"))?;
    /// Database::import(place.join("text"), place.join("moved"))?;
    /// let moved = Database::open(place.join("moved"))?;
    /// # assert!(moved.snapshot()?.catalog().node_type("Service").is_some());
    /// # drop(moved);
    /// # std::fs::remove_dir_all(&place).unwrap();
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// `corrupt` for damage in the database, `storage_full`, or `storage_failed`, also
    /// if the folder holds something else. The database does not change.
    pub fn export(&self, to: impl AsRef<Path>) -> Result<Manifest> {
        let to = to.as_ref();
        let names = [DATA_FILE, SCHEMA_FILE, MIGRATIONS_FILE];
        make_copy(to, self.folder(), &names, |file| {
            let taken_at = self.options.clock.now();
            let read = self.graph.read().map_err(read_error)?;
            let path = to.join(DATA_FILE);
            let mut out = Hashed::new(BufWriter::with_capacity(1 << 20, file));
            let [nodes, edges] = write_data(&read, &mut out, &path)?;
            out.inner.flush().map_err(io(&path))?;
            file.sync_all().map_err(io(&path))?;
            let mut files = BTreeMap::from([(DATA_FILE.to_owned(), out.info())]);
            for (name, text) in small_files(&read)? {
                files.insert(name.to_owned(), info(&text));
                let path = to.join(name);
                let written = File::create(&path).and_then(|mut file| {
                    file.write_all(text.as_bytes())?;
                    file.sync_all()
                });
                written.map_err(io(&path))?;
            }
            let contents = Contents {
                database: read.database().map_err(read_error)?,
                timeline: read.timeline().map_err(read_error)?,
                commit_seq: read.commit_seq().map_err(read_error)?,
                catalog_epoch: read.epoch(),
                nodes,
                edges,
            };
            Ok(Manifest::new(CopyKind::Export, contents, taken_at, files))
        })
    }

    /// Makes a database from an export, in a new folder. All objects go through the
    /// same checks as any write, and keep their IDs. In the end it is exported once
    /// more, to nowhere, and has to give the same bytes. The database has the same ID as
    /// the first one, and begins a new history.
    ///
    /// If it is interrupted, or the disk is full, the same call goes on where it
    /// stopped. Until the end, the folder cannot be opened as a database.
    ///
    /// # Errors
    ///
    /// `corrupt` if anything about the export is not as it was written, with the number
    /// of the line, and nothing is left then. `storage_full`, or `storage_failed`, also
    /// if the folder holds something else, such as a part of another export.
    pub fn import(export: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<Manifest> {
        let (export, to) = (export.as_ref(), to.as_ref());
        let manifest = Manifest::read(export, CopyKind::Export)?;
        make_folder(to, Some(export))?;
        let lock = prepare(to, &LEFT).map_err(Error::of_read)?;
        let (data, shown) = (to.join(DATA), to.display());
        if data.exists() {
            return Err(unusable(format!("{shown} already holds a database")));
        }
        let clear = || LEFT.iter().try_for_each(|name| remove(&to.join(name)));
        let source = manifest.to_json()["checksum"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        match std::fs::read_to_string(to.join(SOURCE)) {
            Ok(found) if found == source => {}
            Ok(_) => return Err(unusable(format!("{shown} holds a part of another export"))),
            Err(_) => {
                clear()?;
                write_whole(to, NEW_SOURCE, SOURCE, &source)?;
            }
        }
        if let Err(error) = fill(export, &manifest, &to.join(IMPORTING)) {
            // Only what may end well another time is worth keeping.
            if ![Code::StorageFull, Code::StorageFailed].contains(&error.code) {
                let _ = clear();
            }
            return Err(error);
        }
        std::fs::rename(to.join(IMPORTING), &data).map_err(io(&data))?;
        flush(to)?;
        let _ = clear();
        drop(lock);
        Ok(manifest)
    }
}

/// Reads a small file of an export, which must be as the manifest says.
fn small(export: &Path, manifest: &Manifest, name: &str) -> Result<String> {
    let path = export.join(name);
    let expected = manifest.file(name)?;
    let mut bytes = Vec::new();
    let file = open(&path)?;
    let read = file
        .take(expected.bytes.saturating_add(1))
        .read_to_end(&mut bytes);
    read.map_err(io(&path))?;
    let text = String::from_utf8(bytes).ok();
    let text = text.filter(|text| info(text) == *expected);
    text.ok_or_else(|| damage(format!("the hash of {name} is wrong")))
}

/// The epoch and the migrations.
fn parse_migrations(text: &str) -> Option<(u64, Vec<MigrationRecord>)> {
    let json = parse_strict(text).ok()?;
    let migrations = json.get("migrations")?.as_array()?.iter().map(|migration| {
        let digits = migration
            .get("checksum")?
            .as_str()?
            .strip_prefix("sha256:")?;
        let (pairs, []) = digits.as_bytes().as_chunks::<2>() else {
            return None;
        };
        let bytes = pairs.iter().map(|pair| {
            let digits = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(digits, 16).ok()
        });
        Some(MigrationRecord {
            number: migration.get("number")?.as_u64()?.try_into().ok()?,
            checksum: bytes.collect::<Option<Vec<u8>>>()?.try_into().ok()?,
            epoch: migration.get("epoch")?.as_u64()?,
        })
    });
    Some((
        json.get("epoch")?.as_u64()?,
        migrations.collect::<Option<_>>()?,
    ))
}

/// Puts an export into a file, or goes on with that, and compares the outcome.
fn fill(export: &Path, manifest: &Manifest, file: &Path) -> Result<()> {
    let schema = small(export, manifest, SCHEMA_FILE)?;
    let schema = Catalog::from_schema_document(&schema);
    let schema = schema.map_err(|error| damage(format!("{SCHEMA_FILE}: {error}")))?;
    let migrations = parse_migrations(&small(export, manifest, MIGRATIONS_FILE)?);
    let migrations = migrations.ok_or_else(|| damage(format!("{MIGRATIONS_FILE} is damaged")))?;

    let store = Redb::open_with(file, CACHE).map_err(|error| Error::from(error).of_read())?;
    let new = Identity {
        database: manifest.database()?,
        timeline: random()?,
    };
    let next_ids = {
        let graph = Graph::open(&store, new).map_err(read_error)?;
        let is_new = graph.read().map_err(read_error)?.epoch() == 0;
        if is_new && schema != Catalog::default() {
            let done = graph.write_unrecorded(&request()?, |tx| tx.first_schema(&schema));
            done.map_err(read_error)?;
        }
        load(&graph, export, manifest)?
    };
    let ending = Ending {
        next_ids,
        epoch: migrations.0,
        migrations: migrations.1,
    };
    finish(&store, &ending).map_err(read_error)?;

    let graph = Graph::open(&store, new).map_err(read_error)?;
    let read = graph.read().map_err(read_error)?;
    let mut out = Hashed::new(std::io::sink());
    let [nodes, edges] = write_data(&read, &mut out, file)?;
    let mut files = BTreeMap::from([(DATA_FILE.to_owned(), out.info())]);
    for (name, text) in small_files(&read)? {
        files.insert(name.to_owned(), info(&text));
    }
    if files != manifest.files {
        let wrong = files
            .iter()
            .find(|(name, file)| manifest.files.get(*name) != Some(file));
        let name = wrong.map_or("the manifest", |(name, _)| name);
        return Err(damage(format!("{name} is not as it was exported")));
    }
    if nodes != manifest.nodes || edges != manifest.edges || read.epoch() != manifest.catalog_epoch
    {
        return Err(damage("the manifest does not describe the files"));
    }
    let report = manjo_graph::check::inspect(&graph, Depth::Quick).map_err(read_error)?;
    match report.problems.first() {
        Some(first) => Err(damage(format!(
            "the imported database is not sound: {first}"
        ))),
        None => Ok(()),
    }
}

fn request() -> Result<Request> {
    Ok(Request {
        id: unrecorded_id(random()?),
        fingerprint: [0; 32],
        principal: "import".to_owned(),
        time: 0,
    })
}

/// An object as a line has it.
struct Line {
    id: Element,
    of: CatalogId,
    ends: Option<(NodeId, NodeId)>,
    properties: Properties,
}

fn counters(line: &str) -> Option<(u64, u64)> {
    let json = parse_strict(line).ok()?;
    let json = json.as_object().filter(|all| all.len() == 2)?;
    let of = |name| json.get(name)?.as_u64().filter(|next| *next > 0);
    Some((of("next_node_id")?, of("next_edge_id")?))
}

fn parse(line: &str, catalog: &Catalog) -> Result<Line, String> {
    let json = parse_strict(line).map_err(|error| error.to_string())?;
    let json = json.as_object().ok_or("it is no object")?;
    let text = |key: &str| {
        let text = json.get(key).and_then(Json::as_str);
        text.ok_or_else(|| format!("`{key}` is missing, or is no text"))
    };
    let node = |key: &str| -> Result<NodeId, String> {
        let id = text(key)?.parse();
        id.map_err(|_| format!("`{key}` is no ID"))
    };
    let of = text("type")?;
    let unknown = || format!("the schema has no type `{of}`");
    let (id, type_id, declared, ends, keys) = if json.contains_key("node") {
        let found = catalog.node_type(of).ok_or_else(unknown)?;
        (node("node")?.into(), found.id, &found.properties, None, 3)
    } else {
        let found = catalog.relationship_type(of).ok_or_else(unknown)?;
        let id: EdgeId = text("edge")?.parse().map_err(|_| "`edge` is no ID")?;
        let ends = Some((node("from")?, node("to")?));
        (id.into(), found.id, &found.properties, ends, 5)
    };
    if json.len() != keys {
        return Err("it has something that does not belong there".to_owned());
    }
    let properties = json.get("properties").and_then(Json::as_object);
    let properties = properties.ok_or("`properties` is missing, or is no object")?;
    let properties = properties.iter().map(|(name, value)| {
        let value = value_from_json(value).map_err(|_| format!("`{name}` has no value"))?;
        let key = match declared.get(name) {
            Some(property) => PropertyKey::Declared(property.id),
            None => PropertyKey::Undeclared(name.clone()),
        };
        Ok((key, value))
    });
    Ok(Line {
        id,
        of: type_id,
        ends,
        properties: properties.collect::<Result<_, String>>()?,
    })
}

/// Writes all lines that are not there yet, some thousand in each commit. Returns the
/// counters of the export.
fn load<S: Store>(graph: &Graph<S>, export: &Path, manifest: &Manifest) -> Result<(u64, u64)> {
    let path = export.join(DATA_FILE);
    let expected = manifest.file(DATA_FILE)?;
    let file = open(&path)?;
    let mut lines = Lines {
        file: BufReader::with_capacity(1 << 20, file),
        number: 0,
    };
    let read = graph.read().map_err(read_error)?;
    let catalog = read.catalog().clone();
    // What is there is always the beginning of the file.
    let (next_node, next_edge) = read.next_ids().map_err(read_error)?;
    drop(read);
    let header = lines.next(&path)?.unwrap_or_default();
    let counters = counters(&header).ok_or_else(|| lines.wrong("it has to give the next IDs"))?;

    let mut chunk: Vec<(u64, Line)> = Vec::new();
    let (mut bytes, mut all_bytes) = (0, header.len() as u64 + 1);
    let mut before: Option<Element> = None;
    while let Some(line) = lines.next(&path)? {
        all_bytes += line.len() as u64 + 1;
        let object = parse(&line, &catalog).map_err(|what| lines.wrong(what))?;
        // Nodes come before edges, and each of them by ID.
        if before.is_some_and(|before| before >= object.id) {
            return Err(lines.wrong("its ID is not above the one before it"));
        }
        before = Some(object.id);
        let is_there = match object.id {
            Element::Node(id) => id.get() < next_node,
            Element::Edge(id) => id.get() < next_edge,
        };
        let is_past = match object.id {
            Element::Node(id) => id.get() >= counters.0,
            Element::Edge(id) => id.get() >= counters.1,
        };
        if is_past {
            return Err(lines.wrong("its ID is not below the next one"));
        }
        if is_there {
            continue;
        }
        bytes += line.len();
        chunk.push((lines.number, object));
        if chunk.len() == CHUNK || bytes > CHUNK_BYTES {
            commit(graph, std::mem::take(&mut chunk))?;
            bytes = 0;
        }
    }
    commit(graph, chunk)?;
    if all_bytes != expected.bytes {
        let should = expected.bytes;
        let message = format!("{DATA_FILE} has {all_bytes} bytes, and {should} belong to it");
        return Err(damage(message));
    }
    Ok(counters)
}

struct Lines {
    file: BufReader<File>,
    number: u64,
}

impl Lines {
    /// The next line, without its end.
    fn next(&mut self, path: &Path) -> Result<Option<String>> {
        let mut line = Vec::new();
        let read = (&mut self.file).take(LINE).read_until(b'\n', &mut line);
        if read.map_err(io(path))? == 0 {
            return Ok(None);
        }
        self.number += 1;
        if line.pop() != Some(b'\n') {
            return Err(self.wrong("it has no end"));
        }
        let line = String::from_utf8(line);
        line.map(Some).map_err(|_| self.wrong("it is not UTF-8"))
    }

    fn wrong(&self, what: impl AsRef<str>) -> Error {
        wrong(self.number, what.as_ref())
    }
}

fn wrong(line: u64, what: &str) -> Error {
    damage(format!("{DATA_FILE} line {line}: {what}"))
}

/// Why a commit was refused: with the line, unless it was the store.
enum Refused {
    Line(u64, manjo_graph::Error),
    Other(manjo_graph::Error),
}

impl From<manjo_graph::Error> for Refused {
    fn from(error: manjo_graph::Error) -> Self {
        Self::Other(error)
    }
}
impl From<manjo_graph::store::Error> for Refused {
    fn from(error: manjo_graph::store::Error) -> Self {
        Self::Other(error.into())
    }
}

fn commit<S: Store>(graph: &Graph<S>, chunk: Vec<(u64, Line)>) -> Result<()> {
    let (Some(first), Some(last)) = (chunk.first(), chunk.last()) else {
        return Ok(());
    };
    let (first, last) = (first.0, last.0);
    let places: HashMap<Element, u64> = chunk.iter().map(|(n, line)| (line.id, *n)).collect();
    let done = graph.write_unrecorded(&request()?, |tx| {
        for (number, line) in chunk {
            add(tx, line).map_err(|error| match error {
                error @ manjo_graph::Error::Store(_) => Refused::Other(error),
                error => Refused::Line(number, error),
            })?;
        }
        Ok(())
    });
    use manjo_graph::Error as E;
    match done {
        Ok(_) => Ok(()),
        Err(Refused::Line(number, error)) => Err(wrong(number, &error.to_string())),
        Err(Refused::Other(error @ (E::Store(_) | E::Corrupt(_)))) => Err(read_error(error)),
        // What only shows at the end of a write.
        Err(Refused::Other(error)) => {
            let element = match &error {
                E::Missing { element, .. } => Some(*element),
                E::NotUnique { node, .. } => Some((*node).into()),
                _ => None,
            };
            Err(match element.and_then(|element| places.get(&element)) {
                Some(number) => wrong(*number, &error.to_string()),
                None => damage(format!("{DATA_FILE} lines {first} to {last}: {error}")),
            })
        }
    }
}

fn add<W: manjo_graph::store::Write>(
    tx: &mut Transaction<'_, W>,
    line: Line,
) -> manjo_graph::Result<()> {
    let is_free = match (line.id, line.ends) {
        (Element::Node(id), _) => {
            tx.skip_to_node(id) && tx.add_node(line.of, line.properties)? == id
        }
        (Element::Edge(id), Some((from, to))) => {
            tx.skip_to_edge(id) && tx.add_edge(line.of, from, to, line.properties)? == id
        }
        (Element::Edge(_), None) => false,
    };
    // The caller has seen to that.
    debug_assert!(is_free);
    Ok(())
}

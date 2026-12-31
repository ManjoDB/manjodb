//! What a backup and an export have in common (RFC-0008 §2): the manifest, and a folder
//! that only passes for complete when it is.

use std::collections::BTreeMap;
use std::fmt;
use std::fmt::Write as _;
use std::fs::{File, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use manjo_core::{migration_checksum, parse_strict};
use manjo_graph::FORMAT;
use manjo_graph::copy::Contents;
use serde_json::{Map, Value as Json, json};
use sha2::{Digest, Sha256};

use crate::error::{Code, Error, Result};

const MANIFEST: &str = "manifest.json";
/// Its name until it is complete.
const NEW_MANIFEST: &str = "manifest.json.new";
/// The version of both kinds of copy.
pub(crate) const VERSION: u32 = 1;
/// A manifest is small. What is larger is none.
const LARGEST: u64 = 64 << 20;

/// Which kind of copy it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyKind {
    /// All that is stored, for this version of ManjoDB.
    Backup,
    /// The schema and the objects as text, for any version.
    Export,
}

impl CopyKind {
    /// The name in the manifest.
    pub fn name(self) -> &'static str {
        match self {
            Self::Backup => "backup",
            Self::Export => "export",
        }
    }
}

impl fmt::Display for CopyKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// How a file must be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    /// Its size.
    pub bytes: u64,
    /// Its SHA-256, in hexadecimal digits.
    pub sha256: String,
}

/// What a backup or an export says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// Which kind of copy it is.
    pub kind: CopyKind,
    /// The version of the layout of the database that it was made from.
    pub storage_format: u32,
    /// Which database it was made from, as a UUID.
    pub database_id: String,
    /// The history that its commits belong to. A restored database begins a new one.
    pub timeline_id: String,
    /// The last commit in it.
    pub commit_seq: u64,
    /// The epoch of the schema.
    pub catalog_epoch: u64,
    /// When it was made, in milliseconds since 1970.
    pub taken_at_ms: i64,
    /// The version of ManjoDB that made it.
    pub engine: String,
    /// How many nodes there are of each type that has some.
    pub nodes: BTreeMap<String, u64>,
    /// How many edges there are of each type that has some.
    pub edges: BTreeMap<String, u64>,
    /// Its other files.
    pub files: BTreeMap<String, FileInfo>,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn uuid(bytes: [u8; 16]) -> String {
    let digits = hex(&bytes);
    let parts = [0..8, 8..12, 12..16, 16..20, 20..32].map(|part| &digits[part]);
    parts.join("-")
}

impl Manifest {
    pub fn new(
        kind: CopyKind,
        contents: Contents,
        taken_at_ms: i64,
        files: BTreeMap<String, FileInfo>,
    ) -> Self {
        Self {
            kind,
            storage_format: FORMAT,
            database_id: uuid(contents.database),
            timeline_id: uuid(contents.timeline),
            commit_seq: contents.commit_seq,
            catalog_epoch: contents.catalog_epoch,
            taken_at_ms,
            engine: env!("CARGO_PKG_VERSION").to_owned(),
            nodes: contents.nodes,
            edges: contents.edges,
            files,
        }
    }

    /// As JSON, with everything that the file says.
    pub fn to_json(&self) -> Json {
        let files = self.files.iter().map(|(name, file)| {
            let file = json!({"bytes": file.bytes, "sha256": file.sha256});
            (name.clone(), file)
        });
        let mut json = json!({
            "kind": self.kind.name(),
            "format": VERSION,
            "storage_format": self.storage_format,
            "database_id": self.database_id,
            "timeline_id": self.timeline_id,
            "commit_seq": self.commit_seq,
            "catalog_epoch": self.catalog_epoch,
            "taken_at_ms": self.taken_at_ms,
            "engine": self.engine,
            "counts": {"nodes": self.nodes, "edges": self.edges},
            "files": files.collect::<Map<_, _>>(),
        });
        json["checksum"] = migration_checksum(&json).into();
        json
    }

    /// The database ID as bytes.
    pub(crate) fn database(&self) -> Result<[u8; 16]> {
        let digits = self.database_id.replace('-', "");
        let id = u128::from_str_radix(&digits, 16).ok();
        let id = id
            .map(u128::to_be_bytes)
            .filter(|id| uuid(*id) == self.database_id);
        id.ok_or_else(|| damage("the manifest is damaged"))
    }

    /// The bytes of the file. There is no other way to write the same.
    fn text(&self) -> String {
        format!("{:#}\n", self.to_json())
    }

    fn parse(text: &str, kind: CopyKind) -> Result<Self> {
        let damaged = || damage("the manifest is damaged");
        let json = parse_strict(text).map_err(|_| damaged())?;
        // These come first: another version may write all else in another way.
        let mut known = vec![
            ("kind", Json::from(kind.name())),
            ("format", VERSION.into()),
        ];
        if kind == CopyKind::Backup {
            known.push(("storage_format", FORMAT.into()));
        }
        for (name, known) in known {
            let found = json.get(name).ok_or_else(damaged)?;
            if *found != known {
                let message = format!("its `{name}` is {found}, and it should be {known}");
                return Err(damage(message));
            }
        }
        let text_of = |json: &Json| json.as_str().map(str::to_owned);
        let counts = |of: &str| -> Option<BTreeMap<String, u64>> {
            let counts = json.get("counts")?.get(of)?.as_object()?;
            let counts = counts.iter().map(|(k, v)| Some((k.clone(), v.as_u64()?)));
            counts.collect()
        };
        let files = || -> Option<BTreeMap<String, FileInfo>> {
            let files = json.get("files")?.as_object()?.iter().map(|(name, file)| {
                let bytes = file.get("bytes")?.as_u64()?;
                let sha256 = text_of(file.get("sha256")?)?;
                Some((name.clone(), FileInfo { bytes, sha256 }))
            });
            files.collect()
        };
        let read = || {
            Some(Self {
                kind,
                storage_format: json.get("storage_format")?.as_u64()?.try_into().ok()?,
                database_id: text_of(json.get("database_id")?)?,
                timeline_id: text_of(json.get("timeline_id")?)?,
                commit_seq: json.get("commit_seq")?.as_u64()?,
                catalog_epoch: json.get("catalog_epoch")?.as_u64()?,
                taken_at_ms: json.get("taken_at_ms")?.as_i64()?,
                engine: text_of(json.get("engine")?)?,
                nodes: counts("nodes")?,
                edges: counts("edges")?,
                files: files()?,
            })
        };
        let manifest = read().ok_or_else(damaged)?;
        // This compares the checksum too, and finds what should not be there.
        match manifest.text() == text {
            true => Ok(manifest),
            false => Err(damaged()),
        }
    }

    /// Reads the manifest in a folder, which has to be of this kind.
    pub(crate) fn read(folder: &Path, kind: CopyKind) -> Result<Self> {
        let path = folder.join(MANIFEST);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let shown = folder.display();
                let message = format!("{shown} is no complete {kind}: it has no {MANIFEST}");
                return Err(damage(message));
            }
            Err(error) => return Err(io(&path)(error)),
        };
        let mut text = Vec::new();
        file.take(LARGEST)
            .read_to_end(&mut text)
            .map_err(io(&path))?;
        let text = String::from_utf8(text);
        Self::parse(&text.map_err(|_| damage("the manifest is damaged"))?, kind)
    }

    /// What it says about a file that it must have.
    pub(crate) fn file(&self, name: &str) -> Result<&FileInfo> {
        let file = self.files.get(name);
        file.ok_or_else(|| damage(format!("the manifest does not have {name}")))
    }
}

pub(crate) fn damage(message: impl Into<String>) -> Error {
    Error::new(Code::Corrupt, message).of_read()
}

pub(crate) fn unusable(message: impl Into<String>) -> Error {
    Error::new(Code::StorageFailed, message).of_read()
}

pub(crate) fn io(path: &Path) -> impl Fn(std::io::Error) -> Error {
    move |error| {
        let message = format!("{}: {error}", path.display());
        let code = match error.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Code::StorageFull,
            _ => Code::StorageFailed,
        };
        Error::new(code, message).of_read()
    }
}

/// Opens a file that belongs to a copy.
pub(crate) fn open(path: &Path) -> Result<File> {
    File::open(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => damage(format!("{} is missing", path.display())),
        _ => io(path)(error),
    })
}

/// Makes the names in a folder survive a power cut. Windows has no call for it, and its
/// file systems keep a journal of names.
pub(crate) fn flush(folder: &Path) -> Result<()> {
    if cfg!(unix) {
        let opened = File::open(folder).and_then(|folder| folder.sync_all());
        opened.map_err(io(folder))?;
    }
    Ok(())
}

/// Makes a folder, unless it is there. On Unix a new one lets in whom `like` lets in.
pub(crate) fn make_folder(folder: &Path, like: Option<&Path>) -> Result<()> {
    if folder.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(folder).map_err(io(folder))?;
    if let Some(like) = like.filter(|_| cfg!(unix)) {
        let rights = std::fs::metadata(like).map_err(io(like))?.permissions();
        std::fs::set_permissions(folder, rights).map_err(io(folder))?;
    }
    let parent = folder.parent().filter(|p| !p.as_os_str().is_empty());
    flush(parent.unwrap_or(Path::new(".")))
}

pub(crate) fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(io(path)(error)),
        _ => Ok(()),
    }
}

/// Writes a small file that has its name only when it is complete.
pub(crate) fn write_whole(folder: &Path, new: &str, name: &str, text: &str) -> Result<()> {
    let path = folder.join(new);
    let write = || {
        let mut file = File::create(&path)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    };
    write().map_err(io(&path))?;
    flush(folder)?;
    std::fs::rename(&path, folder.join(name)).map_err(io(&path))?;
    flush(folder)
}

/// Makes a copy in a new folder. `work` writes these files and flushes them; the first
/// one is given to it, open and empty. Then the folder gets its manifest, and without
/// that it is no copy.
pub(crate) fn make_copy(
    to: &Path,
    like: Option<&Path>,
    names: &[&str],
    work: impl FnOnce(&File) -> Result<Manifest>,
) -> Result<Manifest> {
    make_folder(to, like)?;
    let shown = to.display();
    for entry in std::fs::read_dir(to).map_err(io(to))? {
        let name = entry.map_err(io(to))?.file_name();
        if name != NEW_MANIFEST && !names.iter().any(|own| name == *own) {
            let name = name.display();
            return Err(unusable(format!("{shown} is not empty: it holds {name}")));
        }
    }
    let path = to.join(names[0]);
    let mut options = File::options();
    let file = options.create(true).truncate(false).write(true);
    let file = file.open(&path).map_err(io(&path))?;
    match file.try_lock() {
        // Another one may have been completed since.
        Ok(()) if !to.join(MANIFEST).exists() => {}
        Ok(()) | Err(TryLockError::WouldBlock) => {
            return Err(unusable(format!("another copy goes to {shown}")));
        }
        Err(TryLockError::Error(error)) => return Err(io(&path)(error)),
    }
    let make = || {
        file.set_len(0).map_err(io(&path))?;
        let manifest = work(&file)?;
        // With its last name, it says that all else is there.
        write_whole(to, NEW_MANIFEST, MANIFEST, &manifest.text())?;
        Ok(manifest)
    };
    let made = make();
    // Closed before it is removed, as Windows wants it.
    let _ = file.unlock();
    drop(file);
    if made.is_err() {
        // It may be the lack of space that has ended it.
        for name in [NEW_MANIFEST].iter().chain(names) {
            let _ = remove(&to.join(name));
        }
    }
    made
}

/// Counts and hashes what goes through.
pub(crate) struct Hashed<T> {
    pub inner: T,
    pub hash: Sha256,
    pub bytes: u64,
}

impl<T> Hashed<T> {
    pub fn new(inner: T) -> Self {
        Self {
            inner,
            hash: Sha256::new(),
            bytes: 0,
        }
    }

    pub fn note(&mut self, bytes: &[u8]) {
        self.hash.update(bytes);
        self.bytes += bytes.len() as u64;
    }

    /// What has gone through so far. It starts from the beginning after that.
    pub fn info(&mut self) -> FileInfo {
        FileInfo {
            bytes: std::mem::take(&mut self.bytes),
            sha256: hex(&std::mem::take(&mut self.hash).finalize()),
        }
    }
}

impl<T: Write> Hashed<T> {
    pub fn put(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.note(bytes);
        self.inner.write_all(bytes)
    }
}

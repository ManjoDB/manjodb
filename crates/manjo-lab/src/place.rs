//! Where the stores are, and how to open one of any kind.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use manjo_core::{Catalog, CatalogId, Float, Kind as ValueKind, Value};
use manjo_graph::layout::{Properties, PropertyKey};
use manjo_graph::store::{Memory, Store};
use manjo_graph::{Graph, Identity};
use manjo_store_redb::Redb;

pub type Failure = Box<dyn std::error::Error>;
pub type Result<T, E = Failure> = std::result::Result<T, E>;

/// A storage library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Memory,
    Redb,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Redb => "redb",
        }
    }
}

impl FromStr for Kind {
    type Err = Failure;

    fn from_str(text: &str) -> Result<Self> {
        let kinds = [Self::Memory, Self::Redb];
        let found = kinds.into_iter().find(|kind| kind.name() == text);
        found.ok_or_else(|| format!("no store `{text}`").into())
    }
}

/// Something to do with a store of any kind.
pub trait Job {
    type Output;
    fn run<S: Store>(self, store: S) -> Result<Self::Output>;
}

/// Opens the store in this folder, or a new one, and hands it over.
pub fn open<J: Job>(kind: Kind, folder: &Path, job: J) -> Result<J::Output> {
    match kind {
        Kind::Memory => job.run(Memory::default()),
        Kind::Redb => job.run(Redb::open(folder.join("data.redb"))?),
    }
}

/// The least that a new object of a type must have. `n` tells it from others, for
/// properties that are unique.
pub fn required(catalog: &Catalog, type_id: CatalogId, n: u64) -> Properties {
    let nodes = catalog.node_types().map(|(_, t)| (t.id, &t.properties));
    let edges = catalog.relationship_types();
    let edges = edges.map(|(_, t)| (t.id, &t.properties));
    let found = nodes.chain(edges).find(|(id, _)| *id == type_id);
    let properties = found
        .into_iter()
        .flat_map(|(_, properties)| properties.values());
    let needed = properties.filter(|property| !property.optional);
    let filled = needed.map(|property| {
        let value = match property.kind {
            ValueKind::Boolean => Value::Bool(true),
            ValueKind::Int => Value::Int(n.cast_signed()),
            ValueKind::Float => Value::Float(Float::new(0.5).expect("it is finite")),
            ValueKind::String => Value::String(format!("new-{n}")),
        };
        (PropertyKey::Declared(property.id), value)
    });
    filled.collect()
}

/// The graph in a store, which gets this schema if it is new.
pub fn graph<S: Store>(store: S, catalog: &Catalog) -> manjo_graph::Result<Graph<S>> {
    let new = Identity {
        database: [0; 16],
        timeline: [0; 16],
    };
    Graph::open(store, new)?.with_schema(catalog)
}

/// The folder of a store and its schema. It is removed in the end, unless the
/// caller named it.
pub struct Place(pub PathBuf, bool);

impl Place {
    /// A new folder. One that the caller names must not hold anything yet.
    pub fn new(keep: Option<&Path>) -> Result<Self> {
        let folder = match keep {
            Some(folder) => folder.to_owned(),
            None => std::env::temp_dir().join(format!("manjo-lab-{}", std::process::id())),
        };
        if std::fs::read_dir(&folder).is_ok_and(|mut entries| entries.next().is_some()) {
            return Err(format!("{} is not empty", folder.display()).into());
        }
        std::fs::create_dir_all(&folder)?;
        Ok(Self(folder, keep.is_some()))
    }

    /// A folder that `new` made.
    pub fn existing(folder: &Path) -> Self {
        Self(folder.to_owned(), true)
    }

    pub fn catalog(&self) -> Result<Catalog> {
        let schema = std::fs::read_to_string(self.0.join("schema.json"))?;
        Ok(Catalog::from_schema_document(&schema)?)
    }

    /// The file with the data.
    pub fn file(&self, kind: Kind) -> Option<PathBuf> {
        match kind {
            Kind::Memory => None,
            Kind::Redb => Some(self.0.join("data.redb")),
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// What a file takes on the disk. It may have holes.
#[cfg(unix)]
pub fn used(file: &Path) -> Result<f64> {
    use std::os::unix::fs::MetadataExt as _;
    Ok(std::fs::metadata(file)?.blocks() as f64 * 512.0)
}

#[cfg(not(unix))]
pub fn used(file: &Path) -> Result<f64> {
    Ok(std::fs::metadata(file)?.len() as f64)
}

/// Bytes this process has given to the system to write.
pub fn written() -> f64 {
    let io = std::fs::read_to_string("/proc/self/io").unwrap_or_default();
    let count = io.lines().find_map(|line| line.strip_prefix("wchar: "));
    count
        .and_then(|count| count.parse().ok())
        .unwrap_or(f64::NAN)
}

/// A small generator, so that a run can be repeated.
#[derive(Clone, Debug)]
pub struct Dice(pub u64);

impl Dice {
    /// A number below `sides`.
    pub fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % sides
    }
}

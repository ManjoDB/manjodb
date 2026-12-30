//! The half of a database that reads. The tools get this and nothing else, so that no
//! mistake in them can write.

use std::path::Path;
use std::sync::Arc;

use manjo_engine::{Catalog, Database, Page, Parameters, Profile, Result};
use serde_json::Value as Json;

/// A database that can only be read.
#[derive(Debug)]
pub struct Reader(Arc<Database>);

impl Reader {
    /// Opens the database in a folder. It must be there: a reader makes nothing.
    ///
    /// # Errors
    ///
    /// A message for people.
    pub fn open(folder: &Path) -> std::result::Result<Self, String> {
        if !folder.join("data.redb").is_file() {
            return Err(format!("{} holds no database", folder.display()));
        }
        let opened = Database::open(folder);
        opened.map(Self::of).map_err(|error| error.to_string())
    }

    /// The reading half of a database that is open.
    pub fn of(database: Database) -> Self {
        Self::shared(Arc::new(database))
    }

    /// The same for one that others use too.
    pub fn shared(database: Arc<Database>) -> Self {
        Self(database)
    }

    pub(crate) fn catalog(&self) -> Result<Catalog> {
        Ok(self.0.snapshot()?.catalog().clone())
    }

    /// How many nodes there are of a type.
    pub(crate) fn count(&self, node_type: &str) -> Result<u64> {
        let snapshot = self.0.snapshot()?;
        let nodes = snapshot.nodes(node_type)?;
        nodes.map(|node| node.map(|_| 1)).sum()
    }

    pub(crate) fn find_nodes(&self, request: &Json) -> Result<Json> {
        self.0.find_nodes(request)
    }

    pub(crate) fn query(&self, mql: &str, parameters: &Parameters) -> Result<Page> {
        self.0.query(mql, parameters)
    }

    /// Measures a read. `None` for a write, which is not run, not even dry.
    pub(crate) fn profile(&self, mql: &str, parameters: &Parameters) -> Result<Option<Profile>> {
        match self.0.explain(mql)?.signature["statement"] == "read" {
            true => self.0.profile(mql, parameters).map(Some),
            false => Ok(None),
        }
    }

    pub(crate) fn reach(&self, request: &Json) -> Result<Json> {
        self.0.reach(request)
    }

    pub(crate) fn shortest_path(&self, request: &Json) -> Result<Json> {
        self.0.shortest_path(request)
    }
}

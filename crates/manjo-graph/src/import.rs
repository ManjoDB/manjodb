//! What only an import needs (RFC-0008 §7): IDs that are given and not made, and the
//! end of it.

use manjo_core::{Catalog, CatalogId, EdgeId, NodeId};

use crate::graph::{Error, Result, Snapshot, Transaction, meta, number, scan};
use crate::layout::{
    self, CatalogRecord, Key, MigrationRecord, Sort, encode_next_catalog_id, encode_number,
};
use crate::schema::{Migrations, next_id};
use crate::store::{Read, Store, Write};
use crate::sum;

/// Log entries that go in one write.
const BATCH: usize = 200;

impl<R: Read> Snapshot<R> {
    /// The IDs that the next node and the next edge get.
    ///
    /// # Errors
    ///
    /// Any error of the store, or [`Error::Corrupt`].
    pub fn next_ids(&self) -> Result<(u64, u64)> {
        let read = self.store();
        Ok((number(read, "next_node_id")?, number(read, "next_edge_id")?))
    }

    /// The migrations that were applied, in their order.
    ///
    /// # Errors
    ///
    /// As for [`Snapshot::next_ids`].
    pub fn applied(&self) -> Result<Vec<MigrationRecord>> {
        let mut applied = Vec::new();
        for entry in scan(self.store(), layout::CATALOGS)? {
            let (key, value) = entry?;
            let Key::Catalog {
                sort: Sort::Migration,
                ..
            } = key
            else {
                continue;
            };
            let record = CatalogRecord::decode(Sort::Migration, value.as_ref());
            match record {
                Ok(CatalogRecord::Migration(record)) => applied.push(record),
                _ => return Err(Error::Corrupt("a migration".to_owned())),
            }
        }
        applied.sort_by_key(|record| record.number);
        Ok(applied)
    }
}

impl<W: Write> Transaction<'_, W> {
    /// Gives a database without a schema its first one.
    ///
    /// # Errors
    ///
    /// [`Error::Conflict`] if it has one, and any error of the store.
    pub fn first_schema(&mut self, catalog: &Catalog) -> Result {
        if self.catalog() != &Catalog::default() {
            return Err(Error::Conflict);
        }
        self.set_catalog(catalog.clone(), Migrations::new())
    }

    /// Lets the next node have this ID, and leaves out those before it. `false` if it
    /// was given out already.
    pub fn skip_to_node(&mut self, id: NodeId) -> bool {
        let is_free = id.get() >= self.next_node;
        self.next_node = self.next_node.max(id.get());
        is_free
    }

    /// The same for an edge.
    pub fn skip_to_edge(&mut self, id: EdgeId) -> bool {
        let is_free = id.get() >= self.next_edge;
        self.next_edge = self.next_edge.max(id.get());
        is_free
    }
}

/// What an import sets at its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ending {
    /// The IDs that the next node and the next edge get.
    pub next_ids: (u64, u64),
    /// The epoch of the schema.
    pub epoch: u64,
    /// The migrations that led to it.
    pub migrations: Vec<MigrationRecord>,
}

/// Ends an import: the log of it goes, because it is not the history of the data, and
/// the counters, the epoch, and the migrations are set. It can be done again if it was
/// interrupted. The graph has to be opened again afterwards.
///
/// # Errors
///
/// [`Error::Corrupt`] for an ending that does not fit the data, and any error of the
/// store.
pub fn finish<S: Store>(store: &S, ending: &Ending) -> Result {
    let set = |write: &mut S::Writer<'_>, name: &str, to: u64| {
        sum::put(write, &meta(name), &encode_number(to))
    };
    loop {
        let more = store.write(|write| {
            let mut keys = Vec::new();
            for entry in write
                .range(&[layout::LOG], Some(&[layout::LOG + 1]))?
                .take(BATCH)
            {
                keys.push(entry?.0.as_ref().to_vec());
            }
            let Some(last) = keys.last() else {
                return Ok(false);
            };
            let Ok(Key::Log(last)) = Key::decode(last) else {
                return Err(Error::Corrupt("the key of a log entry".to_owned()));
            };
            for key in &keys {
                write.delete(key)?;
            }
            set(write, "log_floor", last + 1)?;
            Ok(true)
        })?;
        if !more {
            break;
        }
    }
    store.write(|write| {
        let mut id = next_id(write)?;
        let mut there = 0;
        for entry in scan(write, layout::CATALOGS)? {
            there += usize::from(matches!(
                entry?.0,
                Key::Catalog {
                    sort: Sort::Migration,
                    ..
                }
            ));
        }
        // An earlier attempt came this far.
        if there == 0 {
            for migration in &ending.migrations {
                let key = Key::Catalog {
                    sort: Sort::Migration,
                    id: CatalogId::new(id).ok_or(Error::Exhausted)?,
                };
                let record = CatalogRecord::Migration(migration.clone());
                sum::put(write, &key.encode(), &record.encode())?;
                id = id.checked_add(1).ok_or(Error::Exhausted)?;
            }
            sum::put(write, &meta("next_catalog_id"), &encode_next_catalog_id(id))?;
        }
        let behind = number(write, "next_node_id")? > ending.next_ids.0
            || number(write, "next_edge_id")? > ending.next_ids.1;
        if behind {
            return Err(Error::Corrupt(
                "the counters are behind the data".to_owned(),
            ));
        }
        // A commit of its own, which the log does not have.
        let commit_seq = number(write, "commit_seq")? + 1;
        set(write, "commit_seq", commit_seq)?;
        set(write, "log_floor", commit_seq + 1)?;
        set(write, "catalog_epoch", ending.epoch)?;
        set(write, "next_node_id", ending.next_ids.0)?;
        set(write, "next_edge_id", ending.next_ids.1)
    })
}

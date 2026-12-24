//! A store in memory. It copies everything for each write, so it is for tests.

use std::collections::{BTreeMap, btree_map};
use std::ops::Bound;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use super::{Error, Read, Result, Store, Write, check_key};

type Map = BTreeMap<Vec<u8>, Vec<u8>>;

/// A store that is gone when it is dropped.
#[derive(Debug, Default)]
pub struct Memory {
    committed: RwLock<Arc<Map>>,
    writing: Mutex<()>,
}

/// A snapshot of a [`Memory`].
#[derive(Debug)]
pub struct MemoryReader(Arc<Map>);

/// The write transaction of a [`Memory`].
#[derive(Debug)]
pub struct MemoryWriter(Map);

/// The entries of a range.
#[derive(Debug)]
pub struct Entries<'t>(Option<btree_map::Range<'t, Vec<u8>, Vec<u8>>>);

impl<'t> Iterator for Entries<'t> {
    type Item = Result<(&'t [u8], &'t [u8])>;

    fn next(&mut self) -> Option<Self::Item> {
        let (key, value) = self.0.as_mut()?.next()?;
        Some(Ok((key, value)))
    }
}

fn range<'t>(map: &'t Map, from: &[u8], to: Option<&[u8]>) -> Entries<'t> {
    // `BTreeMap::range` panics on a range that ends before it starts.
    if to.is_some_and(|to| to <= from) {
        return Entries(None);
    }
    let to = to.map_or(Bound::Unbounded, Bound::Excluded);
    Entries(Some(map.range::<[u8], _>((Bound::Included(from), to))))
}

impl Read for MemoryReader {
    type Bytes<'t> = &'t [u8];
    type Entries<'t> = Entries<'t>;

    fn get(&self, key: &[u8]) -> Result<Option<&[u8]>> {
        Ok(self.0.get(key).map(Vec::as_slice))
    }

    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Entries<'_>> {
        Ok(range(&self.0, from, to))
    }
}

impl Read for MemoryWriter {
    type Bytes<'t> = &'t [u8];
    type Entries<'t> = Entries<'t>;

    fn get(&self, key: &[u8]) -> Result<Option<&[u8]>> {
        Ok(self.0.get(key).map(Vec::as_slice))
    }

    fn range(&self, from: &[u8], to: Option<&[u8]>) -> Result<Entries<'_>> {
        Ok(range(&self.0, from, to))
    }
}

impl Write for MemoryWriter {
    fn put(&mut self, key: &[u8], value: &[u8]) -> Result {
        check_key(key)?;
        self.0.insert(key.to_vec(), value.to_vec());
        Ok(())
    }

    fn delete(&mut self, key: &[u8]) -> Result {
        self.0.remove(key);
        Ok(())
    }
}

impl Memory {
    // A panic elsewhere cannot leave a half-changed map: it is replaced whole.
    fn latest(&self) -> Arc<Map> {
        let committed = self.committed.read();
        Arc::clone(&committed.unwrap_or_else(PoisonError::into_inner))
    }
}

impl Store for Memory {
    type Reader<'s> = MemoryReader;
    type Writer<'t> = MemoryWriter;

    fn read(&self) -> Result<MemoryReader> {
        Ok(MemoryReader(self.latest()))
    }

    fn write<T, E: From<Error>>(
        &self,
        work: impl FnOnce(&mut MemoryWriter) -> Result<T, E>,
    ) -> Result<T, E> {
        let _turn = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut writer = MemoryWriter(Map::clone(&self.latest()));
        let result = work(&mut writer)?;
        let mut committed = self.committed.write();
        **committed
            .as_mut()
            .unwrap_or_else(|poisoned| poisoned.get_mut()) = Arc::new(writer.0);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::super::contract;
    use super::Memory;

    #[test]
    fn it_keeps_the_contract() {
        contract::all(Memory::default);
    }
}

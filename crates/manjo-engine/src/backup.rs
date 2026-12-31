//! Backups: making, restoring, and verifying them (RFC-0008 §3 to §5).

use std::fs::File;
use std::io::{BufRead as _, BufReader, BufWriter, Read as _, Write as _};
use std::path::{Path, PathBuf};

use manjo_graph::check::Depth;
use manjo_graph::copy::{self, Contents};
use manjo_graph::{Graph, Identity};
use manjo_store_redb::Redb;

use crate::database::{DATA, Database, prepare, random};
use crate::error::{Error, Result};
use crate::manifest::{
    CopyKind, FileInfo, Hashed, Manifest, VERSION, damage, flush, hex, io, make_copy, make_folder,
    open, remove, unusable,
};

const ENTRIES: &str = "entries.bin";
/// The file of a database that is being restored.
const RESTORING: &str = "restoring.redb";
/// The same, and what else the store makes for it.
const LEFT: [&str; 3] = [RESTORING, "restoring.redb.lock", "restoring.redb.new"];

/// How the entries begin.
const MAGIC: &[u8; 8] = b"MANJOBAK";
/// The cache of a database that is only written once and checked.
pub(crate) const CACHE: usize = 256 << 20;

/// The entries of a backup, in the order of the file. It ends with an error unless the
/// file has the size and the hash that the manifest says.
struct Entries<'m> {
    file: Hashed<BufReader<File>>,
    info: &'m FileInfo,
    path: PathBuf,
    over: bool,
}

impl<'m> Entries<'m> {
    fn open(backup: &Path, manifest: &'m Manifest) -> Result<Self> {
        let info = manifest.file(ENTRIES)?;
        let path = backup.join(ENTRIES);
        let file = open(&path)?;
        let bytes = file.metadata().map_err(io(&path))?.len();
        if bytes != info.bytes {
            let should = info.bytes;
            let message = format!("{ENTRIES} has {bytes} bytes, and {should} belong to it");
            return Err(damage(message));
        }
        let mut entries = Self {
            file: Hashed::new(BufReader::with_capacity(1 << 20, file)),
            info,
            path,
            over: false,
        };
        let head = entries.bytes(MAGIC.len() + 4)?;
        if head != [&MAGIC[..], &VERSION.to_be_bytes()].concat() {
            return Err(damage(format!("{ENTRIES} does not begin as it should")));
        }
        Ok(entries)
    }

    /// The next bytes. Their number may be damaged, so it is compared with what is left.
    fn bytes(&mut self, count: usize) -> Result<Vec<u8>> {
        let left = self.info.bytes - self.file.bytes;
        if count as u64 > left {
            return Err(damage(format!("{ENTRIES} ends within an entry")));
        }
        let mut bytes = vec![0; count];
        let read = self.file.inner.read_exact(&mut bytes);
        read.map_err(io(&self.path))?;
        self.file.note(&bytes);
        Ok(bytes)
    }

    fn entry(&mut self) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        if self.file.bytes == self.info.bytes {
            let rest = self.file.inner.fill_buf().map_err(io(&self.path))?;
            let has_grown = !rest.is_empty();
            return match has_grown || self.file.info() != *self.info {
                true => Err(damage(format!("the hash of {ENTRIES} is wrong"))),
                false => Ok(None),
            };
        }
        let length = self.bytes(2)?;
        let key = self.bytes(usize::from(u16::from_be_bytes([length[0], length[1]])))?;
        let length = self.bytes(4)?;
        let length = u32::from_be_bytes([length[0], length[1], length[2], length[3]]);
        let value = self.bytes(length as usize)?;
        Ok(Some((key, value)))
    }
}

impl Iterator for Entries<'_> {
    type Item = Result<(Vec<u8>, Vec<u8>)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.over {
            return None;
        }
        let entry = self.entry().transpose();
        self.over = !matches!(entry, Some(Ok(_)));
        entry
    }
}

/// Whether the manifest describes these entries.
fn fits(manifest: &Manifest, contents: &Contents) -> Result<()> {
    let files = manifest.files.clone();
    let of_entries = Manifest {
        engine: manifest.engine.clone(),
        ..Manifest::new(
            CopyKind::Backup,
            contents.clone(),
            manifest.taken_at_ms,
            files,
        )
    };
    match of_entries == *manifest && manifest.files.len() == 1 {
        true => Ok(()),
        false => Err(damage("the manifest does not describe the entries")),
    }
}

impl Database {
    /// Copies the latest state into a new folder, while others go on writing. All that
    /// is stored is read and its checksums are compared, so there is no backup of a
    /// damaged database. The copy is not encrypted. Nobody knows whether it can be
    /// restored until [`Database::verify`] has tried.
    ///
    /// The folder must not be there, or be empty, or hold what is left of a backup that
    /// was interrupted. A folder without a `manifest.json` is no backup.
    ///
    /// ```
    /// # use manjo_engine::{Database, Depth, Error};
    /// # let place = std::env::temp_dir().join(format!("manjo-backup-{}", std::process::id()));
    /// # let db = Database::open_in_memory()?;
    /// # db.push(r#"{"format": 1, "nodeTypes": {"Service": {}}}"#, false)?;
    /// db.backup(place.join("monday"))?;
    /// Database::verify(place.join("monday"), Depth::Full)?;
    /// // Later, after a loss:
    /// Database::restore(place.join("monday"), place.join("restored"))?;
    /// let restored = Database::open(place.join("restored"))?;
    /// # assert!(restored.snapshot()?.catalog().node_type("Service").is_some());
    /// # drop(restored);
    /// # std::fs::remove_dir_all(&place).unwrap();
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// `corrupt` for damage in the database, `storage_full`, or `storage_failed`, also
    /// if the folder holds something else. The database does not change.
    pub fn backup(&self, to: impl AsRef<Path>) -> Result<Manifest> {
        let to = to.as_ref();
        let path = to.join(ENTRIES);
        make_copy(to, self.folder(), &[ENTRIES], |file| {
            let taken_at = self.options.clock.now();
            let mut out = Hashed::new(BufWriter::with_capacity(1 << 20, file));
            let head = [&MAGIC[..], &VERSION.to_be_bytes()].concat();
            out.put(&head).map_err(io(&path))?;
            let contents = copy::dump(self.graph.store(), |key, value| {
                let too_long = |_| damage("an entry is too long");
                let lengths = (
                    u16::try_from(key.len()).map_err(too_long)?,
                    u32::try_from(value.len()).map_err(too_long)?,
                );
                let parts = [
                    &lengths.0.to_be_bytes()[..],
                    key,
                    &lengths.1.to_be_bytes(),
                    value,
                ];
                let mut parts = parts.into_iter();
                parts.try_for_each(|part| out.put(part)).map_err(io(&path))
            });
            let contents = contents.map_err(Error::of_read)?;
            out.inner.flush().map_err(io(&path))?;
            file.sync_all().map_err(io(&path))?;
            let files = [(ENTRIES.to_owned(), out.info())].into();
            Ok(Manifest::new(CopyKind::Backup, contents, taken_at, files))
        })
    }

    /// Makes a database from a backup, in a new folder, and checks all of it. It has
    /// the same ID as the one the backup was made from. What was committed after the
    /// backup is gone, so cursors from before are refused, and no ID that was given out
    /// since is given out again.
    ///
    /// The folder must not be there, or be empty, or hold what is left of a restore
    /// that was interrupted. Until the end, it cannot be opened as a database.
    ///
    /// # Errors
    ///
    /// `corrupt` if anything about the backup is not as it was written, `storage_full`,
    /// or `storage_failed`, also if the folder holds something else.
    pub fn restore(backup: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<Manifest> {
        let (backup, to) = (backup.as_ref(), to.as_ref());
        let manifest = Manifest::read(backup, CopyKind::Backup)?;
        make_folder(to, Some(backup))?;
        let lock = prepare(to, &LEFT).map_err(Error::of_read)?;
        let data = to.join(DATA);
        if data.exists() {
            let shown = to.display();
            return Err(unusable(format!("{shown} already holds a database")));
        }
        let clear = || LEFT.iter().try_for_each(|name| remove(&to.join(name)));
        clear()?;
        if let Err(error) = fill(backup, &manifest, &to.join(RESTORING)) {
            let _ = clear();
            return Err(error);
        }
        std::fs::rename(to.join(RESTORING), &data).map_err(io(&data))?;
        flush(to)?;
        let _ = clear();
        drop(lock);
        Ok(manifest)
    }

    /// Whether a backup can be restored. A full check does it, in a folder beside the
    /// backup that is removed again, and needs as much space as a restore. A quick one
    /// only reads the backup and compares its hashes and checksums, which shows damage
    /// but no mistake in what was stored.
    ///
    /// # Errors
    ///
    /// As for [`Database::restore`].
    pub fn verify(backup: impl AsRef<Path>, depth: Depth) -> Result<Manifest> {
        let backup = backup.as_ref();
        let manifest = Manifest::read(backup, CopyKind::Backup)?;
        if depth == Depth::Quick {
            let contents = copy::examine(Entries::open(backup, &manifest)?);
            fits(&manifest, &contents.map_err(Error::of_read)?)?;
            return Ok(manifest);
        }
        let whole = std::path::absolute(backup).map_err(io(backup))?;
        let name = whole.file_name().unwrap_or_default().display().to_string();
        let beside = format!("{name}.verifying-{}", &hex(&random()?)[..12]);
        let beside = whole.with_file_name(beside);
        let restored = Self::restore(backup, &beside);
        let removed = std::fs::remove_dir_all(&beside);
        let manifest = restored?;
        removed.map_err(io(&beside))?;
        Ok(manifest)
    }
}

/// Puts the entries of a backup into a new file, and checks it.
fn fill(backup: &Path, manifest: &Manifest, file: &Path) -> Result<()> {
    let store = Redb::open_with(file, CACHE).map_err(|error| Error::from(error).of_read())?;
    let entries = Entries::open(backup, manifest)?;
    let timeline = random()?;
    let contents = copy::load(&store, entries, timeline).map_err(Error::of_read)?;
    fits(manifest, &contents)?;
    let same = Identity {
        database: contents.database,
        timeline,
    };
    let read = |error: manjo_graph::Error| Error::from(error).of_read();
    let graph = Graph::open(store, same).map_err(read)?;
    let report = manjo_graph::check::inspect(&graph, Depth::Full).map_err(read)?;
    if let Some(first) = report.problems.first() {
        return Err(damage(format!("the backup is not sound: {first}")));
    }
    let there = [
        ("nodes", contents.all_nodes()),
        ("edges", contents.all_edges()),
    ];
    if there
        .iter()
        .any(|(name, count)| report.checked[name] != *count)
    {
        return Err(damage("the counts are not those of the backup"));
    }
    Ok(())
}

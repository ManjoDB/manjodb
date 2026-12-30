//! The file under redb. It notices what redb does not say: that space is running
//! out, before a commit needs it, and whether a commit reached the header.
//!
//! After any error of its storage, redb refuses all work until the file is opened
//! again, reading included. So a full disk must not become an error of the
//! storage, as long as that can be avoided.

use std::fs::File;
use std::io;
use std::ops::Bound;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use manjo_graph::store::{Error, Result};
use redb::backends::FileBackend;
use redb::{BackendError, StorageBackend};

type Answer<T = ()> = std::result::Result<T, BackendError>;

/// The storage of one opened store, shared by redb and the adapter.
#[derive(Clone, Debug)]
pub(crate) struct Disk(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    storage: Box<dyn StorageBackend>,
    /// The same file, to reserve space in it.
    file: Option<File>,
    room: Mutex<Room>,
    headers: AtomicU64,
    flush_failed: AtomicBool,
}

/// How much space there is for the file.
#[derive(Clone, Copy, Debug, Default)]
struct Room {
    /// The length that redb asked for, if there was no space for it. redb was
    /// told that all is well, and nothing may be committed until it is true.
    short: Option<u64>,
    /// Up to here, the disk has set space aside.
    reserved: u64,
    /// Whether that was made sure of for the file as it was found.
    checked: bool,
}

impl Disk {
    /// Uses a file, which must be open for reading and writing.
    pub fn file(file: File) -> io::Result<Self> {
        let same = file.try_clone()?;
        Ok(Self::new(Box::new(FileBackend::new(file)), Some(same)))
    }

    /// Uses any storage. Nothing can be reserved in it.
    pub fn storage(storage: impl StorageBackend) -> Self {
        Self::new(Box::new(storage), None)
    }

    fn new(storage: Box<dyn StorageBackend>, file: Option<File>) -> Self {
        Self(Arc::new(Inner {
            storage,
            file,
            room: Mutex::default(),
            headers: AtomicU64::new(0),
            flush_failed: AtomicBool::new(false),
        }))
    }

    fn room(&self) -> MutexGuard<'_, Room> {
        self.0.room.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the file grew without space for it since the last commit.
    pub fn is_short(&self) -> bool {
        self.room().short.is_some()
    }

    /// Gets the space that the file should have by now.
    pub fn make_room(&self) -> Result {
        let mut room = self.room();
        let done = match room.short {
            Some(len) => self.resize(&mut room, len),
            None if room.checked => Ok(()),
            // A crash or a copy can leave a file with holes.
            None => self
                .0
                .storage
                .len()
                .and_then(|len| self.reserve(&mut room, len)),
        };
        room.checked |= done.is_ok();
        done.map_err(|error| match &error {
            error if is_full(error) => Error::Full,
            error => Error::Io(error.to_string()),
        })
    }

    /// How often a header was written. A commit that failed before it wrote one
    /// has not happened.
    pub fn headers(&self) -> u64 {
        self.0.headers.load(Ordering::SeqCst)
    }

    /// Whether a flush has failed. Then nobody knows what the file holds, and
    /// only opening it again shows it.
    pub fn flush_failed(&self) -> bool {
        self.0.flush_failed.load(Ordering::SeqCst)
    }

    fn resize(&self, room: &mut Room, len: u64) -> Answer {
        self.0.storage.set_len(len)?;
        room.reserved = room.reserved.min(len);
        self.reserve(room, len)?;
        room.short = None;
        Ok(())
    }

    fn reserve(&self, room: &mut Room, len: u64) -> Answer {
        if let Some(file) = &self.0.file
            && room.reserved < len
        {
            reserve(file, room.reserved, len - room.reserved)?;
            room.reserved = len;
        }
        Ok(())
    }
}

/// Sets space aside. Linux lets a file grow without having space for it, and
/// then fails in the middle of a commit.
#[cfg(target_os = "linux")]
fn reserve(file: &File, from: u64, length: u64) -> io::Result<()> {
    use rustix::fs::{FallocateFlags, fallocate};
    use rustix::io::Errno;
    loop {
        return match fallocate(file, FallocateFlags::empty(), from, length) {
            Err(Errno::INTR) => continue,
            // The file system cannot. Then a full disk is noticed later.
            Err(Errno::OPNOTSUPP | Errno::NOSYS) => Ok(()),
            done => Ok(done?),
        };
    }
}

/// Windows sets space aside when a file grows. macOS does not, and there a full
/// disk is noticed later.
#[cfg(not(target_os = "linux"))]
fn reserve(_: &File, _: u64, _: u64) -> io::Result<()> {
    Ok(())
}

fn is_full(error: &BackendError) -> bool {
    matches!(error, BackendError::Io(io) if io.kind() == io::ErrorKind::StorageFull)
}

impl StorageBackend for Disk {
    fn len(&self) -> Answer<u64> {
        match self.room().short {
            Some(len) => Ok(len),
            None => self.0.storage.len(),
        }
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Answer {
        self.0.storage.read(offset, out)
    }

    fn set_len(&self, len: u64) -> Answer {
        let mut room = self.room();
        match self.resize(&mut room, len) {
            // The adapter gives the write up, and redb makes the file as short
            // as it was.
            Err(error) if is_full(&error) => {
                room.short = Some(len);
                Ok(())
            }
            done => done,
        }
    }

    fn sync_data(&self) -> Answer {
        let done = self.0.storage.sync_data();
        if done.is_err() {
            self.0.flush_failed.store(true, Ordering::SeqCst);
        }
        done
    }

    fn write(&self, offset: u64, data: &[u8]) -> Answer {
        if offset == 0 {
            // No header may count on space that is not there.
            if self.is_short() {
                return Err(io::Error::from(io::ErrorKind::StorageFull).into());
            }
            self.0.headers.fetch_add(1, Ordering::SeqCst);
        }
        self.0.storage.write(offset, data)
    }

    fn close(&self) -> Answer {
        self.0.storage.close()
    }

    fn try_lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Answer<bool> {
        self.0.storage.try_lock_range(start, end)
    }

    fn try_lock_shared_range(&self, start: Bound<u64>, end: Bound<u64>) -> Answer<bool> {
        self.0.storage.try_lock_shared_range(start, end)
    }

    fn lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Answer {
        self.0.storage.lock_range(start, end)
    }

    fn lock_shared_range(&self, start: Bound<u64>, end: Bound<u64>) -> Answer {
        self.0.storage.lock_shared_range(start, end)
    }

    fn unlock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Answer {
        self.0.storage.unlock_range(start, end)
    }

    fn query_lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Answer<bool> {
        self.0.storage.query_lock_range(start, end)
    }
}

//! A disk that forgets what was not flushed: [LazyFS], on Linux.
//!
//! LazyFS keeps what is written in its own memory, and passes it to the folder
//! underneath when it is flushed. Killing it is the power cut: what it still held
//! is gone, and a flush that was under way is left partly done.
//!
//! It passes new names, renames, and removals on at once. So it does **not** show
//! whether those survive a power cut.
//!
//! [LazyFS]: https://github.com/dsrhaslab/lazyfs

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::kill::start;

/// A file that is there once the disk is.
const MARK: &str = "mounted";

/// The disk of one job.
#[derive(Debug)]
pub(crate) struct Disk {
    program: PathBuf,
    config: PathBuf,
    /// What survives a cut.
    pub under: PathBuf,
    /// Where programs see the disk while it is mounted.
    pub seen: PathBuf,
}

/// A disk in use. Dropping it cuts the power.
#[derive(Debug)]
pub(crate) struct Mounted<'d> {
    disk: &'d Disk,
    process: Child,
}

impl Disk {
    pub fn new(program: &Path, folder: &Path) -> io::Result<Self> {
        let folder = std::path::absolute(folder)?;
        let disk = Self {
            program: program.to_owned(),
            config: folder.join("lazyfs.toml"),
            under: folder.join("under"),
            seen: folder.join("seen"),
        };
        std::fs::create_dir_all(&disk.under)?;
        std::fs::create_dir_all(&disk.seen)?;
        std::fs::write(disk.under.join(MARK), "")?;
        let commands = folder.join("commands");
        let config = format!(
            "[faults]\nfifo_path={commands:?}\n\
             [cache]\napply_eviction=false\n\
             [cache.simple]\ncustom_size=\"256mb\"\nblocks_per_page=1\n\
             [filesystem]\nlog_all_operations=false\nlogfile=\"\"\n"
        );
        std::fs::write(&disk.config, config)?;
        Ok(disk)
    }

    pub fn mount(&self) -> io::Result<Mounted<'_>> {
        let mut command = Command::new(&self.program);
        command
            .arg(&self.seen)
            .arg("--config-path")
            .arg(&self.config)
            .args(["-o", "allow_other", "-o", "modules=subdir", "-o"])
            .arg(format!("subdir={}", self.under.display()))
            .arg("-f")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let process = start(&mut command)?;
        let mut mounted = Mounted {
            disk: self,
            process,
        };
        let until = Instant::now() + Duration::from_secs(10);
        while !self.seen.join(MARK).exists() {
            if mounted.process.try_wait()?.is_some() || Instant::now() > until {
                return Err(io::Error::other("LazyFS did not start"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(mounted)
    }
}

impl Mounted<'_> {
    /// Cuts the power. Programs that use the disk get errors from then on.
    pub fn cut(&mut self) -> io::Result<()> {
        self.process.kill()?;
        self.process.wait().map(drop)
    }
}

impl Drop for Mounted<'_> {
    fn drop(&mut self) {
        let _ = self.cut();
        // The name stays taken until then, even with nothing behind it.
        let mut unmount = Command::new("fusermount3");
        unmount.args(["-u", "-z"]).arg(&self.disk.seen);
        let started = start(unmount.stderr(Stdio::null()));
        let _ = started.and_then(|mut process| process.wait());
    }
}

//! How long everyone waits when a store was not closed: after a crash, and after a
//! disk that became full during a commit (RFC-0004 §9).

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use manjo_graph::store::{Read as _, Store as _, Write as _};
use manjo_store_redb::Redb;

use crate::place::{Kind, Place, Result};

/// A key that no graph uses. It is gone again in the end.
const KEY: &[u8] = &[0xff];

/// Makes a commit and ends without closing the store.
pub fn leave(folder: &Path) -> Result<String> {
    let store = Redb::open(folder.join("data.redb"))?;
    store.write(|write| write.put(KEY, b"left open"))?;
    std::process::exit(0);
}

/// Times opening the store in this folder after it was left open, and after it was
/// closed.
pub fn run(folder: &Path) -> Result<String> {
    let place = Place::existing(folder);
    let file = place.file(Kind::Redb).ok_or("it has no file")?;
    let size = std::fs::metadata(&file)?.len() as f64 / 1e9;
    let mut lines = vec![format!("{size:.2} GB")];
    for _ in 0..3 {
        let mut child = Command::new(std::env::current_exe()?);
        let left = child.arg("reopen").arg(folder).args(["--leave", "yes"]);
        if !left.status()?.success() {
            return Err("the store could not be left open".into());
        }
        let time = || -> Result<f64> {
            let began = Instant::now();
            let store = Redb::open(&file)?;
            assert!(
                store.read()?.get(KEY)?.is_some(),
                "the last commit is there"
            );
            Ok(began.elapsed().as_secs_f64())
        };
        lines.push(format!(
            "left open {:.2} s, closed {:.3} s",
            time()?,
            time()?
        ));
    }
    Redb::open(&file)?.write(|write| write.delete(KEY))?;
    Ok(lines.join("\n"))
}

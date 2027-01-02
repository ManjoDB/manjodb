//! Who may use the server (RFC-0012 §3): a file beside the data, with the hash of each
//! token. A backup of the database does not have it.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use manjo_core::parse_strict;
use serde_json::{Value as Json, json};
use sha2::{Digest as _, Sha256};

/// The file with the logins.
const FILE: &str = "tokens.json";
/// The file with the token of the first login.
pub const ADMIN_TOKEN: &str = "admin.token";
/// Whoever changes the logins holds this one.
const LOCK: &str = "tokens.lock";
const PREFIX: &str = "manjo_";
/// The server looks at the file again after this long.
const FRESH: Duration = Duration::from_millis(500);

/// What a login may do. Each may do what those before it may.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// Ask.
    Reader,
    /// Ask and write.
    Writer,
    /// So far, the same.
    Admin,
}

impl Role {
    /// The role with this name.
    pub fn named(name: &str) -> Option<Self> {
        let all = [Self::Reader, Self::Writer, Self::Admin];
        all.into_iter().find(|role| role.name() == name)
    }

    /// Its name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Reader => "reader",
            Self::Writer => "writer",
            Self::Admin => "admin",
        }
    }
}

/// A login, without its token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    /// Its name. Receipts and the log have it, so it is never used again.
    pub label: String,
    /// What it may do.
    pub role: Role,
    /// When it was made, in milliseconds since 1970.
    pub created_at_ms: u64,
    /// When it was revoked, if it was.
    pub revoked_at_ms: Option<u64>,
    /// The SHA-256 of the token.
    hash: [u8; 32],
}

/// Why the logins could not be read or changed.
#[derive(Debug)]
pub enum LoginError {
    /// What was asked for makes no sense.
    Refused(String),
    /// The file cannot be read or written, or is damaged.
    Failed(String),
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Refused(message) | Self::Failed(message)) = self;
        f.write_str(message)
    }
}

impl std::error::Error for LoginError {}

type Result<T> = std::result::Result<T, LoginError>;

fn failed(what: &str) -> impl Fn(io::Error) -> LoginError + '_ {
    move |error| LoginError::Failed(format!("{what}: {error}"))
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<[u8; 32]> {
    let digits: Vec<u8> = text
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()?;
    let pairs = digits.as_chunks::<2>();
    let bytes: Vec<u8> = pairs.0.iter().map(|[high, low]| high << 4 | low).collect();
    (pairs.1.is_empty())
        .then(|| bytes.try_into().ok())
        .flatten()
}

/// 32 random bytes in base64url.
fn new_token() -> Result<String> {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| LoginError::Failed(format!("no random numbers: {error}")))?;
    let mut token = PREFIX.to_owned();
    for three in bytes.chunks(3) {
        let whole = (0..3).fold(0_u32, |all, n| {
            all << 8 | u32::from(three.get(n).copied().unwrap_or(0))
        });
        for n in 0..=three.len() {
            token.push(char::from(DIGITS[(whole >> (18 - 6 * n) & 63) as usize]));
        }
    }
    Ok(token)
}

/// Makes a file that only its owner can read, where the system has such a thing. On
/// Windows it has the permissions of its folder.
fn private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    // The mode above is only for a file that was not there.
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(file)
}

fn read(folder: &Path) -> Result<Vec<Login>> {
    let path = folder.join(FILE);
    let damaged = || LoginError::Failed(format!("{FILE} is damaged"));
    let text = match std::fs::read_to_string(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        text => text.map_err(failed(FILE))?,
    };
    let file = parse_strict(&text).map_err(|_| damaged())?;
    if file["format"] != 1 {
        return Err(damaged());
    }
    let all = file["logins"].as_array().ok_or_else(damaged)?.iter();
    let all = all.map(|one| {
        Some(Login {
            label: one["label"].as_str()?.to_owned(),
            role: Role::named(one["role"].as_str()?)?,
            created_at_ms: one["created_at_ms"].as_u64()?,
            revoked_at_ms: match &one["revoked_at_ms"] {
                Json::Null => None,
                time => Some(time.as_u64()?),
            },
            hash: from_hex(one["sha256"].as_str()?)?,
        })
    });
    all.collect::<Option<_>>().ok_or_else(damaged)
}

/// Changes the logins. Nobody ever sees half of a change.
fn change<T>(folder: &Path, work: impl FnOnce(&mut Vec<Login>) -> Result<T>) -> Result<T> {
    let lock = private(&folder.join(LOCK)).map_err(failed(LOCK))?;
    lock.lock().map_err(failed(LOCK))?;
    let mut all = read(folder)?;
    let done = work(&mut all)?;
    let logins = all.iter().map(|login| {
        json!({"label": login.label, "role": login.role.name(), "sha256": hex(&login.hash),
               "created_at_ms": login.created_at_ms, "revoked_at_ms": login.revoked_at_ms})
    });
    let file = json!({"format": 1, "logins": logins.collect::<Vec<_>>()});
    let new = folder.join(format!("{FILE}.new"));
    let write = || {
        let mut file_ = private(&new)?;
        file_.write_all(format!("{file:#}\n").as_bytes())?;
        file_.sync_all()?;
        drop(file_);
        std::fs::rename(&new, folder.join(FILE))
    };
    write().map_err(failed(FILE))?;
    Ok(done)
}

/// Makes a login and returns its token, which nobody can read again.
///
/// # Errors
///
/// If the label is taken, was ever used, or cannot be one.
pub fn create(folder: &Path, label: &str, role: Role) -> Result<String> {
    let fits = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if !(1..=64).contains(&label.len()) || !label.chars().all(fits) {
        let message = "a label has 1 to 64 letters, digits, `-`, `_`, or `.`";
        return Err(LoginError::Refused(message.to_owned()));
    }
    if label == "local" {
        let message = "`local` stands for writes without a server";
        return Err(LoginError::Refused(message.to_owned()));
    }
    let token = new_token()?;
    change(folder, |all| {
        if all.iter().any(|login| login.label == label) {
            let message = format!("`{label}` was used before, and a label is used only once");
            return Err(LoginError::Refused(message));
        }
        all.push(Login {
            label: label.to_owned(),
            role,
            created_at_ms: now(),
            revoked_at_ms: None,
            hash: hash(&token),
        });
        Ok(())
    })?;
    Ok(token)
}

/// Makes the login `admin`, and leaves its token in a file of the folder.
///
/// # Errors
///
/// As for [`create`].
pub fn create_admin(folder: &Path) -> Result<PathBuf> {
    let token = create(folder, "admin", Role::Admin)?;
    let path = folder.join(ADMIN_TOKEN);
    let file = private(&path);
    let written = file.and_then(|mut file| file.write_all(format!("{token}\n").as_bytes()));
    written.map_err(failed(ADMIN_TOKEN))?;
    Ok(path)
}

/// All logins, revoked ones included, in the order in which they were made.
///
/// # Errors
///
/// If the file cannot be read.
pub fn list(folder: &Path) -> Result<Vec<Login>> {
    read(folder)
}

/// Ends a login. A server notices within a second.
///
/// # Errors
///
/// If there is none with this label, or it has ended before.
pub fn revoke(folder: &Path, label: &str) -> Result<()> {
    change(folder, |all| {
        let found = all.iter_mut().find(|login| login.label == label);
        match found {
            Some(login) if login.revoked_at_ms.is_none() => {
                login.revoked_at_ms = Some(now());
                Ok(())
            }
            Some(_) => Err(LoginError::Refused(format!("`{label}` is revoked already"))),
            None => Err(LoginError::Refused(format!("there is no login `{label}`"))),
        }
    })
}

/// The logins as the server sees them.
pub(crate) struct Logins {
    folder: PathBuf,
    seen: Mutex<Seen>,
}

struct Seen {
    at: Instant,
    /// What the file looked like.
    file: Option<(SystemTime, u64)>,
    logins: Vec<Login>,
}

impl Logins {
    pub fn open(folder: &Path) -> Result<Self> {
        let file = Self::look(folder);
        let logins = read(folder)?;
        let seen = Mutex::new(Seen {
            at: Instant::now(),
            file,
            logins,
        });
        Ok(Self {
            folder: folder.to_owned(),
            seen,
        })
    }

    fn look(folder: &Path) -> Option<(SystemTime, u64)> {
        let file = std::fs::metadata(folder.join(FILE)).ok()?;
        Some((file.modified().ok()?, file.len()))
    }

    /// Whose token this is. If the file has become unreadable, nobody's.
    pub fn whose(&self, token: &str) -> Option<Login> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.at.elapsed() >= FRESH {
            let file = Self::look(&self.folder);
            if file != seen.file {
                seen.logins = read(&self.folder).unwrap_or_default();
                seen.file = file;
            }
            seen.at = Instant::now();
        }
        // Comparing hashes tells nobody how much of a token was right.
        let hash = hash(token);
        let mut valid = seen
            .logins
            .iter()
            .filter(|login| login.revoked_at_ms.is_none());
        valid.find(|login| login.hash == hash).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Place(PathBuf);
    impl Place {
        fn new(name: &str) -> Self {
            let place =
                std::env::temp_dir().join(format!("manjo-logins-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&place);
            std::fs::create_dir_all(&place).unwrap();
            Self(place)
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_token_is_long_and_never_the_same() {
        let all: std::collections::BTreeSet<String> =
            (0..1000).map(|_| new_token().unwrap()).collect();
        assert_eq!(all.len(), 1000);
        let fits = |token: &String| {
            token.len() == 49 && token.starts_with(PREFIX) && !token.contains(['+', '/', '='])
        };
        assert!(all.iter().all(fits));
        // Every letter occurs, so no bits are lost.
        let letters: std::collections::BTreeSet<char> =
            all.iter().flat_map(|token| token[6..].chars()).collect();
        assert_eq!(letters.len(), 64);
    }

    #[test]
    fn a_login_lasts_until_it_is_revoked() {
        let place = Place::new("lasts");
        let token = create(&place.0, "web", Role::Writer).unwrap();
        let logins = Logins::open(&place.0).unwrap();
        let found = logins.whose(&token).unwrap();
        assert_eq!((found.label.as_str(), found.role), ("web", Role::Writer));
        for wrong in [
            "",
            "manjo_",
            &token[..48],
            &token.to_lowercase(),
            &format!("{token} "),
        ] {
            assert!(logins.whose(wrong).is_none(), "{wrong}");
        }
        // One that is made later, and one that ends, while the server runs.
        let later = create(&place.0, "import", Role::Reader).unwrap();
        revoke(&place.0, "web").unwrap();
        std::thread::sleep(FRESH + Duration::from_millis(50));
        assert!(logins.whose(&later).is_some());
        assert!(logins.whose(&token).is_none());
        // A damaged file lets nobody in.
        std::fs::write(place.0.join(FILE), "{}").unwrap();
        std::thread::sleep(FRESH + Duration::from_millis(50));
        assert!(logins.whose(&later).is_none());
        assert!(Logins::open(&place.0).is_err());
    }

    #[test]
    fn a_label_is_used_only_once() {
        let place = Place::new("once");
        create(&place.0, "web", Role::Reader).unwrap();
        revoke(&place.0, "web").unwrap();
        let long = "x".repeat(65);
        for label in ["web", "local", "", "a b", "é", "a/b", &long] {
            let refused = create(&place.0, label, Role::Reader);
            assert!(matches!(refused, Err(LoginError::Refused(_))), "{label}");
        }
        assert!(revoke(&place.0, "web").is_err() && revoke(&place.0, "nobody").is_err());
        assert_eq!(list(&place.0).unwrap().len(), 1);
    }

    #[test]
    fn the_file_has_no_token_and_is_private() {
        let place = Place::new("private");
        let path = create_admin(&place.0).unwrap();
        let token = std::fs::read_to_string(&path).unwrap();
        let file = std::fs::read_to_string(place.0.join(FILE)).unwrap();
        assert!(!file.contains(token.trim()) && !file.contains(&token.trim()[6..]));
        #[cfg(unix)]
        for name in [FILE, ADMIN_TOKEN, LOCK] {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(place.0.join(name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }

    #[test]
    fn many_can_make_logins_at_once() {
        let place = Place::new("many");
        std::thread::scope(|scope| {
            for n in 0..20 {
                let folder = &place.0;
                scope.spawn(move || create(folder, &format!("login-{n}"), Role::Reader).unwrap());
            }
        });
        assert_eq!(list(&place.0).unwrap().len(), 20);
    }
}

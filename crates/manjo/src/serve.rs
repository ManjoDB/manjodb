//! `manjo serve` and `manjo token` (RFC-0012).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use manjo_server::{ADMIN_TOKEN, Limits, LoginError, PORT, Role, Server};
use serde_json::json;

use crate::data::{json as as_json, options, there, usage};
use crate::failure::{Failure, failed};
use crate::output::table;

/// The login that comes with a new database, and what to say about it.
pub(crate) fn first(folder: &Path) -> Result<String, Failure> {
    // A folder can have logins from a database that was there before.
    if manjo_server::list(folder)
        .map_err(refused)?
        .iter()
        .any(|login| login.label == "admin")
    {
        return Ok(String::new());
    }
    let path = manjo_server::create_admin(folder).map_err(refused)?;
    let mut said = format!("the token of the login `admin` is in {}\n", path.display());
    if !is_private(folder) {
        said += &format!(
            "Others who use this computer may be able to read it: the folder is not inside your own. Protect {} and tokens.json.\n",
            ADMIN_TOKEN
        );
    }
    Ok(said)
}

/// Whether only the owner can read new files here. On Linux they are made like that. On
/// Windows they have the permissions of the folder, which are right inside that of the
/// user.
fn is_private(folder: &Path) -> bool {
    if cfg!(unix) {
        return true;
    }
    let full = |path: PathBuf| path.canonicalize().ok();
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .and_then(full);
    let folder = full(folder.to_owned());
    folder
        .zip(home)
        .is_some_and(|(folder, home)| folder.starts_with(home))
}

fn refused(error: LoginError) -> Failure {
    failed(error)
}

/// `manjo serve`. It returns when the server has been stopped.
pub(crate) fn serve(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder, port], []) = options(arguments, ["--data-dir", "--port"], [])?;
    let (None, Some(folder)) = (free, folder) else {
        return Err(usage("`serve` needs `--data-dir`"));
    };
    let port = match port {
        None => PORT,
        Some(port) => {
            let port = port.to_string_lossy().parse();
            port.map_err(|_| usage("`--port` is a number from 0 to 65535"))?
        }
    };
    let folder = there(&folder)?;
    let log = Arc::new(|line: &str| eprintln!("{line}"));
    let server = Server::open(folder, port, Limits::default(), log).map_err(failed)?;
    eprintln!("listening on http://127.0.0.1:{}", server.port());
    let logins = manjo_server::list(folder).map_err(refused)?;
    if logins.iter().all(|login| login.revoked_at_ms.is_some()) {
        eprintln!("There is no login yet. Make one with `manjo token create`.");
    }
    server.run(manjo_server::asked_to_stop()).map_err(failed)?;
    Ok(String::new())
}

/// A label and a folder that holds a database.
fn about(
    free: Option<PathBuf>,
    folder: Option<PathBuf>,
    command: &str,
) -> Result<(String, PathBuf), Failure> {
    let (Some(label), Some(folder)) = (free, folder) else {
        return Err(usage(&format!(
            "`{command}` needs a label and `--data-dir`"
        )));
    };
    there(&folder)?;
    Ok((label.to_string_lossy().into_owned(), folder))
}

/// `manjo token create`.
pub(crate) fn create(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder, role], []) = options(arguments, ["--data-dir", "--role"], [])?;
    let (label, folder) = about(free, folder, "token create")?;
    let role = role.and_then(|role| Role::named(&role.to_string_lossy()));
    let role = role.ok_or_else(|| usage("`--role` is `reader`, `writer`, or `admin`"))?;
    let token = manjo_server::create(&folder, &label, role).map_err(refused)?;
    // Only the token goes to the output, so that a script can take it.
    eprintln!("This is the token of `{label}`. It cannot be shown again.");
    Ok(format!("{token}\n"))
}

/// `manjo token list`.
pub(crate) fn list(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder, format], []) = options(arguments, ["--data-dir", "--format"], [])?;
    let (None, Some(folder)) = (free, folder) else {
        return Err(usage("`token list` needs `--data-dir`"));
    };
    let logins = manjo_server::list(there(&folder)?).map_err(refused)?;
    if as_json(format)? {
        let logins = logins.iter().map(|login| {
            json!({"label": login.label, "role": login.role.name(),
                   "created_at_ms": login.created_at_ms, "revoked_at_ms": login.revoked_at_ms})
        });
        return Ok(format!(
            "{:#}\n",
            json!({"logins": logins.collect::<Vec<_>>()})
        ));
    }
    let rows = logins.iter().map(|login| {
        let state = if login.revoked_at_ms.is_some() {
            "revoked"
        } else {
            "valid"
        };
        vec![
            login.label.clone(),
            login.role.name().to_owned(),
            state.to_owned(),
        ]
    });
    Ok(table(
        &["label", "role", "state"],
        &rows.collect::<Vec<_>>(),
    ))
}

/// `manjo token revoke`.
pub(crate) fn revoke(arguments: &[String]) -> Result<String, Failure> {
    let (free, [folder], []) = options(arguments, ["--data-dir"], [])?;
    let (label, folder) = about(free, folder, "token revoke")?;
    manjo_server::revoke(&folder, &label).map_err(refused)?;
    Ok(format!("`{label}` is revoked\n"))
}

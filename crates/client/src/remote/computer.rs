//! This computer's own sign-in, which every repository the user tracks gets
//! its access by. The key opens no store itself.
use super::{
    Access, Endpoint, Machine, PAIRED, Remote, Transport, decode, paired, private_file,
    validate_token,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use substate_protocol::{
    RepositoryId,
    pairing::{self, COMPUTER, CONNECT, Connect, Enrol, Grant},
};
use ureq::Error;

const FILE: &str = "computer.json";
/// Held while the sign-in or a repository's access is looked up and saved.
const LOCK: &str = "computer.lock";

const SIGNED_OUT: &str = "this computer was signed out. Run substate login to sign in again";
const FULL: &str =
    "your workspace has as many repositories as it can hold. Delete one under Settings first";
const NAMELESS: &str = "this repository has no Git remote to name it by. Ask the user what to call \
it, then run substate start --repository-name NAME";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Computer {
    pub(super) endpoint: Endpoint,
    pub(super) key: String,
}

/// Whether this computer signed in as a whole.
pub fn signed_in(base: &Path) -> io::Result<bool> {
    base.join(FILE).try_exists()
}

fn read(base: &Path) -> Result<Option<Computer>, &'static str> {
    if !signed_in(base).map_err(|_| "cannot read service configuration")? {
        return Ok(None);
    }
    serde_json::from_str(&private_file(base, FILE)?)
        .map(Some)
        .map_err(|_| "invalid sign-in on this computer")
}

fn lock(base: &Path) -> Result<File, &'static str> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .mode(0o600)
        .write(true)
        .open(base.join(LOCK))
        .and_then(|file| file.lock().map(|()| file))
        .map_err(|_| "cannot lock the Substate home")
}

impl Computer {
    pub(super) fn save(&self, base: &Path) -> Result<(), &'static str> {
        validate_token(&self.key)?;
        super::replace(base, FILE, self)
    }

    /// Say what this computer is called, or only that it has its key.
    pub(super) fn introduce(&self, transport: &Transport) {
        let _ = match super::hostname() {
            Some(name) => transport.attempt(pairing::NAME, &name, Some(&self.key), None),
            None => transport.attempt(COMPUTER, &Enrol { key: None }, Some(&self.key), None),
        };
    }

    pub(super) fn remote(&self, transport: &Transport) -> Remote {
        Remote {
            transport: transport.clone(),
            access: Access::Fixed(self.key.clone()),
            repository: None,
        }
    }
}

/// The computer's sign-in, once each of these homes that was signed in for
/// its repository alone belongs to it. The first gets the computer its key.
fn gather(base: &Path, homes: &[PathBuf]) -> Result<Option<Computer>, &'static str> {
    let mut computer = read(base)?;
    for home in homes {
        let Ok(Some(Machine {
            endpoint,
            token,
            cloud: None,
            ..
        })) = paired(home)
        else {
            continue;
        };
        if computer.as_ref().is_some_and(|c| c.endpoint != endpoint) {
            continue;
        }
        let transport = endpoint.connect();
        let request = Enrol {
            key: computer.as_ref().map(|c| c.key.clone()),
        };
        match transport.attempt(COMPUTER, &request, Some(&token), None)? {
            Ok(reply) if reply.status() == 200 => {
                let Grant { token: key } = decode(reply)?;
                let made = Computer { endpoint, key };
                made.save(base)?;
                made.introduce(&transport);
                computer = Some(made);
            }
            // It is this computer's already.
            Ok(_) => {}
            // Its access ended, or belongs to another account or computer.
            Err(Error::StatusCode(401 | 404 | 405 | 409)) => {}
            Err(error) => return Err(transport.failure(COMPUTER, &error)),
        }
    }
    Ok(computer)
}

/// Have these homes' access belong to this computer, signing it in by the
/// first that was given before computers signed in as a whole.
pub fn enrol(base: &Path, homes: &[PathBuf]) -> Result<bool, &'static str> {
    let _guard = lock(base)?;
    gather(base, homes).map(|computer| computer.is_some())
}

/// Whether this computer is signed in, as far as the service can be asked.
pub fn standing(base: &Path, homes: &[PathBuf]) -> Result<bool, &'static str> {
    let _guard = lock(base)?;
    let Some(Computer { endpoint, key }) = read(base)? else {
        return gather(base, homes).map(|computer| computer.is_some());
    };
    let asked = endpoint
        .connect()
        .attempt(COMPUTER, &Enrol { key: None }, Some(&key), None)?;
    Ok(!matches!(asked, Err(Error::StatusCode(401))))
}

/// Whether the service has taken away what this home has access to: its
/// repository was deleted, or its computer signed out. False if it can't say.
pub fn refused(home: &Path) -> bool {
    let Ok(Some(Machine {
        endpoint,
        token,
        cloud: None,
        ..
    })) = paired(home)
    else {
        return false;
    };
    // No computer has this key, so asking changes nothing.
    let request = Enrol {
        key: Some("none".into()),
    };
    let asked = endpoint
        .connect()
        .attempt(COMPUTER, &request, Some(&token), None);
    matches!(asked, Ok(Err(Error::StatusCode(401))))
}

/// Forget access that was refused, so that the next start asks for it anew.
pub fn disconnect(home: &Path) -> io::Result<()> {
    super::analytics::forget_account(home);
    match fs::remove_file(home.join(PAIRED)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Get this computer access to a repository, in the home that `home` makes
/// for it. Does nothing on one that isn't signed in.
pub fn connect(
    base: &Path,
    homes: &[PathBuf],
    repository: RepositoryId,
    name: Option<String>,
    home: impl FnOnce() -> io::Result<PathBuf>,
) -> io::Result<()> {
    let refused = io::Error::other::<&'static str>;
    let _guard = lock(base).map_err(refused)?;
    let known = match read(base).map_err(refused)? {
        None => gather(base, homes).map_err(refused)?,
        known => known,
    };
    let Some(Computer { endpoint, key }) = known else {
        return Ok(());
    };
    let repository_name = name.ok_or_else(|| refused(NAMELESS))?;
    let home = home()?;
    // Another worktree's start got it while this one waited.
    if paired(&home).map_err(refused)?.is_some() {
        return Ok(());
    }
    let transport = endpoint.connect();
    let reply = transport
        .attempt(CONNECT, &Connect { repository_name }, Some(&key), None)
        .map_err(refused)?
        .map_err(|error| {
            refused(match error {
                Error::StatusCode(401) => SIGNED_OUT,
                Error::StatusCode(409) => FULL,
                error => transport.failure(CONNECT, &error),
            })
        })?;
    let Grant { token } = decode(reply).map_err(refused)?;
    let machine = Machine {
        endpoint,
        token,
        repository,
        cloud: None,
    };
    machine.save(&home).map_err(refused)
}

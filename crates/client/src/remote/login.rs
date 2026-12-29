//! A challenge is never a credential. Only the approved grant is persisted,
//! together with its TLS destination and the local Git common-directory ID.
use super::{DAEMON_LOCK, Endpoint, Machine, PAIRED, PAIRING, STARTUP_LOCK, validate_token};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};
use substate_protocol::{
    RepositoryId,
    pairing::{Challenge, Grant, POLL, Poll, RepositoryStart, START},
};

const HOME: &str = "login requires a fresh private SUBSTATE_HOME without existing credentials";
const INVALID: &str = "invalid login challenge";
const EXPIRED: &str = "login expired. Run substate login again";

fn fresh(home: &Path) -> Result<(), &'static str> {
    for entry in fs::read_dir(home).map_err(|_| HOME)? {
        let entry = entry.map_err(|_| HOME)?;
        let name = entry.file_name();
        // The base daemon lock excludes active local observers during pairing.
        if name
            .to_str()
            .and_then(|s| s.strip_prefix(super::LOCAL))
            .is_some_and(super::valid_prefix)
            && entry.file_type().map_err(|_| HOME)?.is_dir()
        {
            continue;
        }
        // The counting values outlive a failed or repeated login: neither is a credential.
        if name != DAEMON_LOCK
            && name != STARTUP_LOCK
            && name != super::CLOUD_LOCK
            && name != super::analytics::INSTALL
            && name != super::analytics::KEPT_ACCOUNT
            && name != super::TRACKING
            && name != super::TITLES
            && name != super::OFFERED
            && name != super::UPDATES
            && name != super::UPDATE_LOCK
            && name != super::UPDATE_LOOKED
        {
            return Err(HOME);
        }
    }
    Ok(())
}

fn install(home: &Path, machine: &Machine) -> Result<(), &'static str> {
    validate_token(&machine.token)?;
    fresh(home)?;
    // Publish a complete file without replacing an existing grant, even if
    // a second writer appears between the freshness check and publication.
    let tmp = home.join(PAIRING);
    let mut file = OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|_| HOME)?;
    let result = (|| {
        serde_json::to_writer(&mut file, machine).map_err(|_| "cannot save machine credentials")?;
        file.sync_all()
            .map_err(|_| "cannot save machine credentials")?;
        fs::hard_link(&tmp, home.join(PAIRED)).map_err(|_| HOME)
    })();
    let _ = fs::remove_file(tmp);
    result
}

fn valid_code(code: &str) -> bool {
    code.len() == 9
        && code.bytes().enumerate().all(|(i, b)| {
            if i == 4 {
                b == b'-'
            } else {
                b.is_ascii_uppercase() || b.is_ascii_digit()
            }
        })
}

fn approve(
    challenge: Challenge,
    origin: &str,
    out: &mut impl Write,
    mut wait: impl FnMut(Duration) -> Duration,
    mut poll: impl FnMut(&Poll) -> Result<Option<Grant>, &'static str>,
) -> Result<Grant, &'static str> {
    if !valid_code(&challenge.user_code)
        || challenge.device_code.is_empty()
        || challenge.interval == 0
        || challenge.interval >= challenge.expires_in
        || challenge.expires_in > 3600
    {
        return Err(INVALID);
    }
    let minutes = (challenge.expires_in / 60).max(1);
    writeln!(
        out,
        "To connect this computer, sign in and enter the code:\n\n  {origin}/app/start\n  {}\n\n\
         Waiting for that. The code lasts {minutes} minute{}.",
        challenge.user_code,
        if minutes == 1 { "" } else { "s" }
    )
    .and_then(|()| out.flush())
    .map_err(|_| "cannot display login code")?;
    let request = Poll {
        device_code: challenge.device_code,
    };
    let interval = Duration::from_secs(challenge.interval);
    let expires = Duration::from_secs(challenge.expires_in);
    while wait(interval) < expires {
        if let Some(grant) = poll(&request)? {
            return Ok(grant);
        }
    }
    Err(EXPIRED)
}

/// `ready` runs once the service has answered, before the code is shown: the
/// caller takes the daemon lock there, so that a concurrent start cannot see
/// partial setup and a login that never began ends no local session.
pub fn pair(
    home: &Path,
    repository: RepositoryId,
    root: &Path,
    local: Option<(u16, &Path)>,
    ready: impl FnOnce() -> std::io::Result<()>,
    out: &mut impl Write,
) -> std::io::Result<()> {
    let refused = std::io::Error::other::<&'static str>;
    fresh(home).map_err(refused)?;
    let endpoint = match local {
        None => Endpoint::Hosted,
        Some((port, path)) => {
            let certificate =
                fs::read(path).map_err(|_| refused("cannot read service certificate"))?;
            Endpoint::local(port, &certificate).map_err(refused)?
        }
    };
    let transport = endpoint.connect();
    let request = RepositoryStart {
        choose_repository: true,
        repository_name: substate_observation::repository_name(root),
    };
    super::analytics::forget_account(home);
    let result = finish(home, repository, endpoint, &transport, &request, ready, out);
    if result.is_ok()
        && let Ok(remote) = super::Remote::open(home)
    {
        // The daemon says it again when it starts.
        let _ = remote.introduce();
    }
    if super::analytics::analytics_enabled() {
        if result.is_ok()
            && let Ok(remote) = super::Remote::open(home)
        {
            remote.adopt_account(home);
        }
        transport.usage(substate_protocol::analytics::Completion {
            command: substate_protocol::analytics::Command::Login,
            success: result.is_ok(),
            install: super::analytics::identity(home),
        });
    }
    result
}

fn finish(
    home: &Path,
    repository: RepositoryId,
    endpoint: Endpoint,
    transport: &super::Transport,
    request: &RepositoryStart,
    ready: impl FnOnce() -> std::io::Result<()>,
    out: &mut impl Write,
) -> std::io::Result<()> {
    let refused = std::io::Error::other::<&'static str>;
    let challenge = transport
        .post(START, request, None)
        .and_then(|challenge| challenge.ok_or(INVALID))
        .map_err(refused)?;
    ready()?;
    let started = Instant::now();
    let grant = approve(
        challenge,
        &transport.origin,
        out,
        |delay| {
            std::thread::sleep(delay);
            started.elapsed()
        },
        |poll| transport.post(POLL, poll, None),
    )
    .map_err(refused)?;
    install(
        home,
        &Machine {
            endpoint,
            token: grant.token,
            repository,
            cloud: None,
        },
    )
    .map_err(refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::Remote;
    use std::io::BufWriter;
    use std::os::unix::fs::PermissionsExt;

    fn challenge() -> Challenge {
        Challenge {
            device_code: "device-proof".into(),
            user_code: "XY24-ABCD".into(),
            expires_in: 6,
            interval: 2,
        }
    }

    #[test]
    fn only_the_display_code_is_flushed_while_the_proof_is_polled() {
        let mut output = BufWriter::new(Vec::new());
        let mut elapsed = Duration::ZERO;
        let mut pending = true;
        let grant = approve(
            challenge(),
            "https://127.0.0.1:8080",
            &mut output,
            |delay| {
                elapsed += delay;
                elapsed
            },
            |request| {
                assert!(request.device_code == "device-proof");
                Ok(if std::mem::take(&mut pending) {
                    None
                } else {
                    Some(Grant {
                        token: "machine-grant".into(),
                    })
                })
            },
        )
        .unwrap();
        assert!(grant.token == "machine-grant");
        assert_eq!(elapsed, Duration::from_secs(4));
        assert!(output.get_ref() == b"To connect this computer, sign in and enter the code:\n\n  https://127.0.0.1:8080/app/start\n  XY24-ABCD\n\nWaiting for that. The code lasts 1 minute.\n");
    }

    #[test]
    fn no_poll_at_or_after_expiry() {
        let (mut polls, mut elapsed) = (0, Duration::ZERO);
        let wait = |delay| {
            elapsed += delay;
            elapsed
        };
        let poll = |_: &Poll| {
            polls += 1;
            Ok(None)
        };
        let result = approve(challenge(), "", &mut Vec::new(), wait, poll);
        assert_eq!((result.err(), polls), (Some(EXPIRED), 2));
    }

    #[test]
    fn an_unsafe_challenge_is_neither_shown_nor_polled() {
        let changes: [fn(&mut Challenge); 3] = [
            |challenge| challenge.user_code = "ABCD-\nEFG".into(),
            |challenge| challenge.interval = 0,
            |challenge| challenge.expires_in = u64::MAX,
        ];
        for change in changes {
            let (mut challenge, mut output) = (challenge(), Vec::new());
            change(&mut challenge);
            let (wait, poll) = (|_| unreachable!(), |_: &Poll| unreachable!());
            let result = approve(challenge, "", &mut output, wait, poll);
            assert_eq!(result.err(), Some(INVALID));
            assert!(output.is_empty());
        }
    }

    fn machine(token: &str) -> Machine {
        Machine {
            token: token.into(),
            endpoint: Endpoint::Hosted,
            repository: RepositoryId("local-original".into()),
            cloud: None,
        }
    }

    /// A home this machine was given a grant in.
    fn granted() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        install(home.path(), &machine("machine-grant")).unwrap();
        home
    }

    #[test]
    fn a_home_used_before_an_account_can_sign_in() {
        let home = tempfile::tempdir().unwrap();
        for file in [
            DAEMON_LOCK,
            STARTUP_LOCK,
            super::super::TRACKING,
            super::super::UPDATES,
            super::super::UPDATE_LOCK,
            super::super::UPDATE_LOOKED,
        ] {
            fs::write(home.path().join(file), "").unwrap();
        }
        fs::create_dir(home.path().join("l-0123456789ab")).unwrap();
        assert!(fresh(home.path()).is_ok());
    }

    #[test]
    fn a_home_with_a_credential_cannot_sign_in() {
        let home = tempfile::tempdir().unwrap();
        fs::write(home.path().join("token"), "").unwrap();
        assert!(fresh(home.path()).is_err());
    }

    #[test]
    fn a_grant_is_kept_in_one_private_file() {
        let home = granted();
        let mode = fs::metadata(home.path().join(PAIRED))
            .unwrap()
            .permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_grant_reopens_with_its_binding() {
        let home = granted();
        let remote = Remote::open(home.path()).unwrap();
        let repository = remote.repository_id().unwrap();
        assert!(remote.token().unwrap() == "machine-grant");
        assert_eq!(repository.0, "local-original");
        assert_eq!(remote.transport.origin, "https://substate.dev");
    }

    #[test]
    fn a_grant_cannot_be_overwritten() {
        let home = granted();
        let replaced = install(home.path(), &machine("replacement"));
        let remote = Remote::open(home.path()).unwrap();
        assert!(replaced.is_err());
        assert!(remote.token().unwrap() == "machine-grant");
    }

    #[test]
    fn a_grant_others_can_read_is_not_used() {
        let home = granted();
        let shared = fs::Permissions::from_mode(0o644);
        fs::set_permissions(home.path().join(PAIRED), shared).unwrap();
        assert!(Remote::open(home.path()).is_err());
    }
}

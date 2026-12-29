//! A challenge is never a credential. Only the approved grant is persisted,
//! together with its TLS destination.
use super::{CERTIFICATE, Endpoint, OPERATOR_TOKEN, PORT, computer::Computer};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};
use substate_protocol::pairing::{Challenge, Grant, POLL, Poll, RepositoryStart, START};

const HOME: &str = "login requires a fresh private SUBSTATE_HOME without existing credentials";
const INVALID: &str = "invalid login challenge";
const EXPIRED: &str = "login expired. Run substate login again";

/// An operator's home already has access of another kind.
fn fresh(home: &Path) -> Result<(), &'static str> {
    for file in [OPERATOR_TOKEN, PORT, CERTIFICATE] {
        if home.join(file).try_exists().map_err(|_| HOME)? {
            return Err(HOME);
        }
    }
    Ok(())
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

/// Sign this computer in, for every repository its user tracks. `ready` runs
/// once the service has answered, before the code is shown: the caller takes
/// the daemon lock there, so that a concurrent start cannot see partial setup
/// and a login that never began ends no local session.
pub fn pair(
    home: &Path,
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
    super::analytics::forget_account(home);
    let result = finish(home, endpoint, &transport, ready, out);
    if let Ok(computer) = &result {
        // Each repository's daemon says it again when it starts.
        computer.introduce(&transport);
    }
    if super::analytics::analytics_enabled() {
        if let Ok(computer) = &result {
            computer.remote(&transport).adopt_account(home);
        }
        transport.usage(substate_protocol::analytics::Completion {
            command: substate_protocol::analytics::Command::Login,
            success: result.is_ok(),
            install: super::analytics::identity(home),
        });
    }
    result.map(drop)
}

fn finish(
    home: &Path,
    endpoint: Endpoint,
    transport: &super::Transport,
    ready: impl FnOnce() -> std::io::Result<()>,
    out: &mut impl Write,
) -> std::io::Result<Computer> {
    let refused = std::io::Error::other::<&'static str>;
    let request = RepositoryStart {
        computer: true,
        choose_repository: false,
        repository_name: None,
    };
    let challenge = transport
        .post(START, &request, None)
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
    let computer = Computer {
        endpoint,
        key: grant.token,
    };
    computer.save(home).map_err(refused)?;
    Ok(computer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{Machine, PAIRED, Remote};
    use std::io::BufWriter;
    use std::os::unix::fs::PermissionsExt;
    use substate_protocol::RepositoryId;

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
        machine("machine-grant").save(home.path()).unwrap();
        home
    }

    #[test]
    fn an_operators_home_cannot_sign_in() {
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
    fn a_grant_others_can_read_is_not_used() {
        let home = granted();
        let shared = fs::Permissions::from_mode(0o644);
        fs::set_permissions(home.path().join(PAIRED), shared).unwrap();
        assert!(Remote::open(home.path()).is_err());
    }
}

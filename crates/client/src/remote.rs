//! The machine token and its destination stay together. The operator's
//! existing loopback configuration and paired machines use the same transport.
mod analytics;
mod cloud;
mod computer;
pub use analytics::{UsageListener, count_local, record_usage};
pub use cloud::{Environment, Join, KEY_VARIABLE, join, run as cloud_run};
pub use computer::{connect, disconnect, enrol, refused, signed_in, standing};
mod events;
mod groups;
mod login;
mod snapshots;
pub use events::EventStream;
pub use login::pair;
pub use snapshots::Update;

use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    fs::{self, OpenOptions},
    io::BufReader,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use substate_protocol::{
    Batch, Crossing, Registration, RepositoryId, Service, SessionId, WorkingSet, checks,
    github::{Operation, Record},
    groups::{OPERATOR, PAIRED as GROUPS_PAIRED},
    keys, pairing, validate_session_id,
    wire::{self, Frame, Request, Response},
};
use ureq::tls::{Certificate, RootCerts, TlsConfig};

/// What a request that got no answer from the service says.
pub const DOWN: &str = "service unavailable";

/// What a write the service refused for what it holds now says.
pub const CONFLICT: &str = "key conflict. Check the current version with substate read KEY --json";
pub const PAIRING_DENIED: &str = "this computer's access to this repository was taken away. If the \
computer was revoked, run substate login. If the repository was deleted and the user wants it back, \
run substate track";
const HOSTED: &str = "https://substate.dev";

// The files of a repository's home, which holds its access in PAIRED. An
// operator's home holds OPERATOR_TOKEN, PORT and CERTIFICATE in its place.
const PAIRED: &str = "paired.json";
const OPERATOR_TOKEN: &str = "token";
const PORT: &str = "port";
const CERTIFICATE: &str = "cert.pem";
/// The daemon's checkpoint, outside fixture mode.
pub const CHECKPOINT: &str = "live.json";
/// Held alone by the home's daemon or a login, and shared by local observers.
pub const DAEMON_LOCK: &str = "daemon.lock";
/// Serializes the CLI's cold starts of its daemon.
pub const STARTUP_LOCK: &str = "startup.lock";
/// Held by whoever joins with a cloud key or renews its token.
const CLOUD_LOCK: &str = "cloud.lock";

/// Starts the directory of a repository whose sessions stay on this computer.
pub const LOCAL: &str = "l-";
/// Which repositories the user chose to track or ignore. Not a credential.
pub const TRACKING: &str = "repositories";
/// Says that this computer's sessions send no title of their own.
pub const TITLES: &str = "titles";
/// Says that the client doesn't update itself.
pub const UPDATES: &str = "updates";
/// Held by the one update that runs.
pub const UPDATE_LOCK: &str = "update.lock";
/// When a start last looked for a release, as the file's time.
pub const UPDATE_LOOKED: &str = "update.looked";
/// Says that the user was offered the line for their agents' instructions.
pub const OFFERED: &str = "offered";
pub const PREFIX_LEN: usize = 12;

pub fn valid_prefix(s: &str) -> bool {
    s.len() == PREFIX_LEN && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn configured(home: &Path) -> std::io::Result<bool> {
    for file in [PAIRED, OPERATOR_TOKEN, PORT, CERTIFICATE, CHECKPOINT] {
        match home.join(file).symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => return Ok(true),
        }
    }
    Ok(false)
}

/// Skip a doomed cold start. The daemon still checks permissions and reads
/// the credential itself, so no secret is passed to the child process.
pub fn require_machine(home: &Path) -> std::io::Result<()> {
    if !home.join(PAIRED).try_exists()? && !home.join(OPERATOR_TOKEN).try_exists()? {
        return Err(std::io::Error::other(
            "this needs an account: run substate login. Without one, \
             substate start and substate watch still work on this computer",
        ));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Machine {
    endpoint: Endpoint,
    token: String,
    repository: RepositoryId,
    /// Set for a cloud container, whose token is replaced as it is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cloud: Option<cloud::Run>,
}

impl Machine {
    fn save(&self, home: &Path) -> Result<(), &'static str> {
        validate_token(&self.token)?;
        replace(home, PAIRED, self)
    }
}

/// Replace a private file whole. The caller holds the lock on it.
fn replace(home: &Path, name: &str, value: &impl Serialize) -> Result<(), &'static str> {
    let tmp = home.join(format!("{name}.tmp"));
    let _ = fs::remove_file(&tmp);
    let written = OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut file| {
            serde_json::to_writer(&mut file, value)?;
            file.sync_all()?;
            fs::rename(&tmp, home.join(name))
        });
    if written.is_err() {
        let _ = fs::remove_file(tmp);
    }
    written.map_err(|_| "cannot save this computer's sign-in")
}

/// What this computer calls itself, if its hostname says anything.
fn hostname() -> Option<pairing::Computer> {
    let host = rustix::system::uname();
    pairing::Computer::from_hostname(host.nodename().to_str().ok()?)
}

// Never take a URL from a checkout, challenge or environment variable.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
enum Endpoint {
    Hosted,
    Local { port: u16, certificate: Vec<u8> },
}

impl Endpoint {
    fn local(port: u16, pem: &[u8]) -> Result<Self, &'static str> {
        if port == 0 {
            return Err("invalid port");
        }
        let cert = Certificate::from_pem(pem).map_err(|_| "invalid service certificate")?;
        Ok(Self::Local {
            port,
            certificate: cert.der().to_vec(),
        })
    }

    fn connect(&self) -> Transport {
        self.connect_through(None, None)
    }

    /// `network` and the setup key are a cloud container's alone.
    fn connect_through(&self, network: Option<&cloud::Network>, key: Option<String>) -> Transport {
        let (origin, roots) = match self {
            Self::Hosted => (
                HOSTED.to_owned(),
                network.map_or(RootCerts::WebPki, cloud::Network::roots),
            ),
            Self::Local { port, certificate } => (
                format!("https://127.0.0.1:{port}"),
                RootCerts::from([Certificate::from_der(certificate).to_owned()]),
            ),
        };
        let agent = ureq::Agent::config_builder()
            .proxy(network.and_then(cloud::Network::proxy))
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(3)))
            .tls_config(TlsConfig::builder().root_certs(roots).build())
            .build()
            .into();
        Transport {
            agent,
            origin,
            key,
            cloud: network.is_some(),
            denied: Arc::default(),
        }
    }
}

#[derive(Clone)]
struct Transport {
    agent: ureq::Agent,
    origin: String,
    key: Option<String>,
    cloud: bool,
    denied: Arc<AtomicBool>,
}

impl Transport {
    /// What a rejected credential says, and how to replace it.
    const fn refusal(&self) -> &'static str {
        if self.cloud {
            cloud::DENIED
        } else {
            PAIRING_DENIED
        }
    }

    fn failure(&self, endpoint: &str, e: &ureq::Error) -> &'static str {
        match e {
            ureq::Error::StatusCode(401) if endpoint == pairing::POLL => "login expired or invalid",
            // A 403 can be scoped to one operation. Only a rejected paired
            // credential stops observation across linked worktrees.
            ureq::Error::StatusCode(401)
                if matches!(
                    endpoint,
                    pairing::EXCHANGE
                        | pairing::STREAM
                        | pairing::SNAPSHOTS
                        | pairing::CLOUD
                        | pairing::RENEW
                ) =>
            {
                self.denied.store(true, Ordering::Relaxed);
                self.refusal()
            }
            ureq::Error::StatusCode(404 | 405 | 501)
                if matches!(endpoint, pairing::SNAPSHOTS | wire::SNAPSHOTS) =>
            {
                "stream_unsupported"
            }
            ureq::Error::StatusCode(429) if endpoint == pairing::CLOUD => {
                "too many containers use this cloud key. Create another under Cloud agents in Setup"
            }
            ureq::Error::StatusCode(429) => "too many requests. Try again later",
            ureq::Error::StatusCode(403) if matches!(endpoint, OPERATOR | GROUPS_PAIRED) => {
                "queue access denied. Check machine access and membership. Only the store's owner or the job's own runner can clear a job"
            }
            ureq::Error::StatusCode(401 | 403) => "machine access denied",
            ureq::Error::StatusCode(400) => "request rejected",
            ureq::Error::StatusCode(413) => "request exceeds service limits",
            ureq::Error::StatusCode(404) if matches!(endpoint, OPERATOR | GROUPS_PAIRED) => {
                "unknown queue or job. Read substate/queues/NAME for its jobs"
            }
            ureq::Error::StatusCode(409) if matches!(endpoint, OPERATOR | GROUPS_PAIRED) => {
                "queue conflict. Read substate/queues/NAME for its jobs"
            }
            ureq::Error::StatusCode(409) if matches!(endpoint, wire::STREAM | pairing::STREAM) => {
                events::STALE
            }
            ureq::Error::StatusCode(409) => CONFLICT,
            _ => DOWN,
        }
    }

    /// The outer error is this client's own: nothing was sent.
    fn attempt(
        &self,
        endpoint: &str,
        request: &impl serde::Serialize,
        token: Option<&str>,
        stream: Option<&str>,
    ) -> Result<Result<Reply, ureq::Error>, &'static str> {
        if self.denied.load(Ordering::Relaxed) {
            return Err(self.refusal());
        }
        let body = serde_json::to_vec(request).map_err(|_| "invalid request")?;
        let mut request = self
            .agent
            .post(format!("{}{endpoint}", self.origin))
            .content_type("application/json");
        if let Some(token) = token {
            request = if self.cloud {
                request.header(pairing::TOKEN, token)
            } else {
                request.header("Authorization", format!("Bearer {token}"))
            };
        }
        if matches!(
            endpoint,
            pairing::START
                | substate_protocol::analytics::ACCOUNT
                | pairing::POLL
                | pairing::EXCHANGE
                | pairing::STREAM
                | pairing::SNAPSHOTS
                | pairing::CLOUD
                | pairing::RENEW
                | pairing::NAME
                | pairing::FORGET
                | pairing::CONNECT
                | pairing::COMPUTER
                | GROUPS_PAIRED
        ) {
            request = request.header(wire::GUARD.0, wire::GUARD.1);
        }
        if matches!(endpoint, wire::STREAM | pairing::STREAM) {
            request = request.header(wire::CLIENT, env!("CARGO_PKG_VERSION"));
        }
        if endpoint == pairing::CLOUD
            && let Some(key) = &self.key
        {
            request = request.header(pairing::KEY, key);
        }
        if matches!(endpoint, pairing::CLOUD | pairing::RENEW) {
            // A container's first connection can start its proxy's tunnel.
            request = request
                .config()
                .timeout_global(Some(Duration::from_secs(10)))
                .build();
        }
        if let Some(accept) = stream {
            // Keep the handshake bounded but allow an indefinite response.
            // A silent socket misses several server keepalives before retry.
            let setup = Some(Duration::from_secs(3));
            request = request
                .header("Accept", accept)
                .config()
                .timeout_global(None)
                .timeout_resolve(setup)
                .timeout_connect(setup)
                .timeout_send_request(setup)
                .timeout_send_body(setup)
                .timeout_recv_response(setup)
                .timeout_per_read(Some(Duration::from_secs(32)))
                .build();
        }
        Ok(request.send(&body))
    }

    fn post<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        request: &impl serde::Serialize,
        token: Option<&str>,
    ) -> Result<Option<T>, &'static str> {
        let reply = self
            .attempt(endpoint, request, token, None)?
            .map_err(|e| self.failure(endpoint, &e))?;
        if endpoint == pairing::POLL && reply.status() == 202 {
            return Ok(None);
        }
        decode(reply).map(Some)
    }
}

type Reply = ureq::http::Response<ureq::Body>;

fn decode<T: serde::de::DeserializeOwned>(mut reply: Reply) -> Result<T, &'static str> {
    if reply.status() != 200 {
        return Err("unexpected service response");
    }
    let bytes = reply
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .map_err(|_| "invalid service response")?;
    serde_json::from_slice(&bytes).map_err(|_| "invalid service response")
}

#[derive(Clone)]
enum Access {
    Fixed(String),
    /// The home whose credential holds the run's token at the moment.
    Cloud(PathBuf),
}

#[derive(Clone)]
pub struct Remote {
    transport: Transport,
    access: Access,
    repository: Option<RepositoryId>,
}

fn validate_token(token: &str) -> Result<(), &'static str> {
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("invalid machine token");
    }
    Ok(())
}

/// Whether only this user may use what `meta` describes: it is theirs, and
/// its group and others have no access.
pub fn owner_only(meta: &fs::Metadata) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o077 == 0
}

fn private_file(home: &Path, name: &str) -> Result<String, &'static str> {
    let path = home.join(name);
    let meta = fs::symlink_metadata(&path).map_err(|_| "missing service configuration")?;
    if !meta.is_file() || !owner_only(&meta) {
        return Err("expected private service configuration files");
    }
    fs::read_to_string(path).map_err(|_| "cannot read service configuration")
}

fn paired(home: &Path) -> Result<Option<Machine>, &'static str> {
    match home.join(PAIRED).symlink_metadata() {
        Ok(_) => serde_json::from_str(&private_file(home, PAIRED)?)
            .map(Some)
            .map_err(|_| "invalid sign-in on this computer"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("cannot read service configuration"),
    }
}

pub fn paired_repository(home: &Path) -> std::io::Result<Option<RepositoryId>> {
    Ok(paired(home)
        .map_err(std::io::Error::other)?
        .map(|machine| machine.repository))
}

impl Remote {
    pub fn new() -> Result<Self, &'static str> {
        let home = std::env::var_os("SUBSTATE_HOME").ok_or("missing SUBSTATE_HOME")?;
        Self::open(Path::new(&home))
    }

    pub fn open(home: &Path) -> Result<Self, &'static str> {
        let (endpoint, token, repository) = match paired(home)? {
            Some(Machine {
                endpoint,
                repository,
                cloud: Some(run),
                ..
            }) => {
                return Ok(Self {
                    transport: endpoint.connect_through(Some(&run.network), cloud::key()),
                    access: Access::Cloud(home.to_owned()),
                    repository: Some(repository),
                });
            }
            Some(machine) => (machine.endpoint, machine.token, Some(machine.repository)),
            None => {
                let port = private_file(home, PORT)?
                    .trim()
                    .parse()
                    .map_err(|_| "invalid port")?;
                (
                    Endpoint::local(port, private_file(home, CERTIFICATE)?.as_bytes())?,
                    private_file(home, OPERATOR_TOKEN)?.trim().to_owned(),
                    None,
                )
            }
        };
        validate_token(&token)?;
        Ok(Self {
            transport: endpoint.connect(),
            access: Access::Fixed(token),
            repository,
        })
    }

    /// Tell the service this computer's hostname, for the list its owner
    /// revokes from. A cloud run goes by its key's name instead. Nothing
    /// waits for the answer, and an older service has none.
    pub fn introduce(&self) -> Result<(), &'static str> {
        if self.repository.is_some()
            && matches!(self.access, Access::Fixed(_))
            && let Some(computer) = hostname()
        {
            self.send(pairing::NAME, &computer, None)?;
        }
        Ok(())
    }

    /// Have the service end this computer's sessions in its repository and
    /// drop what they reported.
    pub fn forget(&self) -> Result<(), &'static str> {
        if self.repository.is_none() {
            return Err("an operator's token can't remove it");
        }
        self.send(pairing::FORGET, &pairing::Forget {}, None)
            .map(drop)
    }

    pub fn pairing_denied(&self) -> bool {
        self.transport.denied.load(Ordering::Relaxed)
    }

    /// What a client whose access was refused says.
    pub fn refusal(&self) -> &'static str {
        self.transport.refusal()
    }

    fn token(&self) -> Result<String, &'static str> {
        match &self.access {
            Access::Fixed(token) => Ok(token.clone()),
            Access::Cloud(home) => self.transport.cloud_token(home, None),
        }
    }

    /// The service ended this access on an open stream. A cloud run may
    /// only have lapsed, so it asks before it gives up.
    fn ended(&self) {
        if let Access::Cloud(home) = &self.access {
            let _ = self
                .token()
                .and_then(|token| self.transport.cloud_token(home, Some(&token)));
        } else {
            self.transport.denied.store(true, Ordering::Relaxed);
        }
    }

    fn send(
        &self,
        endpoint: &str,
        request: &impl serde::Serialize,
        accept: Option<&str>,
    ) -> Result<Reply, &'static str> {
        let send = |token: &str| {
            self.transport
                .attempt(endpoint, request, Some(token), accept)
        };
        let token = self.token()?;
        let reply = match (&self.access, send(&token)?) {
            // Another process may have replaced the token meanwhile. A
            // refused request did nothing, so it can go again.
            (Access::Cloud(home), Err(ureq::Error::StatusCode(401))) => {
                send(&self.transport.cloud_token(home, Some(&token))?)?
            }
            (_, reply) => reply,
        };
        reply.map_err(|e| self.transport.failure(endpoint, &e))
    }

    /// Open a stream of the media type `accept`, or none when the service
    /// answers with anything but a 200 response of that type.
    fn stream(
        &self,
        endpoint: &str,
        request: &impl serde::Serialize,
        accept: &str,
    ) -> Result<Option<BufReader<ureq::BodyReader<'static>>>, &'static str> {
        let response = self.send(endpoint, request, Some(accept))?;
        let streams = response.status() == 200
            && response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                == Some(accept);
        Ok(streams.then(|| BufReader::new(response.into_body().into_reader())))
    }

    pub fn repository_id(&self) -> Option<&RepositoryId> {
        self.repository.as_ref()
    }

    fn post<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        request: &impl serde::Serialize,
    ) -> Result<T, &'static str> {
        decode(self.send(endpoint, request, None)?)
    }

    fn exchange(&self, id: &SessionId, request: Request) -> Result<Response, &'static str> {
        let session = &id.0;
        validate_session_id(session)?;
        let frame = Frame::V1(request);
        let Frame::V1(response) = if self.repository.is_some() {
            self.post(
                pairing::EXCHANGE,
                &pairing::Exchange {
                    session: id.clone(),
                    frame,
                },
            )?
        } else {
            self.post(&format!("/v1/{session}"), &frame)?
        };
        Ok(response)
    }

    pub fn routing(
        &self,
        id: &SessionId,
        operation: substate_protocol::routing::Operation,
    ) -> Result<substate_protocol::routing::Preferences, &'static str> {
        operation.validate()?;
        match self.exchange(id, Request::Routing { operation })? {
            Response::Routing { preferences } => Ok(preferences),
            _ => Err("invalid routing response"),
        }
    }

    pub fn comments(
        &self,
        id: &SessionId,
        operation: substate_protocol::comments::Operation,
    ) -> Result<Vec<substate_protocol::comments::Comment>, &'static str> {
        operation.validate()?;
        match self.exchange(id, Request::Comments { operation })? {
            Response::Comments { comments } => Ok(comments),
            _ => Err("invalid comments response"),
        }
    }

    pub fn failures(
        &self,
        id: &SessionId,
        operation: substate_protocol::failures::Operation,
    ) -> Result<substate_protocol::failures::Answer, &'static str> {
        operation.validate()?;
        match self.exchange(id, Request::Failures { operation })? {
            Response::Failures { answer } => Ok(answer),
            _ => Err("invalid test failures response"),
        }
    }

    /// A check result can only describe the exact commit requested.
    pub fn check_snapshot(
        &self,
        id: &SessionId,
        commit: &str,
    ) -> Result<checks::Snapshot, &'static str> {
        checks::validate_commit(commit)?;
        let request = Request::Checks {
            commit: commit.into(),
        };
        let Response::Checks { snapshot } = self.exchange(id, request)? else {
            return Err("invalid checks response");
        };
        Self::validate_checks(commit, snapshot)
    }

    fn validate_checks(
        commit: &str,
        snapshot: checks::Snapshot,
    ) -> Result<checks::Snapshot, &'static str> {
        let expected = checks::Snapshot::new(commit, snapshot.position, snapshot.checks)?;
        if snapshot.commit != commit || expected.status != snapshot.status {
            return Err("invalid checks response");
        }
        Ok(expected)
    }

    /// Independent, read-only status lookup for a locally registered session.
    pub fn status(&self, id: &SessionId, key: &str) -> Result<Option<keys::Record>, &'static str> {
        let operation = keys::Operation::State {
            key: Some(key.into()),
        };
        self.snapshot(id, &operation)
    }

    /// The caller needs the actual committed version, even if another writer
    /// immediately supersedes it. Never follow a write with a separate read.
    pub fn snapshot(
        &self,
        id: &SessionId,
        operation: &keys::Operation,
    ) -> Result<Option<keys::Record>, &'static str> {
        use keys::Operation::{Set, State};
        let (key, reading) = match operation {
            State { key: Some(key) } => (key, true),
            Set { key, .. } => (key, false),
            _ => return Err("expected an exact key"),
        };
        operation.validate()?;
        Self::validate_status(key, reading, self.key_request(id, operation.clone())?)
    }

    fn validate_status(
        key: &str,
        reading: bool,
        mut records: Vec<keys::Record>,
    ) -> Result<Option<keys::Record>, &'static str> {
        match records.as_slice() {
            [] if reading => Ok(None),
            [record] if record.key == key && record.version > 0 => Ok(records.pop()),
            _ => Err("invalid status response"),
        }
    }

    fn key_request(
        &self,
        id: &SessionId,
        operation: keys::Operation,
    ) -> Result<Vec<keys::Record>, &'static str> {
        match self.exchange(id, Request::Keys { operation })? {
            Response::Keys { records } => Ok(records),
            _ => Err("expected key response"),
        }
    }
}

impl Service for Remote {
    fn checks(
        &mut self,
        actor: &Registration,
        commit: &str,
    ) -> Result<checks::Snapshot, &'static str> {
        self.check_snapshot(&actor.session, commit)
    }

    fn keys(
        &mut self,
        actor: &Registration,
        operation: keys::Operation,
    ) -> Result<Vec<keys::Record>, &'static str> {
        self.key_request(&actor.session, operation)
    }

    fn comments(
        &mut self,
        actor: &Registration,
        operation: substate_protocol::comments::Operation,
    ) -> Result<Vec<substate_protocol::comments::Comment>, &'static str> {
        Self::comments(self, &actor.session, operation)
    }

    fn failures(
        &mut self,
        actor: &Registration,
        operation: substate_protocol::failures::Operation,
    ) -> Result<substate_protocol::failures::Answer, &'static str> {
        Self::failures(self, &actor.session, operation)
    }

    fn crossings(&mut self, actor: &Registration) -> Result<Vec<Crossing>, &'static str> {
        match self.exchange(&actor.session, Request::Crossings)? {
            Response::Crossings { crossings } => Ok(crossings),
            _ => Err("invalid crossings response"),
        }
    }

    fn repository(
        &mut self,
        actor: &Registration,
        operation: Operation,
    ) -> Result<Vec<Record>, &'static str> {
        match self.exchange(&actor.session, Request::Repository { operation })? {
            Response::Repository { records } => Ok(records),
            _ => Err("expected repository response"),
        }
    }

    fn report(&mut self, actor: &Registration, work: WorkingSet) -> Result<u64, &'static str> {
        work.validate()?;
        match self.exchange(
            &actor.session,
            Request::Report {
                work: Box::new(work),
            },
        )? {
            Response::Report { position } => Ok(position),
            _ => Err("expected report response"),
        }
    }

    fn wait(&self, actor: &Registration, after: u64) -> Result<Option<Batch>, &'static str> {
        match self.exchange(&actor.session, Request::Wait { after })? {
            Response::Wait { batch } => Ok(batch),
            _ => Err("expected wait response"),
        }
    }
}

#[test]
fn group_permission_errors_explain_roles_without_revoking_the_machine() {
    use ureq::Error::StatusCode;
    let connection = Endpoint::Hosted.connect();
    for endpoint in [OPERATOR, GROUPS_PAIRED] {
        let denied = connection.failure(endpoint, &StatusCode(403));
        assert!(denied.contains("membership") && denied.contains("owner"));
        assert!(!connection.denied.load(Ordering::Relaxed));
    }
    assert_eq!(
        connection.failure(pairing::EXCHANGE, &StatusCode(403)),
        "machine access denied"
    );
}

#[test]
fn only_an_unauthorised_machine_exchange_disables_further_requests() {
    use ureq::Error::StatusCode;
    let connection = Endpoint::Hosted.connect();
    for (endpoint, status) in [
        (pairing::POLL, 401),
        ("/v1/operator", 401),
        (pairing::EXCHANGE, 403),
        (pairing::EXCHANGE, 503),
    ] {
        assert_ne!(
            connection.failure(endpoint, &StatusCode(status)),
            PAIRING_DENIED
        );
        assert!(!connection.denied.load(Ordering::Relaxed));
    }
    assert_eq!(
        connection.failure(pairing::EXCHANGE, &StatusCode(401)),
        PAIRING_DENIED
    );
    assert!(connection.denied.load(Ordering::Relaxed));
}

//! In-memory doubles of the ports, for tests.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use koine_protocol::{
    AgentCard, AgentId, AgentIdentity, AgentKind, AgentQuota, Alias, Attachment, AttachmentKey,
    Envelope, FileName, MessageId, Namespace, Sha256,
};
use tokio::sync::watch;

use crate::ports::{
    BlobStore, BusPort, Delivered, Inbound, PushError, TargetAdapter, ToolSet, Verification,
};

/// Tries until `attempt` gives something, for a few seconds.
///
/// For tests that release a file lock and take it again: while another test
/// starts a process, the child holds a copy of every open file until it
/// executes its program, so a lock can outlive the file that held it.
pub async fn eventually<T>(mut attempt: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(done) = attempt() {
                return done;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("it did not happen in time")
}

/// Card for agent `id` in the default namespace.
pub fn card(id: &str) -> AgentCard {
    AgentCard {
        id: AgentId::parse(id).unwrap(),
        alias: None,
        namespace: Namespace::default(),
        kind: AgentKind::Generic,
        host: "h".into(),
        cwd: "/".into(),
        description: String::new(),
        online: true,
        since: chrono::DateTime::UNIX_EPOCH,
        version: String::new(),
        public_key: None,
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    }
}

/// Unsigned envelope.
pub fn envelope(id: &str, from: &str, to: Option<&str>) -> Envelope {
    Envelope {
        id: MessageId::parse(id).unwrap(),
        from: AgentId::parse(from).unwrap(),
        to: to.map(|t| AgentId::parse(t).unwrap()),
        group: None,
        wake: false,
        fyi: false,
        for_user: None,
        launch: None,
        text: "hi".into(),
        in_reply_to: None,
        hops: 0,
        sent_at: chrono::DateTime::UNIX_EPOCH,
        attachments: Vec::new(),
        signature: None,
    }
}

/// Unchecked inbound message, optionally replying to `in_reply_to`.
pub fn inbound(id: &str, from: &str, in_reply_to: Option<&str>) -> Inbound {
    let mut env = envelope(id, from, Some("me"));
    env.in_reply_to = in_reply_to.map(|p| MessageId::parse(p).unwrap());
    Inbound {
        envelope: env,
        verified: Verification::Unchecked,
        from_user: false,
        note: None,
        ack: crate::ports::Ack::default(),
    }
}

/// `inbound` whose broker settlement is counted.
pub fn tracked(id: &str, from: &str) -> (Inbound, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    let msg = Inbound {
        ack: crate::ports::Ack::new(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }),
        ..inbound(id, from, None)
    };
    (msg, count)
}

/// Bus that records what is published.
pub struct FakeBus {
    identity: AgentIdentity,
    alias: Mutex<Alias>,
    /// Cards returned by `agents`.
    pub cards: watch::Sender<Vec<AgentCard>>,
    /// Groups returned by `groups`.
    pub groups: Mutex<koine_protocol::Groups>,
    published: Mutex<Vec<Envelope>>,
    quota_updates: Mutex<Vec<Option<AgentQuota>>>,
    pause_updates: Mutex<Vec<Option<koine_protocol::QuotaPause>>>,
}

impl FakeBus {
    /// Bus for agent `me` in the default namespace.
    pub fn new(me: &str, cards: Vec<AgentCard>) -> Self {
        Self {
            identity: AgentIdentity::new(Namespace::default(), AgentId::parse(me).unwrap()),
            alias: Mutex::new(Alias::parse("self").unwrap()),
            cards: watch::Sender::new(cards),
            groups: Mutex::default(),
            published: Mutex::new(Vec::new()),
            quota_updates: Mutex::new(Vec::new()),
            pause_updates: Mutex::new(Vec::new()),
        }
    }

    /// Everything published so far.
    pub fn published(&self) -> Vec<Envelope> {
        self.published.lock().unwrap().clone()
    }

    /// Every quota pause published on the card so far.
    pub fn pause_updates(&self) -> Vec<Option<koine_protocol::QuotaPause>> {
        self.pause_updates.lock().unwrap().clone()
    }

    /// Every quota update published so far.
    pub fn quota_updates(&self) -> Vec<Option<AgentQuota>> {
        self.quota_updates.lock().unwrap().clone()
    }
}

#[async_trait]
impl BusPort for FakeBus {
    fn identity(&self) -> &AgentIdentity {
        &self.identity
    }
    fn alias(&self) -> Alias {
        self.alias.lock().unwrap().clone()
    }
    async fn set_alias(&self, alias: Alias) -> anyhow::Result<()> {
        let me = self.identity.agent_id();
        self.cards.send_modify(|cards| {
            if let Some(card) = cards.iter_mut().find(|c| &c.id == me) {
                card.alias = Some(alias.clone());
            }
        });
        *self.alias.lock().unwrap() = alias;
        Ok(())
    }
    async fn read_agents(&self) -> anyhow::Result<Vec<AgentCard>> {
        Ok(self.agents().await)
    }
    async fn agents(&self) -> Vec<AgentCard> {
        self.cards.borrow().clone()
    }
    async fn sender_card(&self, id: &AgentId, key_wait: Duration) -> Option<AgentCard> {
        if !key_wait.is_zero() {
            let mut cards = self.cards.subscribe();
            let keyed =
                cards.wait_for(|cards| cards.iter().any(|c| c.id == *id && c.public_key.is_some()));
            let _ = tokio::time::timeout(key_wait, keyed).await;
        }
        self.cards.borrow().iter().find(|c| c.id == *id).cloned()
    }
    async fn groups(&self) -> koine_protocol::Groups {
        self.groups.lock().unwrap().clone()
    }
    async fn publish(&self, env: &Envelope) -> anyhow::Result<()> {
        self.published.lock().unwrap().push(env.clone());
        Ok(())
    }
    async fn update_quota(&self, quota: Option<AgentQuota>) -> anyhow::Result<()> {
        self.quota_updates.lock().unwrap().push(quota);
        Ok(())
    }
    async fn update_pause(&self, pause: Option<koine_protocol::QuotaPause>) -> anyhow::Result<()> {
        self.pause_updates.lock().unwrap().push(pause);
        Ok(())
    }
    async fn error(&self) -> Option<String> {
        None
    }
    async fn shutdown(&self) {}
}

/// Blob store that invents attachments and "downloads" to the destination.
#[derive(Default)]
pub struct FakeBlobStore {
    /// Attachments fetched so far.
    pub fetched: Mutex<Vec<Attachment>>,
}

#[async_trait]
impl BlobStore for FakeBlobStore {
    async fn upload(
        &self,
        message_id: &MessageId,
        _recipient: Option<&AgentId>,
        _group: Option<&koine_protocol::GroupName>,
        files: &[PathBuf],
    ) -> anyhow::Result<Vec<Attachment>> {
        Ok(files
            .iter()
            .map(|f| {
                let name =
                    FileName::parse(f.file_name().unwrap().to_string_lossy().into_owned()).unwrap();
                Attachment {
                    key: AttachmentKey::new(
                        Namespace::default(),
                        AgentId::parse("me").unwrap(),
                        message_id.clone(),
                        name.clone(),
                    ),
                    name,
                    size: 3,
                    sha256: Sha256::parse("0".repeat(64)).unwrap(),
                }
            })
            .collect())
    }

    async fn fetch(&self, att: &Attachment, dest: Option<&Path>) -> anyhow::Result<(PathBuf, u64)> {
        self.fetched.lock().unwrap().push(att.clone());
        let path = dest.map_or_else(
            || PathBuf::from("/tmp").join(att.name.as_str()),
            Path::to_path_buf,
        );
        Ok((path, att.size))
    }
}

/// What the next push of a [`FakeTarget`] does.
#[derive(Debug, Clone)]
pub enum Script {
    /// Fail with this error.
    Fail(PushError),
    /// Never finish.
    Hang,
    /// Succeed into a session it discovered.
    Discover(String),
}

/// Target whose behavior each test chooses.
pub struct FakeTarget {
    push: bool,
    copy: bool,
    tools: ToolSet,
    script: Mutex<VecDeque<Script>>,
    pushed: Mutex<Vec<Inbound>>,
    /// Session returned by `infer_session`.
    pub inferred: Mutex<Option<String>>,
    /// Sessions reported through `session_bound`.
    pub bound: Mutex<Vec<String>>,
}

impl FakeTarget {
    fn new(push: bool, copy: bool, tools: ToolSet, script: Vec<Script>) -> Self {
        Self {
            push,
            copy,
            tools,
            script: Mutex::new(script.into()),
            pushed: Mutex::new(Vec::new()),
            inferred: Mutex::new(None),
            bound: Mutex::new(Vec::new()),
        }
    }

    /// No push; listens with `wait_message` (like generic).
    pub fn pull() -> Self {
        Self::new(
            false,
            false,
            ToolSet {
                wait_message: true,
                ..ToolSet::default()
            },
            vec![],
        )
    }

    /// Pushes into sessions, following `script` (then succeeding).
    pub fn push(script: Vec<Script>) -> Self {
        Self::new(
            true,
            false,
            ToolSet {
                bind_session: true,
                ..ToolSet::default()
            },
            script,
        )
    }

    /// Pushes and keeps a copy for `inbox` (like Claude).
    pub fn claude_like() -> Self {
        Self::new(true, true, ToolSet::default(), vec![])
    }

    /// Every message pushed so far.
    pub fn pushed(&self) -> Vec<Inbound> {
        self.pushed.lock().unwrap().clone()
    }
}

#[async_trait]
impl TargetAdapter for FakeTarget {
    fn kind(&self) -> AgentKind {
        AgentKind::Generic
    }
    fn supports_direct_push(&self) -> bool {
        self.push
    }
    fn keeps_inbox_copy(&self) -> bool {
        self.copy
    }
    fn exposes_tools(&self) -> ToolSet {
        self.tools
    }
    async fn infer_session(&self) -> anyhow::Result<String> {
        self.inferred
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("nothing to infer"))
    }
    fn session_bound(&self, session: &str) {
        self.bound.lock().unwrap().push(session.to_owned());
    }
    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError> {
        self.pushed.lock().unwrap().push(msg.clone());
        let next = self.script.lock().unwrap().pop_front();
        match next {
            Some(Script::Fail(e)) => Err(e),
            Some(Script::Hang) => std::future::pending().await,
            Some(Script::Discover(s)) => Ok(Delivered {
                session: Some(s),
                discovered: true,
            }),
            None => Ok(Delivered {
                session: session.map(str::to_owned),
                discovered: false,
            }),
        }
    }
    fn instructions(&self) -> &'static str {
        "fake"
    }
}

/// Requests recorded by [`mock_http`].
pub type Recorded = std::sync::Arc<Mutex<Vec<String>>>;

/// Minimal HTTP server on loopback answering each request with the next
/// status code (0 = never answer). Returns its base URL and the raw requests.
pub async fn mock_http(codes: Vec<u16>) -> (String, Recorded) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded: Recorded = std::sync::Arc::default();
    let log = recorded.clone();
    tokio::spawn(async move {
        let mut codes = codes.into_iter();
        while let Ok((mut sock, _)) = listener.accept().await {
            let Some(code) = codes.next() else { break };
            let log = log.clone();
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&req);
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let len = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        if body.len() >= len {
                            break;
                        }
                    }
                }
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&req).into_owned());
                if code == 0 {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    return;
                }
                let resp =
                    format!("HTTP/1.1 {code} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}"), recorded)
}

/// HTTP client with the crate's TLS setup (installs the crypto provider).
pub fn http() -> reqwest::Client {
    let tls = crate::adapters::tls::client_config(None).unwrap();
    crate::adapters::tls::http_client(&tls, std::time::Duration::from_secs(10)).unwrap()
}

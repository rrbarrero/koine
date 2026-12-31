//! The bridge's signed tool approval client: asks the operator through
//! koined and verifies the decision before any client acts on it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::bail;
use chrono::{DateTime, Utc};
use koine_protocol::approval::{
    ApprovalDecision, ApprovalManagement, ApprovalMessage, ApprovalRequest, PLAN_TOOL, Question,
    SignedApproval,
};
use koine_protocol::confirmation::{self, ConfirmationReport, Left, Unanswered, Why};
use koine_protocol::{AgentId, MessageId, OPERATOR_ID, PublicKey, SigningKey};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use super::secrets::Secret;
use crate::app::telemetry::Telemetry;
use crate::ports::BusPort;
use koine_protocol::telemetry::{ApprovalOutcome, Event, field};

const MANAGEMENT_TTL: Duration = Duration::from_secs(5);
const DECISION_INTERVAL: Duration = Duration::from_secs(1);
const KEY_WAIT: Duration = Duration::from_secs(2);

/// What the agent reads when nobody answered in time.
pub const NOT_RUN: &str = "Nobody answered this permission request in time, so it was NOT run. \
Treat it as pending: tell whoever gave you this task what is left to do, and go on with \
something that does not need it. The operator may ask you to try again later.";

/// What became of a review.
pub enum Submission {
    /// koined keeps it for the operator.
    Sent(Box<Submitted>),
    /// The panel does not manage it: the client decides, as without koine.
    Unmanaged,
    /// It was for the panel and could not go there: a person has to be
    /// asked in the client.
    NotSent,
}

/// What the agent asks the operator to review.
pub struct Review {
    /// Client conversation (Antigravity conversation, OpenCode root session).
    pub conversation: String,
    /// Client tool or permission name.
    pub tool: String,
    /// Bounded description of the action.
    pub summary: String,
    /// Whether `summary` or `cwd` were cut: such reviews never go remote.
    pub truncated: bool,
    /// Working directory of the action.
    pub cwd: String,
    /// When the client stops waiting for the panel.
    pub expires_at: DateTime<Utc>,
    /// Why the client asks.
    pub why: Why,
    /// The call in the client, if it has an id.
    pub call: Option<String>,
    /// The client already asks it in its terminal.
    pub prompt: bool,
    /// What only a koined that knows prompts takes.
    pub more: More,
}

/// The fields of a request that go beyond its summary.
#[derive(Default)]
pub struct More {
    /// Whole text to read before approving.
    pub detail: Option<String>,
    /// Questions to answer.
    pub questions: Vec<Question>,
    /// When the client asked, for a prompt.
    pub asked_at: Option<DateTime<Utc>>,
    /// From when the operator's devices ring.
    pub ring_at: Option<DateTime<Utc>>,
}

/// A request koined keeps for the operator. Dropped without a decision or
/// a withdrawal, it is reported as expired.
pub struct Submitted {
    /// Request id, for the decision and for withdrawing it.
    pub id: MessageId,
    operator: PublicKey,
    report: Report,
    told: Option<ConfirmationReport>,
}

/// Reports how one approval ended, once.
struct Report {
    telemetry: Telemetry,
    tool: String,
    client: String,
    done: std::sync::atomic::AtomicBool,
}

impl Report {
    fn record(&self, outcome: ApprovalOutcome) {
        if outcome != ApprovalOutcome::Requested
            && self.done.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        self.telemetry.record(Event::Approval {
            at: Utc::now(),
            outcome,
            tool: self.tool.clone(),
            client: self.client.clone(),
        });
    }
}

impl Drop for Submitted {
    fn drop(&mut self) {
        self.report.record(ApprovalOutcome::Expired);
    }
}

/// The operator's verified answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// Whether the operator approved the action.
    pub approved: bool,
    /// Optional reason, given on denials.
    pub reason: Option<String>,
    /// The answer to each question, by the question.
    pub answers: BTreeMap<String, String>,
}

/// Approval client using the enrolled bridge's credentials.
pub struct ApprovalClient {
    http: reqwest::Client,
    api: reqwest::Url,
    token: Secret,
    signer: SigningKey,
    bus: Arc<dyn BusPort>,
    management: Mutex<Option<(Instant, ApprovalManagement)>>,
    telemetry: Telemetry,
    client: String,
    /// koined has no record of confirmations.
    no_record: Arc<AtomicBool>,
}

impl ApprovalClient {
    /// Client for koined's agent approval API at `api`.
    pub fn new(
        http: reqwest::Client,
        api: &str,
        token: Secret,
        signer: SigningKey,
        bus: Arc<dyn BusPort>,
    ) -> anyhow::Result<Self> {
        let api = reqwest::Url::parse(api)?;
        if api.cannot_be_a_base() {
            bail!("invalid approval API URL");
        }
        Ok(Self {
            http,
            api,
            token,
            signer,
            bus,
            management: Mutex::new(None),
            telemetry: Telemetry::disabled(),
            client: String::new(),
            no_record: Arc::default(),
        })
    }

    /// Reports each request and how it ended to `telemetry`, as asked by
    /// `client` (`antigravity`, `codex`, `opencode`). Never the command.
    #[must_use]
    pub fn with_telemetry(mut self, telemetry: Telemetry, client: &str) -> Self {
        self.telemetry = telemetry;
        self.client = field(client);
        self
    }

    fn request(&self, method: reqwest::Method, segment: Option<&str>) -> reqwest::RequestBuilder {
        let mut url = self.api.clone();
        let mut path = url.path_segments_mut().expect("checked API URL");
        path.pop_if_empty().extend(["api", "v1", "approvals"]);
        if let Some(segment) = segment {
            path.push(segment);
        }
        drop(path);
        self.http
            .request(method, url)
            .bearer_auth(self.token.expose())
    }

    /// Whether the operator manages `conversation`. Lookups within a few
    /// seconds share one request.
    pub async fn manages(&self, conversation: &str) -> anyhow::Result<bool> {
        // Keep the lock across refresh so simultaneous reviews share one GET.
        let mut cache = self.management.lock().await;
        if let Some((fetched, policy)) = cache.as_ref()
            && fetched.elapsed() < MANAGEMENT_TTL
        {
            return Ok(policy.manages(conversation));
        }
        let fetched = async {
            self.request(reqwest::Method::GET, Some("management"))
                .send()
                .await?
                .error_for_status()?
                .json::<ApprovalManagement>()
                .await
        };
        let policy = match fetched.await {
            Ok(policy) => policy,
            // koined is away: as it was the last time.
            Err(e) => match cache.as_ref() {
                Some((_, policy)) => return Ok(policy.manages(conversation)),
                None => return Err(e.into()),
            },
        };
        let managed = policy.manages(conversation);
        *cache = Some((Instant::now(), policy));
        Ok(managed)
    }

    /// Signs and sends `review`, if the panel manages it and it fits.
    pub async fn submit(&self, review: Review) -> anyhow::Result<Submission> {
        if !self.manages(&review.conversation).await? {
            tracing::info!(
                "approval for {} not sent: the panel does not manage conversation {}",
                review.tool,
                review.conversation
            );
            self.left(&review, Left::NotManaged);
            return Ok(Submission::Unmanaged);
        }
        if review.truncated {
            tracing::info!("approval for {} not sent: truncated", review.tool);
            self.left(&review, Left::TooLong);
            return Ok(Submission::NotSent);
        }
        Ok(match self.send(review).await? {
            Some(submitted) => Submission::Sent(Box::new(submitted)),
            None => Submission::NotSent,
        })
    }

    /// Signs and sends `review`, of a prompt that is already in the client's
    /// terminal. `None` when the panel does not manage it or it does not fit.
    pub async fn submit_prompt(&self, review: Review) -> anyhow::Result<Option<Submitted>> {
        if review.truncated || !self.manages(&review.conversation).await? {
            return Ok(None);
        }
        self.send(review).await
    }

    /// Signs and sends `review` whatever management says. `None` when it
    /// cannot go to the operator (no operator key yet, or not kept).
    async fn send(&self, review: Review) -> anyhow::Result<Option<Submitted>> {
        let operator = AgentId::parse(OPERATOR_ID).expect("reserved operator id");
        let card = self.bus.sender_card(&operator, KEY_WAIT).await;
        let prompts = card.as_ref().is_some_and(|c| c.prompts);
        if review.more.asked_at.is_some() && !prompts {
            tracing::info!("approval for {} not sent: koined is older", review.tool);
            return Ok(None);
        }
        let Some(key) = card.and_then(|c| c.public_key) else {
            tracing::info!("approval for {} not sent: no operator key yet", review.tool);
            self.left(&review, Left::Unavailable);
            return Ok(None);
        };
        let id = MessageId::parse(uuid::Uuid::new_v4().simple().to_string())?;
        let tool = field(&review.tool);
        // A plan or questions are for reading: not in the record.
        let reading = review.tool == PLAN_TOOL || !review.more.questions.is_empty();
        let more = self.told(&review, Some(id.clone()), None);
        let message = SignedApproval::new(
            ApprovalMessage::Request(ApprovalRequest {
                id: id.clone(),
                agent: self.bus.identity().clone(),
                conversation: review.conversation,
                tool: review.tool,
                summary: review.summary,
                truncated: review.truncated,
                cwd: review.cwd,
                expires_at: review.expires_at,
                detail: review.more.detail,
                questions: review.more.questions,
                asked_at: review.more.asked_at,
                ring_at: review.more.ring_at,
            }),
            &self.signer,
        );
        let response = self
            .request(reqwest::Method::POST, None)
            .json(&message)
            .send()
            .await?;
        let status = response.error_for_status()?.status();
        if status != reqwest::StatusCode::ACCEPTED {
            tracing::info!("approval for {tool} not kept by koined: {status}");
            if !reading {
                self.tell(ConfirmationReport {
                    request: None,
                    left: Some(Left::Unavailable),
                    ..more
                });
            }
            return Ok(None);
        }
        let report = Report {
            telemetry: self.telemetry.clone(),
            tool,
            client: self.client.clone(),
            done: std::sync::atomic::AtomicBool::new(false),
        };
        report.record(ApprovalOutcome::Requested);
        if !reading {
            self.tell(more.clone());
        }
        Ok(Some(Submitted {
            id,
            operator: key,
            report,
            told: (!reading).then_some(more),
        }))
    }

    /// Records what the client did once nobody answered `submitted`.
    pub fn unanswered(&self, submitted: &Submitted, did: Unanswered) {
        if let Some(told) = submitted.told.clone() {
            self.tell(ConfirmationReport {
                unanswered: Some(did),
                ..told
            });
        }
    }

    /// Records a confirmation that stays in the client.
    pub fn left(&self, review: &Review, left: Left) {
        self.tell(self.told(review, None, Some(left)));
    }

    fn told(
        &self,
        review: &Review,
        request: Option<MessageId>,
        left: Option<Left>,
    ) -> ConfirmationReport {
        // Codex's reason goes in the summary, for the panel: not here.
        let command = review
            .summary
            .split_once("]\n")
            .filter(|(head, _)| head.starts_with("[network access to "))
            .map_or(review.summary.as_str(), |(_, c)| c);
        let command = command
            .rsplit_once("\n[outside the sandbox: ")
            .map_or(command, |(c, _)| c);
        let is_command = matches!(
            review.tool.as_str(),
            "run_command" | "Bash" | "bash" | "shell"
        );
        ConfirmationReport {
            request,
            at: Utc::now(),
            tool: review.tool.clone(),
            client: self.client.clone(),
            cwd: confirmation::cover_path(&review.cwd),
            command: confirmation::cover(command),
            shape: confirmation::shape(&review.tool, is_command.then_some(command)),
            why: review.why,
            left,
            call: review.call.clone(),
            prompt: review.prompt,
            unanswered: None,
        }
    }

    /// Sends `report` without holding anything up. A koined that keeps no
    /// record is not told again.
    fn tell(&self, report: ConfirmationReport) {
        if self.client.is_empty() || self.no_record.load(Ordering::Relaxed) {
            return;
        }
        let mut url = self.api.clone();
        url.path_segments_mut()
            .expect("checked API URL")
            .pop_if_empty()
            .extend(["api", "v1", "confirmations"]);
        let request = self
            .http
            .post(url)
            .bearer_auth(self.token.expose())
            .json(&report);
        let no_record = self.no_record.clone();
        tokio::spawn(async move {
            match request.send().await {
                Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => {
                    no_record.store(true, Ordering::Relaxed);
                }
                Ok(r) if !r.status().is_success() => {
                    tracing::debug!("confirmation not recorded: {}", r.status());
                }
                Ok(_) => {}
                Err(e) => tracing::debug!("confirmation not recorded: {}", e.without_url()),
            }
        });
    }

    /// Waits for the operator's decision on `submitted`, verified against the
    /// operator's key, this request and this agent. Goes on asking while
    /// koined is away, as in an update. Callers bound the wait.
    pub async fn decision(&self, submitted: &Submitted) -> anyhow::Result<Decision> {
        loop {
            let response = self
                .request(reqwest::Method::GET, Some(submitted.id.as_str()))
                .send()
                .await;
            let response = match response {
                Ok(r) if !r.status().is_server_error() => r.error_for_status()?,
                _ => {
                    sleep(DECISION_INTERVAL).await;
                    continue;
                }
            };
            if response.status() == reqwest::StatusCode::NO_CONTENT {
                sleep(DECISION_INTERVAL).await;
                continue;
            }
            let signed: SignedApproval = response.json().await?;
            signed.verify(&submitted.operator)?;
            let ApprovalMessage::Decision(ApprovalDecision {
                id: reviewed,
                agent: recipient,
                approved,
                reason,
                answers,
            }) = signed.message
            else {
                bail!("expected a signed tool approval decision")
            };
            if reviewed != submitted.id || &recipient != self.bus.identity() {
                bail!("operator decision does not match the waiting request");
            }
            submitted.report.record(if approved {
                ApprovalOutcome::Approved
            } else {
                ApprovalOutcome::Denied
            });
            return Ok(Decision {
                approved,
                reason,
                answers,
            });
        }
    }

    /// Withdraws a request the client settled another way.
    pub async fn cancel(&self, submitted: &Submitted) -> anyhow::Result<()> {
        submitted.report.record(ApprovalOutcome::Withdrawn);
        self.request(reqwest::Method::DELETE, Some(submitted.id.as_str()))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl crate::ports::OperatorApproval for ApprovalClient {
    async fn ask(
        &self,
        tool: &str,
        summary: &str,
        cwd: &str,
        wait: std::time::Duration,
    ) -> anyhow::Result<crate::ports::OperatorAnswer> {
        use crate::ports::OperatorAnswer;
        let wait = wait.min(std::time::Duration::from_secs(
            koine_protocol::approval::MAX_WAIT_SECONDS,
        ));
        if summary.len() > koine_protocol::approval::MAX_SUMMARY
            || cwd.len() > koine_protocol::approval::MAX_CWD
        {
            bail!("the request is too long for the panel");
        }
        let review = Review {
            conversation: "koine-tasks".into(),
            tool: tool.into(),
            summary: summary.into(),
            truncated: false,
            cwd: cwd.into(),
            expires_at: chrono::Utc::now() + chrono::Duration::from_std(wait)?,
            why: Why::Unknown,
            call: None,
            prompt: false,
            more: More::default(),
        };
        let Some(submitted) = self.send(review).await? else {
            return Ok(OperatorAnswer::None);
        };
        match tokio::time::timeout(wait, self.decision(&submitted)).await {
            Ok(Ok(d)) if d.approved => Ok(OperatorAnswer::Approved(submitted.id.to_string())),
            Ok(Ok(d)) => Ok(OperatorAnswer::Denied(d.reason)),
            Ok(Err(e)) => {
                let _ = self.cancel(&submitted).await;
                Err(e)
            }
            Err(_) => {
                let _ = self.cancel(&submitted).await;
                Ok(OperatorAnswer::None)
            }
        }
    }
}

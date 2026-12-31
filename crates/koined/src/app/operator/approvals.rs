//! Tool approval use cases. Only the operator's key signs a decision.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::approval::{
    ApprovalDecision, ApprovalManagement, ApprovalMessage, ApprovalRequest, MAX_CWD,
    MAX_IDENTIFIER, MAX_PROMPT_SECONDS, MAX_REASON, MAX_SUMMARY, MAX_WAIT_SECONDS, SignedApproval,
};
use koine_protocol::{AgentIdentity, MessageId};

use super::{Operator, OperatorError};
use crate::domain::approval::ApprovalStatus;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::ports::StoreError;

/// A bridge asks every second for the answer to a prompt it still shows.
const UNFOLLOWED: Duration = Duration::seconds(15);

fn identifier(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_IDENTIFIER
        && !value.chars().any(char::is_control)
}

/// What the operator read and answered of a request before approving it.
#[derive(Debug, Clone, Default)]
pub struct Read {
    /// The device showed its whole text.
    pub whole: bool,
    /// The answer to each of its questions.
    pub answers: BTreeMap<String, String>,
}

impl Operator {
    /// An agent's management default and conversation overrides.
    pub fn approval_management(
        &self,
        agent: &AgentIdentity,
    ) -> Result<ApprovalManagement, OperatorError> {
        Ok(self.store.approval_management(agent)?)
    }

    /// Sets management for one conversation or for the whole agent.
    pub async fn set_approval_management(
        &self,
        actor: &str,
        agent: &AgentIdentity,
        conversation: Option<&str>,
        managed: bool,
    ) -> Result<(), OperatorError> {
        if agent.agent_id().is_operator() || conversation.is_some_and(|id| !identifier(id)) {
            return Err(OperatorError::Invalid("invalid approval scope".into()));
        }
        if managed {
            let enrolled = self
                .store
                .agent(agent)?
                .ok_or_else(|| StoreError::NotFound(format!("agent {agent}")))?;
            if !enrolled.enabled {
                return Err(StoreError::Conflict(format!("disabled agent {agent}")).into());
            }
            // A new namespace may not yet have reached the periodic card sweep.
            self.ensure_card(agent.namespace()).await?;
        }
        let subject = format!(
            "{agent} {} {}",
            conversation.unwrap_or("all"),
            if managed { "on" } else { "off" }
        );
        let audit = AuditEvent {
            at: self.clock.now(),
            action: AuditAction::ToolManagementChanged,
            subject,
            actor: actor.to_owned(),
        };
        self.store
            .set_approval_management(agent, conversation, managed, &audit)?;
        // Turning management off cancels the scope's open requests.
        if !managed {
            self.approvals_changed();
        }
        Ok(())
    }

    /// Keeps a still-managed request signed by the authenticated agent.
    pub fn begin_approval(
        &self,
        agent: &AgentIdentity,
        signed: &SignedApproval,
    ) -> Result<bool, OperatorError> {
        let ApprovalMessage::Request(request) = &signed.message else {
            return Err(OperatorError::Invalid(
                "expected a signed tool approval request".into(),
            ));
        };
        let now = self.clock.now();
        let longest = if request.asked_at.is_some() {
            MAX_PROMPT_SECONDS
        } else {
            MAX_WAIT_SECONDS
        };
        if &request.agent != agent
            || !identifier(&request.conversation)
            || !identifier(&request.tool)
            || request.cwd.len() > MAX_CWD
            || request.summary.len() > MAX_SUMMARY
            || request.expires_at <= now
            || request.expires_at > now + Duration::seconds(longest as i64 + 10)
            || request.ring_at.is_some_and(|at| at > request.expires_at)
            || (request.ring_at.is_some() && request.asked_at.is_none())
            || !request.detail_fits()
        {
            return Err(OperatorError::Invalid(
                "invalid tool approval request".into(),
            ));
        }
        let key = self
            .store
            .agent(agent)?
            .filter(|a| a.enabled)
            .and_then(|a| a.public_key);
        if key.is_none_or(|key| signed.verify(&key).is_err()) {
            return Err(OperatorError::Invalid(
                "tool approval request signature did not verify".into(),
            ));
        }
        if request.truncated {
            return Ok(false);
        }
        let audit = AuditEvent {
            at: now,
            action: AuditAction::ToolApprovalRequested,
            subject: format!("{} {}", agent, request.id),
            actor: agent.to_string(),
        };
        let kept = self.store.begin_approval(request, &audit)?;
        if kept {
            if request.asked_at.is_some() {
                self.followed().insert(request.id.clone(), now);
            }
            self.approvals_changed();
        }
        Ok(kept)
    }

    /// The agent's still-valid decision, scoped to its authenticated identity.
    pub fn approval_status(
        &self,
        agent: &AgentIdentity,
        id: &MessageId,
    ) -> Result<ApprovalStatus, OperatorError> {
        let now = self.clock.now();
        let status = self.store.approval_status(agent, id, now)?;
        if let Some(last) = self.followed().get_mut(id) {
            *last = now;
        }
        Ok(status)
    }

    fn followed(&self) -> std::sync::MutexGuard<'_, HashMap<MessageId, DateTime<Utc>>> {
        self.followed.lock().expect("followed approvals lock")
    }

    /// Withdraws the requests of a prompt whose bridge no longer asks for
    /// the answer: its session is gone, and an approval would reach nobody.
    pub fn drop_unfollowed(&self) -> Result<Vec<MessageId>, OperatorError> {
        let now = self.clock.now();
        let mut open = self.store.pending_approvals(now)?;
        open.retain(|r| r.asked_at.is_some());
        let lost: Vec<ApprovalRequest> = {
            let mut followed = self.followed();
            followed.retain(|id, _| open.iter().any(|r| &r.id == id));
            open.into_iter()
                // Those from before a restart count from now.
                .filter(|r| now - *followed.entry(r.id.clone()).or_insert(now) > UNFOLLOWED)
                .collect()
        };
        for request in &lost {
            self.cancel_approval(&request.agent, &request.id)?;
        }
        Ok(lost.into_iter().map(|r| r.id).collect())
    }

    /// Withdraws the agent's own open request, once the client settled it
    /// another way. A decided, expired or unknown request is left as it is.
    pub fn cancel_approval(
        &self,
        agent: &AgentIdentity,
        id: &MessageId,
    ) -> Result<bool, OperatorError> {
        let audit = AuditEvent {
            at: self.clock.now(),
            action: AuditAction::ToolApprovalCancelled,
            subject: format!("{agent} {id}"),
            actor: agent.to_string(),
        };
        let cancelled = self.store.cancel_approval(agent, id, &audit)?;
        if cancelled {
            self.approvals_changed();
        }
        Ok(cancelled)
    }

    /// Forgets what answered and expired requests no longer need.
    pub fn settle_approvals(&self) -> Result<(), OperatorError> {
        Ok(self.store.settle_approvals(self.clock.now())?)
    }

    /// All active requests for the admin panel.
    pub fn pending_approvals(&self) -> Result<Vec<ApprovalRequest>, OperatorError> {
        Ok(self.store.pending_approvals(self.clock.now())?)
    }

    /// Signs and keeps one operator decision while the request is still open.
    pub fn decide_approval(
        &self,
        actor: &str,
        id: &MessageId,
        approved: bool,
        reason: Option<String>,
        read: Read,
    ) -> Result<bool, OperatorError> {
        let reason = reason
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if reason.as_ref().is_some_and(|s| s.len() > MAX_REASON) {
            return Err(OperatorError::Invalid(format!(
                "a reason can be at most {MAX_REASON} bytes"
            )));
        }
        let Some(request) = self.store.pending_approval(id, self.clock.now())? else {
            return Ok(false);
        };
        if approved && request.truncated {
            return Err(OperatorError::Invalid(
                "truncated tools require local approval".into(),
            ));
        }
        // A device that does not know of these texts would approve what it
        // did not show.
        if approved && request.detail.is_some() && !read.whole {
            return Err(OperatorError::Invalid(
                "this request has a text to read whole first: open it in the panel".into(),
            ));
        }
        let asked = |q: &str| request.questions.iter().any(|x| x.question == q);
        let answered = |q: &str| read.answers.get(q).is_some_and(|a| !a.trim().is_empty());
        let answers = if approved {
            if !request.questions.iter().all(|q| answered(&q.question)) {
                return Err(OperatorError::Invalid(
                    "it asks something: answer each question, in the panel".into(),
                ));
            }
            if read.answers.values().any(|a| a.len() > MAX_SUMMARY)
                || !read.answers.keys().all(|q| asked(q))
            {
                return Err(OperatorError::Invalid(
                    "not an answer to its questions".into(),
                ));
            }
            read.answers
        } else {
            BTreeMap::new()
        };
        let signed = SignedApproval::new(
            ApprovalMessage::Decision(ApprovalDecision {
                id: id.clone(),
                agent: request.agent.clone(),
                approved,
                reason,
                answers,
            }),
            &self.key,
        );
        let audit = AuditEvent {
            at: self.clock.now(),
            action: if approved {
                AuditAction::ToolApproved
            } else {
                AuditAction::ToolDenied
            },
            subject: format!("{} {}", request.agent, id),
            actor: actor.to_owned(),
        };
        let decided = self.store.decide_approval(id, &signed, &audit)?;
        if decided {
            self.approvals_changed();
        }
        Ok(decided)
    }
}

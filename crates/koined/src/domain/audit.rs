//! Audit trail: who changed what in the bus, kept for the admin panel.
//! Secrets never enter an event: subjects are names and identities only.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};

/// Actor recorded for janitor actions.
pub const JANITOR: &str = "janitor";

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    /// A namespace was created.
    NamespaceCreated,
    /// A namespace was deleted.
    NamespaceDeleted,
    /// An invitation was issued.
    InviteCreated,
    /// An unused invitation was withdrawn.
    InviteRevoked,
    /// An invitation was redeemed by a new agent.
    AgentEnrolled,
    /// An existing agent was enrolled again with a new signing key.
    AgentReenrolled,
    /// An agent's token was replaced.
    TokenRotated,
    /// An agent was disabled.
    AgentDisabled,
    /// An administrator removed an agent's retained card.
    CardForgotten,
    /// The janitor removed the card of an agent that was gone.
    CardExpired,
    /// An invitation was redeemed by a new machine.
    MachineEnrolled,
    /// A machine was disabled, with every agent it created.
    MachineDisabled,
    /// A disabled machine was deleted, with every agent it created.
    MachineDeleted,
    /// A disabled agent was deleted.
    AgentDeleted,
    /// An administrator sent a message from the panel.
    MessageSent,
    /// An administrator signed in (subject: the client IP).
    LoginSucceeded,
    /// The password was right but the second factor was wrong (subject:
    /// the client IP).
    LoginCodeFailed,
    /// An administrator signed in with a recovery code (subject: the
    /// client IP).
    RecoveryCodeUsed,
    /// An administrator set up the second factor.
    TotpEnrolled,
    /// An administrator's second factor was removed from the server's
    /// console.
    TotpReset,
    /// An administrator signed out.
    LoggedOut,
    /// A working group was created.
    GroupCreated,
    /// A working group's description changed.
    GroupUpdated,
    /// A working group's alias changed (subject: `<ns>:<group> <alias>`,
    /// no alias when it was cleared).
    GroupAliasChanged,
    /// A working group was deleted.
    GroupDeleted,
    /// An agent joined a working group (subject: `<ns>:<group> <agent_id>`).
    GroupMemberAdded,
    /// An agent left a working group (subject: `<ns>:<group> <agent_id>`).
    GroupMemberRemoved,
    /// An administrator wrote to a working group from the panel.
    GroupMessageSent,
    /// An administrator lifted the storm guard's cut of two agents
    /// (subject: `<ns>:<a> <b>`).
    PairRestored,
    /// An agent asked an operator to review a tool use.
    ToolApprovalRequested,
    /// An administrator approved a tool use.
    ToolApproved,
    /// An administrator denied a tool use.
    ToolDenied,
    /// An administrator changed the managed scope for tool reviews.
    ToolManagementChanged,
    /// A working group's mode changed (subject: `<ns>:<group> <mode>`).
    GroupModeChanged,
    /// An administrator opened a client session through a host's launcher
    /// (subject: `<launcher> <client> <project>`).
    SessionLaunched,
    /// An administrator closed a launcher's session (subject:
    /// `<launcher> <session>`).
    SessionClosed,
    /// An administrator woke a launcher's idle session (subject:
    /// `<launcher> <session>`).
    SessionWoken,
    /// A bridge withdrew its open tool review because the client settled it
    /// (subject: `<agent> <request>`).
    ToolApprovalCancelled,
    /// An administrator started watching a launcher session's terminal
    /// (subject: `<launcher> <session>`).
    TerminalViewed,
    /// An administrator stopped watching it (subject: `<launcher> <session>`).
    TerminalViewEnded,
    /// An administrator typed into a launcher session (subject: `<launcher>
    /// <session>`, how many characters and which named keys; never the
    /// text).
    TerminalInput,
    /// A launcher session was fitted to the screens watching it (subject:
    /// `<launcher> <session> <cols>x<rows>`).
    TerminalFitted,
    /// The last screen asking for a fit stopped watching; the launcher gives
    /// the session back its size within 30 s (subject: `<launcher>
    /// <session>`).
    TerminalFitEnded,
    /// An administrator read a launcher session's history (subject:
    /// `<launcher> <session> <n> lines`; never the text).
    TerminalHistoryViewed,
    /// An administrator let an agent read the record of confirmations
    /// (subject: the agent).
    ConfirmationReaderGranted,
    /// An administrator took that back (subject: the agent).
    ConfirmationReaderRemoved,
    /// An agent read the record of confirmations (subject: `<agent>` and
    /// what it asked for; never what it got).
    ConfirmationLogRead,
    /// An administrator changed a client's quota reserve (subject: the client).
    QuotaReserveChanged,
    /// An administrator let an agent ignore the quota reserve for a while
    /// (subject: the agent).
    QuotaOverrideSet,
    /// An administrator ended an agent's leave to ignore the reserve.
    QuotaOverrideCleared,
    /// An administrator gave a host a label for the panel (subject:
    /// `<host> <label>`).
    HostLabelSet,
    /// An administrator removed a host's label (subject: `<host>`).
    HostLabelCleared,
    /// An administrator deleted a file before it expired (subject:
    /// `<ns>:<sender> <message> <file>`).
    AttachmentDeleted,
    /// An administrator approved beforehand the commands of an agent that
    /// start some way (subject: `<agent> <start>`).
    AllowRuleAdded,
    /// An administrator took one back (subject: as above).
    AllowRuleRemoved,
    /// An administrator chose an agent's picture, or left it its own
    /// (subject: `<agent> <emoji>`, or the agent alone).
    PictureChanged,
    /// An administrator wrote a task for a group (subject: `<task> <ns>:<group>`).
    TaskCreated,
    /// An administrator paused, resumed, closed, reopened or cancelled a
    /// task (subject: `<task> <action>`).
    TaskChanged,
    /// A coordinator said a task is finished (subject: the task).
    TaskSubmitted,
    /// A coordinator added a subtask (subject: the subtask).
    SubtaskCreated,
    /// A coordinator gave a subtask to an agent (subject: `<subtask> <agent_id>`).
    SubtaskAssigned,
    /// An owner finished its subtask (subject: the subtask).
    SubtaskCompleted,
    /// A coordinator or an administrator cancelled a subtask (subject: the
    /// subtask).
    SubtaskCancelled,
    /// koined gave back the subtask of an owner that left its group
    /// (subject: `<subtask> <agent_id>`).
    SubtaskFreed,
    /// An administrator named a group's coordinator and substitute
    /// (subject: `<ns>:<group> <coordinator> <substitute>`).
    CoordinatorsChanged,
    /// An administrator changed what an agent may do (subject: `<agent>
    /// <capabilities>`).
    CapabilitiesChanged,
    /// The owner of a subtask handed it back.
    SubtaskHandedOff,
    /// The integration of a task was pushed, approved by the operator.
    IntegrationPushed,
    /// A subtask was paused: its owner is out of quota (subtask id).
    SubtaskPaused,
    /// A subtask paused for quota went on with its owner (subtask id).
    SubtaskResumed,
    /// An administrator added a device (subject: `<device> <name>`).
    DeviceAdded,
    /// A device signed in with its secret (subject: `<device> <client IP>`).
    DeviceLogin,
    /// A sign-in for a device had the wrong secret (subject: `<device>
    /// <client IP>`).
    DeviceLoginFailed,
    /// An administrator revoked a device (subject: `<device> <name>`).
    DeviceRevoked,
    /// An agent proposed changes (subject: `<proposal> <kind> <subject>, ...`).
    ProposalCreated,
    /// An administrator approved a proposal; ` (edited)` at the end when
    /// not as it was. Each change has its own event too.
    ProposalApproved,
    /// An administrator rejected a proposal.
    ProposalRejected,
    /// A proposal was closed without a decision: its agent took it back or
    /// was disabled, or nobody decided in time (then `koined` did it).
    ProposalClosed,
    /// An agent's role was set or removed (subject: the agent).
    RoleChanged,
    /// A group has a new norm (subject: `<group> <norm>`, never the text,
    /// here and below).
    NormAdded,
    /// A norm was rewritten.
    NormChanged,
    /// A norm was deleted.
    NormRemoved,
    /// An administrator kept norms after reading them (subject: their ids).
    NormsConfirmed,
}

const ACTIONS: [(AuditAction, &str); 83] = [
    (AuditAction::NamespaceCreated, "namespace_created"),
    (AuditAction::NamespaceDeleted, "namespace_deleted"),
    (AuditAction::InviteCreated, "invite_created"),
    (AuditAction::InviteRevoked, "invite_revoked"),
    (AuditAction::AgentEnrolled, "agent_enrolled"),
    (AuditAction::AgentReenrolled, "agent_reenrolled"),
    (AuditAction::TokenRotated, "token_rotated"),
    (AuditAction::AgentDisabled, "agent_disabled"),
    (AuditAction::CardForgotten, "card_forgotten"),
    (AuditAction::CardExpired, "card_expired"),
    (AuditAction::MachineEnrolled, "machine_enrolled"),
    (AuditAction::MachineDisabled, "machine_disabled"),
    (AuditAction::MachineDeleted, "machine_deleted"),
    (AuditAction::AgentDeleted, "agent_deleted"),
    (AuditAction::MessageSent, "message_sent"),
    (AuditAction::LoginSucceeded, "login"),
    (AuditAction::LoginCodeFailed, "login_code_failed"),
    (AuditAction::RecoveryCodeUsed, "recovery_code_used"),
    (AuditAction::TotpEnrolled, "totp_enrolled"),
    (AuditAction::TotpReset, "totp_reset"),
    (AuditAction::LoggedOut, "logout"),
    (AuditAction::GroupCreated, "group_created"),
    (AuditAction::GroupUpdated, "group_updated"),
    (AuditAction::GroupAliasChanged, "group_alias_changed"),
    (AuditAction::GroupDeleted, "group_deleted"),
    (AuditAction::GroupMemberAdded, "group_member_added"),
    (AuditAction::GroupMemberRemoved, "group_member_removed"),
    (AuditAction::GroupMessageSent, "group_message_sent"),
    (AuditAction::PairRestored, "pair_restored"),
    (
        AuditAction::ToolApprovalRequested,
        "tool_approval_requested",
    ),
    (AuditAction::ToolApproved, "tool_approved"),
    (AuditAction::ToolDenied, "tool_denied"),
    (
        AuditAction::ToolManagementChanged,
        "tool_management_changed",
    ),
    (AuditAction::GroupModeChanged, "group_mode_changed"),
    (AuditAction::SessionLaunched, "session_launched"),
    (AuditAction::SessionClosed, "session_closed"),
    (AuditAction::SessionWoken, "session_woken"),
    (
        AuditAction::ToolApprovalCancelled,
        "tool_approval_cancelled",
    ),
    (AuditAction::TerminalViewed, "terminal_viewed"),
    (AuditAction::TerminalViewEnded, "terminal_view_ended"),
    (AuditAction::TerminalInput, "terminal_input"),
    (AuditAction::TerminalFitted, "terminal_fitted"),
    (AuditAction::TerminalFitEnded, "terminal_fit_ended"),
    (
        AuditAction::TerminalHistoryViewed,
        "terminal_history_viewed",
    ),
    (
        AuditAction::ConfirmationReaderGranted,
        "confirmation_reader_granted",
    ),
    (
        AuditAction::ConfirmationReaderRemoved,
        "confirmation_reader_removed",
    ),
    (AuditAction::ConfirmationLogRead, "confirmation_log_read"),
    (AuditAction::QuotaReserveChanged, "quota_reserve_changed"),
    (AuditAction::QuotaOverrideSet, "quota_override_set"),
    (AuditAction::QuotaOverrideCleared, "quota_override_cleared"),
    (AuditAction::HostLabelSet, "host_label_set"),
    (AuditAction::HostLabelCleared, "host_label_cleared"),
    (AuditAction::AttachmentDeleted, "attachment_deleted"),
    (AuditAction::AllowRuleAdded, "allow_rule_added"),
    (AuditAction::AllowRuleRemoved, "allow_rule_removed"),
    (AuditAction::PictureChanged, "picture_changed"),
    (AuditAction::TaskCreated, "task_created"),
    (AuditAction::TaskChanged, "task_changed"),
    (AuditAction::TaskSubmitted, "task_submitted"),
    (AuditAction::SubtaskCreated, "subtask_created"),
    (AuditAction::SubtaskAssigned, "subtask_assigned"),
    (AuditAction::SubtaskCompleted, "subtask_completed"),
    (AuditAction::SubtaskCancelled, "subtask_cancelled"),
    (AuditAction::SubtaskFreed, "subtask_freed"),
    (AuditAction::CoordinatorsChanged, "coordinators_changed"),
    (AuditAction::CapabilitiesChanged, "capabilities_changed"),
    (AuditAction::SubtaskHandedOff, "subtask_handed_off"),
    (AuditAction::IntegrationPushed, "integration_pushed"),
    (AuditAction::SubtaskPaused, "subtask_paused"),
    (AuditAction::SubtaskResumed, "subtask_resumed"),
    (AuditAction::DeviceAdded, "device_added"),
    (AuditAction::DeviceLogin, "device_login"),
    (AuditAction::DeviceLoginFailed, "device_login_failed"),
    (AuditAction::DeviceRevoked, "device_revoked"),
    (AuditAction::ProposalCreated, "proposal_created"),
    (AuditAction::ProposalApproved, "proposal_approved"),
    (AuditAction::ProposalRejected, "proposal_rejected"),
    (AuditAction::ProposalClosed, "proposal_closed"),
    (AuditAction::RoleChanged, "role_changed"),
    (AuditAction::NormAdded, "norm_added"),
    (AuditAction::NormChanged, "norm_changed"),
    (AuditAction::NormRemoved, "norm_removed"),
    (AuditAction::NormsConfirmed, "norms_confirmed"),
];

impl AuditAction {
    /// Stable name used in storage and in the API.
    pub fn as_str(self) -> &'static str {
        ACTIONS
            .iter()
            .find(|(a, _)| *a == self)
            .map(|(_, s)| *s)
            .expect("every action has a name")
    }
}

impl fmt::Display for AuditAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An unknown action name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown audit action `{0}`")]
pub struct UnknownAction(pub String);

impl FromStr for AuditAction {
    type Err = UnknownAction;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ACTIONS
            .iter()
            .find(|(_, name)| *name == s)
            .map(|(a, _)| *a)
            .ok_or_else(|| UnknownAction(s.to_owned()))
    }
}

/// One entry of the audit trail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEvent {
    /// When.
    pub at: DateTime<Utc>,
    /// What.
    pub action: AuditAction,
    /// On what: a namespace, `<ns>:<agent_id>` or an invitation id.
    pub subject: String,
    /// Who: an administrator, `invite:<id>`, `machine:<ns>:<name>` or
    /// [`JANITOR`].
    pub actor: String,
}

impl AuditEvent {
    /// An event at `at`.
    pub fn new(
        at: DateTime<Utc>,
        action: AuditAction,
        subject: impl Into<String>,
        actor: impl Into<String>,
    ) -> Self {
        Self {
            at,
            action,
            subject: subject.into(),
            actor: actor.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_names_round_trip_and_are_unique() {
        let mut names = std::collections::HashSet::new();
        for (action, name) in ACTIONS {
            assert_eq!(action.as_str(), name);
            assert_eq!(name.parse::<AuditAction>().unwrap(), action);
            assert!(names.insert(name), "duplicate name {name}");
        }
        assert!("agent_renamed".parse::<AuditAction>().is_err());
    }
}

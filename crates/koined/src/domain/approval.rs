//! Lifecycle of one approval as seen by the waiting bridge.

use koine_protocol::approval::SignedApproval;

/// An agent can read only its own, still-valid approval.
pub enum ApprovalStatus {
    /// Unknown, cancelled or past its expiry.
    Unavailable,
    /// Waiting for an operator.
    Pending,
    /// Signed operator decision.
    Decided(Box<SignedApproval>),
}

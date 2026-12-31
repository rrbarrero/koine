//! Wire protocol and pure domain types of the koine agent bus.
//!
//! This crate performs no I/O and depends on no runtime, MQTT, HTTP or
//! storage library. Every identifier is validated when it is built or
//! deserialized, so values from the network can be used in topics and
//! storage keys without further checks.

pub mod alias;
pub mod approval;
pub mod card;
pub mod confirmation;
pub mod envelope;
pub mod group;
pub mod ids;
pub mod launch;
pub mod quota;
pub mod reserve;
pub mod roster;
pub mod signing;
pub mod telemetry;
pub mod topics;
pub mod waiting;

pub use card::{AgentCard, AgentKind, LastFailure};
pub use envelope::{Attachment, AttachmentKey, Envelope, EnvelopeError, FileName, ForUser};
pub use group::{Group, GroupMode, Groups};
pub use ids::{
    AgentId, AgentIdentity, Alias, GroupName, InvalidId, MessageId, Namespace, OPERATOR_ID,
    ProbeClientId, Sha256,
};
pub use quota::{AgentQuota, QuotaWindow};
pub use reserve::{QuotaPause, QuotaReserve, QuotaReserves};
pub use roster::Roster;
pub use signing::{PublicKey, SigningKey, VerifyError};
pub use topics::{Topic, Topics};

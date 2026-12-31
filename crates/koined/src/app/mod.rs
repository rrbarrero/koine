//! Use cases of the control plane.

pub mod admin;
pub mod attachments;
pub mod audit;
pub mod confirmations;
pub mod enroll;
pub mod favorites;
pub mod groups;
pub mod host_labels;
pub mod janitor;
pub mod live;
pub mod mqtt_access;
pub mod norms;
pub mod operator;
pub mod passwords;
pub mod proposals;
pub mod push;
pub mod reserves;
pub mod revoke;
pub mod roster;
pub mod starred;
pub mod tasks;
pub mod telemetry;
pub mod waiting;

#[cfg(test)]
pub(crate) mod tests;

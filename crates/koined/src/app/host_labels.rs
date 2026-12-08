//! Host labels: names administrators give hosts in the panel. Only the
//! panel shows them; tokens, ACLs, cards and the bridges keep the name each
//! host detects.

use std::sync::{Arc, Mutex};

use koine_protocol::AgentId;
use tokio::sync::broadcast;

use super::live::LiveCards;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::host_label::{self, HostLabel, HostNames, LabelError};
use crate::ports::{Clock, Store, StoreError};

/// Why a label change failed.
#[derive(Debug, thiserror::Error)]
pub enum HostLabelError {
    /// Malformed (`400`) or already shown by another host (`409`).
    #[error(transparent)]
    Label(#[from] LabelError),
    /// Storage failed (`500`).
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Labels of every host, and a feed of their changes for the panel.
pub struct HostLabels {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    live: Arc<LiveCards>,
    changes: broadcast::Sender<()>,
    /// One change at a time, so two can't take the same name.
    writing: Mutex<()>,
}

impl HostLabels {
    /// Labels kept in `store`; hosts seen in `live` cards and among the
    /// enrolled machines count for uniqueness.
    pub fn new(store: Arc<dyn Store>, clock: Arc<dyn Clock>, live: Arc<LiveCards>) -> Self {
        Self {
            store,
            clock,
            live,
            changes: broadcast::channel(16).0,
            writing: Mutex::default(),
        }
    }

    /// Every label, by host.
    pub fn list(&self) -> Result<Vec<HostLabel>, StoreError> {
        self.store.host_labels()
    }

    /// A tick after each change.
    pub fn follow(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    /// The hosts the panel shows, with their labels.
    fn names(&self) -> Result<HostNames, StoreError> {
        let operator = AgentId::operator();
        let mut known: std::collections::BTreeSet<String> = self
            .live
            .snapshot()
            .into_iter()
            .filter(|c| c.id != operator && !c.host.is_empty())
            .map(|c| c.host)
            .collect();
        known.extend(
            self.store
                .list_machines()?
                .into_iter()
                .map(|m| m.name.to_string()),
        );
        let labels = self
            .list()?
            .into_iter()
            .map(|l| (l.host, l.label))
            .collect();
        Ok(HostNames { known, labels })
    }

    /// Gives `host` the label `text`; an empty one removes it. Returns the
    /// label now shown (`None`: the detected name). Each change is audited.
    pub fn set(&self, by: &str, host: &str, text: &str) -> Result<Option<String>, HostLabelError> {
        let host = host_label::host(host)?;
        let label = host_label::label(text)?;
        let _one = self.writing.lock().expect("host labels");
        self.names()?.check(host, label)?;
        let audit = match label {
            Some(label) => AuditEvent::new(
                self.clock.now(),
                AuditAction::HostLabelSet,
                format!("{host} {label}"),
                by,
            ),
            None => AuditEvent::new(self.clock.now(), AuditAction::HostLabelCleared, host, by),
        };
        if self
            .store
            .set_host_label(host, label, self.clock.now(), &audit)?
        {
            // No receivers is fine: nobody has the panel open.
            let _ = self.changes.send(());
        }
        Ok(label.map(str::to_owned))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::live::CardChange;
    use crate::app::tests::World;
    use crate::domain::audit::AuditAction;

    fn card(id: &str, host: &str) -> koine_protocol::AgentCard {
        let mut c = crate::domain::operator::card(
            &koine_protocol::Namespace::parse("ns").unwrap(),
            koine_protocol::SigningKey::from_bytes(&[1; 32]).public_key(),
            chrono::DateTime::UNIX_EPOCH,
            "0",
        );
        c.id = AgentId::parse(id).unwrap();
        c.host = host.to_owned();
        c
    }

    fn labels(world: &World) -> (HostLabels, Arc<LiveCards>) {
        let live = Arc::new(LiveCards::default());
        for (id, host) in [("a", "cachyos-x8664"), ("b", "vps-aa77eed6")] {
            live.apply(CardChange::Updated(Box::new(card(id, host))));
        }
        (
            HostLabels::new(world.store.clone(), world.clock.clone(), live.clone()),
            live,
        )
    }

    fn audit(world: &World) -> Vec<(AuditAction, String, String)> {
        world
            .store
            .recent_events(10)
            .unwrap()
            .into_iter()
            .filter(|e| {
                matches!(
                    e.action,
                    AuditAction::HostLabelSet | AuditAction::HostLabelCleared
                )
            })
            .map(|e| (e.action, e.subject, e.actor))
            .collect()
    }

    #[test]
    fn labels_are_set_replaced_and_cleared_with_an_audit_entry_each() {
        let world = World::new();
        let (labels, _) = labels(&world);
        let mut ticks = labels.follow();
        assert_eq!(
            labels.set("admin", "vps-aa77eed6", "  Build box ").unwrap(),
            Some("Build box".to_owned())
        );
        assert_eq!(ticks.try_recv(), Ok(()));
        labels.set("admin", "vps-aa77eed6", "Build box").unwrap();
        assert!(ticks.try_recv().is_err(), "nothing changed, nothing sent");
        labels.set("admin", "vps-aa77eed6", "CI").unwrap();
        let listed = labels.list().unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|l| (l.host.as_str(), l.label.as_str()))
                .collect::<Vec<_>>(),
            [("vps-aa77eed6", "CI")]
        );
        assert_eq!(labels.set("admin", "vps-aa77eed6", " ").unwrap(), None);
        assert!(labels.list().unwrap().is_empty());
        labels.set("admin", "vps-aa77eed6", "").unwrap();
        let s = |s: &str| s.to_owned();
        assert_eq!(
            audit(&world),
            [
                (AuditAction::HostLabelCleared, s("vps-aa77eed6"), s("admin")),
                (AuditAction::HostLabelSet, s("vps-aa77eed6 CI"), s("admin")),
                (
                    AuditAction::HostLabelSet,
                    s("vps-aa77eed6 Build box"),
                    s("admin")
                ),
            ],
            "one entry per change, newest first"
        );
    }

    #[test]
    fn a_label_must_not_repeat_what_another_host_shows() {
        let world = World::new();
        let (labels, _) = labels(&world);
        assert!(matches!(
            labels.set("admin", "vps-aa77eed6", " CachyOS-x8664 "),
            Err(HostLabelError::Label(LabelError::Taken(_)))
        ));
        labels.set("admin", "cachyos-x8664", "Desk").unwrap();
        assert!(matches!(
            labels.set("admin", "vps-aa77eed6", "desk"),
            Err(HostLabelError::Label(LabelError::Taken(_)))
        ));
        // The labelled host's detected name is free now...
        labels
            .set("admin", "vps-aa77eed6", "cachyos-x8664")
            .unwrap();
        // ...so that host can't go back to it.
        assert!(matches!(
            labels.set("admin", "cachyos-x8664", ""),
            Err(HostLabelError::Label(LabelError::Taken(_)))
        ));
        assert!(matches!(
            labels.set("admin", "vps-aa77eed6", "a\tb"),
            Err(HostLabelError::Label(LabelError::Invalid(_)))
        ));
        assert_eq!(audit(&world).len(), 2, "refusals change nothing");
    }

    #[tokio::test]
    async fn enrolled_machines_count_as_hosts_and_the_operator_does_not() {
        let world = World::new();
        let (labels, live) = labels(&world);
        // A machine whose agents have no card yet still shows as a host.
        let invite = world.invite("ns");
        world
            .enrollment
            .enroll_machine(&invite, Some("mini"))
            .await
            .unwrap();
        assert!(matches!(
            labels.set("admin", "vps-aa77eed6", "MINI"),
            Err(HostLabelError::Label(LabelError::Taken(_)))
        ));
        live.apply(CardChange::Updated(Box::new(card("operator", "koined"))));
        labels.set("admin", "vps-aa77eed6", "koined").unwrap();
    }
}

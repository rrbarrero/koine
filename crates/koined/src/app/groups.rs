//! Working groups: administrators organise the agents of a namespace by
//! initiative. koined keeps them and publishes each namespace's groups,
//! retained, for its bridges.

use std::collections::BTreeMap;
use std::sync::Arc;

use koine_protocol::group::MAX_DESCRIPTION_BYTES;
use koine_protocol::{AgentId, Group, GroupMode, GroupName, Groups, Namespace};
use tokio::sync::Mutex;

use super::audit::record;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::ports::{Clock, GroupBus, Store, StoreError};

/// Why a group operation failed.
#[derive(Debug, thiserror::Error)]
pub enum GroupError {
    /// Bad request data (`400`).
    #[error("{0}")]
    Invalid(String),
    /// Storage refused (`404`, `409`, `500`).
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Working groups of every namespace.
pub struct WorkingGroups {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    bus: Arc<dyn GroupBus>,
    /// What the broker retains now, by namespace; one sync at a time.
    published: Mutex<BTreeMap<Namespace, Groups>>,
}

/// Parses `<ns>:<group>`.
pub fn parse_id(id: &str) -> Result<(Namespace, GroupName), GroupError> {
    let (ns, name) = id
        .split_once(':')
        .ok_or_else(|| GroupError::Invalid(format!("`{id}` is not <namespace>:<group>")))?;
    let invalid = |e: koine_protocol::InvalidId| GroupError::Invalid(e.to_string());
    Ok((
        Namespace::parse(ns).map_err(invalid)?,
        GroupName::parse(name).map_err(invalid)?,
    ))
}

/// Name of a mode for the audit log: one of the two presets, or `custom`
/// with what is on.
pub fn mode_name(mode: GroupMode) -> String {
    match mode {
        m if m == GroupMode::default() => "economy".to_owned(),
        GroupMode {
            mentions_only: false,
            replies_to_group: true,
            panel_sees_agents: true,
        } => "conversation".to_owned(),
        m => format!(
            "custom (mentions_only={}, replies_to_group={}, panel_sees_agents={})",
            m.mentions_only, m.replies_to_group, m.panel_sees_agents
        ),
    }
}

fn description(text: &str) -> Result<&str, GroupError> {
    let text = text.trim();
    if text.len() > MAX_DESCRIPTION_BYTES {
        return Err(GroupError::Invalid(format!(
            "the description is longer than {MAX_DESCRIPTION_BYTES} bytes"
        )));
    }
    Ok(text)
}

impl WorkingGroups {
    /// Groups over `store`, published on `bus`.
    pub fn new(store: Arc<dyn Store>, clock: Arc<dyn Clock>, bus: Arc<dyn GroupBus>) -> Self {
        Self {
            store,
            clock,
            bus,
            published: Mutex::default(),
        }
    }

    fn audit(&self, by: &str, action: AuditAction, subject: String) {
        record(
            &*self.store,
            &AuditEvent::new(self.clock.now(), action, subject, by),
        );
    }

    /// Every group, by namespace and name.
    pub fn list(&self) -> Result<Vec<(Namespace, Group)>, GroupError> {
        Ok(self.store.groups()?)
    }

    /// The group `<ns>:<group>`.
    pub fn get(&self, id: &str) -> Result<(Namespace, Group), GroupError> {
        let (ns, name) = parse_id(id)?;
        self.list()?
            .into_iter()
            .find(|(n, g)| *n == ns && g.name == name)
            .ok_or_else(|| GroupError::Store(StoreError::NotFound(format!("group {ns}:{name}"))))
    }

    /// Creates a group in `namespace`.
    pub fn create(
        &self,
        by: &str,
        namespace: &str,
        name: &str,
        text: &str,
    ) -> Result<String, GroupError> {
        let invalid = |e: koine_protocol::InvalidId| GroupError::Invalid(e.to_string());
        let ns = Namespace::parse(namespace).map_err(invalid)?;
        let name = GroupName::parse(name).map_err(invalid)?;
        self.store
            .create_group(&ns, &name, description(text)?, self.clock.now())?;
        let id = format!("{ns}:{name}");
        self.audit(by, AuditAction::GroupCreated, id.clone());
        Ok(id)
    }

    /// Replaces the description of `<ns>:<group>`.
    pub fn update(&self, by: &str, id: &str, text: &str) -> Result<(), GroupError> {
        let (ns, name) = parse_id(id)?;
        self.store.update_group(&ns, &name, description(text)?)?;
        self.audit(by, AuditAction::GroupUpdated, format!("{ns}:{name}"));
        Ok(())
    }

    /// Sets the name the panel shows for group `id`; an empty text (or its
    /// own name) shows the name again. `false` if it was already so.
    pub fn set_alias(&self, by: &str, id: &str, text: &str) -> Result<bool, GroupError> {
        let (ns, group) = self.get(id)?;
        let alias = koine_protocol::group::alias(text).map_err(GroupError::Invalid)?;
        let kept = alias.filter(|a| koine_protocol::group::alias_key(a) != group.name.as_str());
        if group.alias.as_deref() == kept {
            return Ok(false);
        }
        self.store.set_group_alias(&ns, &group.name, kept)?;
        let subject = format!("{ns}:{}", group.name);
        self.audit(
            by,
            AuditAction::GroupAliasChanged,
            match kept {
                Some(a) => format!("{subject} {a}"),
                None => subject,
            },
        );
        Ok(true)
    }

    /// Replaces how messages flow in group `id`. `false` if it was already so.
    pub fn set_mode(&self, by: &str, id: &str, mode: GroupMode) -> Result<bool, GroupError> {
        let (ns, group) = self.get(id)?;
        if group.mode == mode {
            return Ok(false);
        }
        self.store.set_group_mode(&ns, &group.name, mode)?;
        self.audit(
            by,
            AuditAction::GroupModeChanged,
            format!("{ns}:{} {}", group.name, mode_name(mode)),
        );
        Ok(true)
    }

    /// Deletes `<ns>:<group>`.
    pub fn delete(&self, by: &str, id: &str) -> Result<(), GroupError> {
        let (ns, name) = parse_id(id)?;
        self.store.delete_group(&ns, &name)?;
        self.audit(by, AuditAction::GroupDeleted, format!("{ns}:{name}"));
        Ok(())
    }

    /// Adds the agent `agent` (an id of the group's namespace).
    pub fn add_member(&self, by: &str, id: &str, agent: &str) -> Result<(), GroupError> {
        let (ns, name) = parse_id(id)?;
        let agent = AgentId::parse(agent).map_err(|e| GroupError::Invalid(e.to_string()))?;
        if self.store.add_group_member(&ns, &name, &agent)? {
            self.audit(
                by,
                AuditAction::GroupMemberAdded,
                format!("{ns}:{name} {agent}"),
            );
        }
        Ok(())
    }

    /// Removes the agent `agent` from the group.
    pub fn remove_member(&self, by: &str, id: &str, agent: &str) -> Result<(), GroupError> {
        let (ns, name) = parse_id(id)?;
        let agent = AgentId::parse(agent).map_err(|e| GroupError::Invalid(e.to_string()))?;
        if self.store.remove_group_member(&ns, &name, &agent)? {
            self.audit(
                by,
                AuditAction::GroupMemberRemoved,
                format!("{ns}:{name} {agent}"),
            );
        }
        Ok(())
    }

    /// Publishes the groups of every namespace whose groups changed since
    /// the last publish, and clears those of deleted namespaces. Called
    /// after each change and periodically, so a failed publish (or a change
    /// made elsewhere, like deleting an agent) is retried.
    pub async fn sync(&self) -> anyhow::Result<()> {
        let mut published = self.published.lock().await;
        let mut wanted: BTreeMap<Namespace, Groups> = self
            .store
            .list_namespaces()?
            .into_iter()
            .map(|n| (n.name, Groups::default()))
            .collect();
        for (ns, group) in self.store.groups()? {
            wanted.entry(ns).or_default().groups.push(group);
        }
        let gone: Vec<Namespace> = published
            .keys()
            .filter(|ns| !wanted.contains_key(*ns))
            .cloned()
            .collect();
        for ns in gone {
            self.bus.clear_groups(&ns).await?;
            published.remove(&ns);
        }
        for (ns, groups) in wanted {
            if published.get(&ns) != Some(&groups) {
                self.bus.publish_groups(&ns, &groups).await?;
                published.insert(ns, groups);
            }
        }
        Ok(())
    }
}

use koine_protocol::approval::{PUSH_TOOL, push_summary};
use koine_protocol::{Alias, SigningKey};

use super::*;
use crate::app::live::CardChange;
use crate::app::tests::World as TestWorld;

struct Fixture {
    world: TestWorld,
    live: Arc<LiveCards>,
    tasks: Tasks,
    notices: mpsc::UnboundedReceiver<Notice>,
}

fn ns() -> Namespace {
    Namespace::parse("ns").unwrap()
}

fn who(id: &str) -> AgentIdentity {
    AgentIdentity::parse(&format!("ns:{id}")).unwrap()
}

fn card(id: &str, online: bool) -> AgentCard {
    let mut c = crate::domain::operator::card(
        &ns(),
        SigningKey::from_bytes(&[1; 32]).public_key(),
        chrono::DateTime::UNIX_EPOCH,
        "0",
    );
    c.id = AgentId::parse(id).unwrap();
    c.alias = Some(Alias::parse(format!("{id}-alias")).unwrap());
    c.online = online;
    c
}

impl Fixture {
    /// Group `payments` with `lead`, `backup`, `web` and `api`, all
    /// connected; `lead` coordinates and `backup` stands in.
    async fn new() -> Self {
        let world = TestWorld::new();
        let group = GroupName::parse("payments").unwrap();
        world
            .store
            .create_group(&ns(), &group, "", world.clock.now())
            .unwrap();
        let live = Arc::new(LiveCards::default());
        for id in ["lead", "backup", "web", "api", "outsider"] {
            world.agent("ns", id).await;
            if id != "outsider" {
                world
                    .store
                    .add_group_member(&ns(), &group, &AgentId::parse(id).unwrap())
                    .unwrap();
            }
            live.apply(CardChange::Updated(Box::new(card(id, true))));
        }
        let (tx, notices) = mpsc::unbounded_channel();
        let tasks = Tasks::new(
            world.store.clone(),
            world.store.clone(),
            world.clock.clone(),
            live.clone(),
            TaskLimits::default(),
            tx,
        );
        tasks
            .set_coordinators(
                "admin",
                "ns:payments",
                &Coordinators {
                    coordinator: Some(AgentId::parse("lead").unwrap()),
                    substitute: Some(AgentId::parse("backup").unwrap()),
                },
            )
            .await
            .unwrap();
        Self {
            world,
            live,
            tasks,
            notices,
        }
    }

    fn told(&mut self) -> Vec<(String, bool, String)> {
        let mut out = Vec::new();
        while let Ok(n) = self.notices.try_recv() {
            out.push((n.to.agent_id().to_string(), n.coordinator, n.line));
        }
        out
    }

    async fn task(&self) -> Task {
        self.tasks
            .create(
                "admin",
                "ns:payments",
                &NewTask {
                    title: "Refunds".into(),
                    description: "Add refunds.".into(),
                    ..NewTask::default()
                },
            )
            .await
            .unwrap()
    }

    async fn subtask(&self, task: &Task, requires: &[&str]) -> String {
        self.tasks
            .create_subtask(
                &who("lead"),
                &task.id,
                &NewSubtask {
                    title: "Endpoint".into(),
                    description: "POST /refunds".into(),
                    requires: requires.iter().map(|s| (*s).to_owned()).collect(),
                    integration: false,
                },
            )
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_task_goes_from_the_operator_to_the_coordinator_to_a_member_and_back() {
    let mut f = Fixture::new().await;
    let task = f.task().await;
    let told = f.told();
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].0.as_str(), told[0].1), ("lead", true));
    assert!(told[0].2.contains(&task.id) && told[0].2.contains("Refunds"));

    let sub = f.subtask(&task, &[]).await;
    assert_eq!(sub, format!("{}-1", task.id));
    // By alias, as list_agents shows it.
    f.tasks
        .assign(&who("lead"), &sub, "web-alias")
        .await
        .unwrap();
    let told = f.told();
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].0.as_str(), told[0].1), ("web", false));
    assert!(told[0].2.contains(&sub));

    let mine = f.tasks.list_for(&who("web")).unwrap();
    assert_eq!(mine["tasks"][0]["your_subtask"], sub);
    assert_eq!(mine["tasks"][0]["you_coordinate"], false);
    let view = f.tasks.subtask_for(&who("web"), &sub).unwrap();
    assert_eq!(view["task"]["written_by"], "operator");
    assert_eq!(view["subtask"]["written_by"], "lead");
    assert_eq!(view["yours"], true);

    f.tasks
        .progress(&who("web"), &sub, "half way", None)
        .await
        .unwrap();
    f.tasks
        .complete(&who("web"), &sub, "done, tests pass", None, None)
        .await
        .unwrap();
    let told = f.told();
    assert_eq!(told.len(), 1);
    assert!(told[0].2.contains("submit_task"), "{}", told[0].2);

    f.tasks
        .submit(&who("lead"), &task.id, "refunds work")
        .await
        .unwrap();
    f.tasks
        .act("admin", &task.id, OperatorAction::Close, "")
        .await
        .unwrap();
    let stored = f.world.store.task(&task.id).unwrap().unwrap();
    assert_eq!(stored.state, TaskState::Closed);
    assert!(
        f.tasks.list_for(&who("web")).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let audit: Vec<String> = f
        .world
        .store
        .recent_events(20)
        .unwrap()
        .into_iter()
        .map(|e| e.action.to_string())
        .collect();
    for action in [
        "task_created",
        "subtask_created",
        "subtask_assigned",
        "subtask_completed",
        "task_submitted",
        "task_changed",
        "coordinators_changed",
    ] {
        assert!(audit.iter().any(|a| a == action), "{action}: {audit:?}");
    }
}

#[tokio::test]
async fn only_the_coordinator_splits_and_only_members_read() {
    let f = Fixture::new().await;
    let task = f.task().await;
    let input = NewSubtask {
        title: "t".into(),
        description: "d".into(),
        requires: vec![],
        integration: false,
    };
    assert!(matches!(
        f.tasks.create_subtask(&who("web"), &task.id, &input).await,
        Err(TasksError::Task(TaskError::Forbidden(_)))
    ));
    assert!(matches!(
        f.tasks.get_for(&who("outsider"), &task.id),
        Err(TasksError::Task(TaskError::Forbidden(_)))
    ));
    let member = f.tasks.get_for(&who("web"), &task.id).unwrap();
    assert!(member.get("members").is_none());
    let lead = f.tasks.get_for(&who("lead"), &task.id).unwrap();
    assert_eq!(lead["you_coordinate"], true);
    assert_eq!(lead["members"].as_array().unwrap().len(), 4);
    // Another namespace sees nothing.
    assert!(matches!(
        f.tasks
            .get_for(&AgentIdentity::parse("other:lead").unwrap(), &task.id),
        Err(TasksError::Task(TaskError::NotFound(_)))
    ));
}

#[tokio::test]
async fn subtasks_go_only_to_members_with_the_capabilities() {
    let f = Fixture::new().await;
    let task = f.task().await;
    let sub = f.subtask(&task, &["push"]).await;
    assert!(matches!(
        f.tasks.assign(&who("lead"), &sub, "web").await,
        Err(TasksError::Task(TaskError::Conflict(m))) if m.contains("push")
    ));
    assert!(matches!(
        f.tasks.assign(&who("lead"), &sub, "outsider").await,
        Err(TasksError::Task(TaskError::Conflict(m))) if m.contains("member")
    ));
    assert!(
        f.tasks
            .set_capabilities("admin", "ns:web", &["root".into()])
            .is_err()
    );
    f.tasks
        .set_capabilities("admin", "ns:web", &["push".into()])
        .unwrap();
    f.tasks.assign(&who("lead"), &sub, "web").await.unwrap();
    // One subtask at a time.
    let other = f.subtask(&task, &[]).await;
    assert!(matches!(
        f.tasks.assign(&who("lead"), &other, "web").await,
        Err(TasksError::Task(TaskError::Conflict(m))) if m.contains("one at a time")
    ));
    let overview = f.tasks.overview().unwrap();
    assert_eq!(overview["capabilities"]["ns:web"][0], "push");
}

#[tokio::test]
async fn the_substitute_coordinates_while_the_coordinator_is_away() {
    let mut f = Fixture::new().await;
    f.live
        .apply(CardChange::Updated(Box::new(card("lead", false))));
    let task = f.task().await;
    let told = f.told();
    assert_eq!(told[0].0, "backup");
    let input = NewSubtask {
        title: "t".into(),
        description: "d".into(),
        requires: vec![],
        integration: false,
    };
    assert!(
        f.tasks
            .create_subtask(&who("lead"), &task.id, &input)
            .await
            .is_err()
    );
    f.tasks
        .create_subtask(&who("backup"), &task.id, &input)
        .await
        .unwrap();
    // Nobody: the task waits.
    f.live
        .apply(CardChange::Updated(Box::new(card("backup", false))));
    assert!(f.tasks.overview().unwrap()["tasks"][0]["coordinator"].is_null());
}

#[tokio::test]
async fn coordinators_are_members_and_differ() {
    let f = Fixture::new().await;
    let set = |c: &str, s: Option<&str>| Coordinators {
        coordinator: Some(AgentId::parse(c).unwrap()),
        substitute: s.map(|s| AgentId::parse(s).unwrap()),
    };
    for bad in [set("outsider", None), set("lead", Some("lead"))] {
        assert!(
            f.tasks
                .set_coordinators("admin", "ns:payments", &bad)
                .await
                .is_err()
        );
    }
    assert!(
        f.tasks
            .set_coordinators("admin", "ns:nope", &set("lead", None))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn owners_who_leave_give_their_subtask_back_and_deleted_groups_cancel_tasks() {
    let mut f = Fixture::new().await;
    let task = f.task().await;
    let sub = f.subtask(&task, &[]).await;
    f.tasks.assign(&who("lead"), &sub, "web").await.unwrap();
    f.told();
    let group = GroupName::parse("payments").unwrap();
    f.world
        .store
        .remove_group_member(&ns(), &group, &AgentId::parse("web").unwrap())
        .unwrap();
    f.tasks.reconcile().await.unwrap();
    let stored = f.world.store.task(&task.id).unwrap().unwrap();
    assert_eq!(stored.subtasks[0].state, SubtaskState::Pending);
    let told = f.told();
    assert_eq!((told[0].0.as_str(), told[0].1), ("lead", true));

    f.tasks.assign(&who("lead"), &sub, "api").await.unwrap();
    f.told();
    f.world.store.delete_group(&ns(), &group).unwrap();
    f.tasks.reconcile().await.unwrap();
    let stored = f.world.store.task(&task.id).unwrap().unwrap();
    assert_eq!(stored.state, TaskState::Cancelled);
    assert_eq!(f.told()[0].0, "api");
}

#[tokio::test]
async fn the_operator_pauses_reopens_and_cancels() {
    let mut f = Fixture::new().await;
    let task = f.task().await;
    let sub = f.subtask(&task, &[]).await;
    f.tasks.assign(&who("lead"), &sub, "web").await.unwrap();
    f.told();
    f.tasks
        .act("admin", &task.id, OperatorAction::Pause, "")
        .await
        .unwrap();
    assert!(f.tasks.assign(&who("lead"), &sub, "api").await.is_err());
    let told = f.told();
    assert!(
        told.iter()
            .any(|(to, c, line)| to == "lead" && *c && line.contains("paused"))
    );
    assert!(
        told.iter().any(|(to, c, line)| to == "web"
            && !*c
            && line.contains(&format!("stop working on subtask {sub}"))),
        "{told:?}"
    );
    assert!(
        f.tasks
            .complete(&who("web"), &sub, "done", None, None)
            .await
            .is_err()
    );
    f.tasks
        .act("admin", &task.id, OperatorAction::Resume, "")
        .await
        .unwrap();
    assert!(
        f.told()
            .iter()
            .any(|(to, _, line)| to == "web" && line.contains("go on with subtask"))
    );
    f.tasks
        .act("admin", &task.id, OperatorAction::Cancel, "not now")
        .await
        .unwrap();
    let told = f.told();
    assert!(
        told.iter()
            .any(|(to, _, line)| to == "web" && line.contains("cancelled"))
    );
    assert!(told.iter().any(|(to, c, _)| to == "lead" && *c));
}

const BASE: &str = "1111111111111111111111111111111111111111";
const HEAD: &str = "2222222222222222222222222222222222222222";

fn workspace(task: &Task, path: &str) -> task::WorkspaceInput {
    task::WorkspaceInput {
        path: path.into(),
        branch: format!("koine/{}/refunds", task.id),
        base: BASE.into(),
        head: HEAD.into(),
    }
}

impl Fixture {
    /// An attachment `from` sent to `group` (or to `to`), expiring in a week.
    fn attachment(&self, from: &str, group: Option<&str>, to: Option<&str>) -> String {
        use crate::domain::attachment::StoredAttachment;
        let key = koine_protocol::AttachmentKey::new(
            ns(),
            AgentId::parse(from).unwrap(),
            koine_protocol::MessageId::parse(format!("m{}", rand_suffix())).unwrap(),
            koine_protocol::FileName::parse("work.bundle").unwrap(),
        );
        let now = self.world.clock.now();
        self.world
            .store
            .insert_attachment(&StoredAttachment {
                key: key.clone(),
                recipient: to.map(|t| AgentId::parse(t).unwrap()),
                group: group.map(|g| GroupName::parse(g).unwrap()),
                size: 42,
                sha256: koine_protocol::Sha256::parse("cd".repeat(32)).unwrap(),
                created_at: now,
                expires_at: now + chrono::Duration::days(7),
            })
            .unwrap();
        key.to_string()
    }

    fn bundle_input(&self, task: &Task, key: String) -> task::BundleInput {
        task::BundleInput {
            key,
            branch: format!("koine/{}/refunds", task.id),
            base: BASE.into(),
            head: HEAD.into(),
        }
    }
}

fn rand_suffix() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    N.fetch_add(1, Ordering::Relaxed).to_string()
}

#[tokio::test]
async fn each_worktree_belongs_to_one_subtask_and_one_agent() {
    let mut f = Fixture::new().await;
    let mut api_card = card("api", true);
    api_card.host = "laptop".into();
    api_card.cwd = "/work/api".into();
    f.live.apply(CardChange::Updated(Box::new(api_card)));
    for id in ["web", "backup"] {
        let mut c = card(id, true);
        c.host = "laptop".into();
        f.live.apply(CardChange::Updated(Box::new(c)));
    }
    let task = f.task().await;
    let a = f.subtask(&task, &[]).await;
    let b = f.subtask(&task, &[]).await;
    f.tasks.assign(&who("lead"), &a, "web").await.unwrap();
    f.tasks.assign(&who("lead"), &b, "backup").await.unwrap();
    f.told();
    let mine = workspace(&task, "/work/web-refunds");
    f.tasks
        .progress(&who("web"), &a, "started", Some(&mine))
        .await
        .unwrap();
    // Not the same worktree for another subtask, nor another agent's.
    for path in ["/work/web-refunds", "/work/api/"] {
        let r = f
            .tasks
            .progress(&who("backup"), &b, "here", Some(&workspace(&task, path)))
            .await;
        assert!(
            matches!(r, Err(TasksError::Task(TaskError::Conflict(_)))),
            "{path}"
        );
    }
    let wrong = task::WorkspaceInput {
        branch: "main".into(),
        ..workspace(&task, "/work/backup")
    };
    assert!(
        f.tasks
            .progress(&who("backup"), &b, "here", Some(&wrong))
            .await
            .is_err()
    );
    let v = f.tasks.subtask_for(&who("backup"), &a).unwrap();
    assert_eq!(v["work"]["workspace"]["host"], "laptop");
    assert_eq!(v["work"]["workspace"]["path"], "/work/web-refunds");
}

#[tokio::test]
async fn a_hand_off_carries_a_bundle_koined_has_on_record() {
    let mut f = Fixture::new().await;
    let task = f.task().await;
    let sub = f.subtask(&task, &[]).await;
    f.tasks.assign(&who("lead"), &sub, "web").await.unwrap();
    f.told();
    // Someone else's file, a direct one, or a made-up key: refused.
    for key in [
        f.attachment("api", Some("payments"), None),
        f.attachment("web", None, Some("lead")),
        "ns/web/nothing/work.bundle".to_owned(),
    ] {
        let r = f
            .tasks
            .hand_off(
                &who("web"),
                &sub,
                "over to you",
                Some(&f.bundle_input(&task, key.clone())),
            )
            .await;
        assert!(r.is_err(), "{key}");
    }
    let key = f.attachment("web", Some("payments"), None);
    f.tasks
        .hand_off(
            &who("web"),
            &sub,
            "over to you",
            Some(&f.bundle_input(&task, key.clone())),
        )
        .await
        .unwrap();
    let told = f.told();
    assert!(
        told.iter()
            .any(|(to, c, l)| to == "lead" && *c && l.contains("handed back")),
        "{told:?}"
    );
    let v = f.tasks.subtask_for(&who("api"), &sub).unwrap();
    assert_eq!(v["state"], "pending");
    assert_eq!(v["work"]["bundle"]["key"], key);
    // The digest is koined's, not the bridge's.
    assert_eq!(v["work"]["bundle"]["sha256"], "cd".repeat(32));
    assert_eq!(v["work"]["bundle"]["by"], "web");

    // While the task is open, the bundle does not expire.
    f.world.clock.advance(chrono::Duration::days(6));
    f.tasks.reconcile().await.unwrap();
    let k = koine_protocol::AttachmentKey::parse(&key).unwrap();
    let stored = f.world.store.attachment(&k).unwrap().unwrap();
    assert!(stored.expires_at > f.world.clock.now() + chrono::Duration::days(6));
}

#[tokio::test]
async fn only_the_integration_owner_learns_where_to_push() {
    let mut f = Fixture::new().await;
    let task = f
        .tasks
        .create(
            "admin",
            "ns:payments",
            &NewTask {
                title: "Refunds".into(),
                description: "Add refunds.".into(),
                repo: "git@example.com:shop.git".into(),
                base: "main".into(),
            },
        )
        .await
        .unwrap();
    f.tasks
        .set_capabilities("admin", "ns:web", &["push".to_owned()])
        .unwrap();
    let integration = f
        .tasks
        .create_subtask(
            &who("lead"),
            &task.id,
            &NewSubtask {
                title: "Integrate".into(),
                description: "Merge and push".into(),
                requires: vec![],
                integration: true,
            },
        )
        .await
        .unwrap();
    assert!(
        f.tasks
            .assign(&who("lead"), &integration, "api")
            .await
            .is_err(),
        "api cannot push"
    );
    f.tasks
        .assign(&who("lead"), &integration, "web")
        .await
        .unwrap();
    f.told();
    assert!(f.tasks.integration_for(&who("api"), &task.id).is_err());
    let v = f.tasks.integration_for(&who("web"), &task.id).unwrap();
    assert_eq!(v["repo"], "git@example.com:shop.git");
    assert_eq!(v["branch"], format!("koine/{}/integration", task.id));
    // A push is recorded only with an approval of the operator's, for that
    // exact push, and only once.
    let branch = format!("koine/{}/integration", task.id);
    let exact = push_summary(
        &task.id,
        "Refunds",
        HEAD,
        "git@example.com:shop.git",
        &branch,
    );
    let other_commit = "b".repeat(40);
    let cases = [
        // (tool, summary, approved, by)
        (
            PUSH_TOOL,
            push_summary(
                &task.id,
                "Refunds",
                &other_commit,
                "git@example.com:shop.git",
                &branch,
            ),
            true,
            "web",
        ),
        (
            PUSH_TOOL,
            push_summary(
                &task.id,
                "Refunds",
                HEAD,
                "git@example.com:evil.git",
                &branch,
            ),
            true,
            "web",
        ),
        (PUSH_TOOL, exact.clone(), false, "web"),
        (PUSH_TOOL, exact.clone(), true, "api"),
    ];
    for (tool, summary, approved, by) in cases {
        let id = approval(&f, by, tool, &summary, Some(approved));
        let r = f.tasks.pushed(&who("web"), &integration, HEAD, &id).await;
        assert!(
            matches!(r, Err(TasksError::Task(TaskError::Forbidden(_)))),
            "{tool} {by} {approved}: {r:?}"
        );
    }
    let pending = approval(&f, "web", PUSH_TOOL, &exact, None);
    assert!(
        f.tasks
            .pushed(&who("web"), &integration, HEAD, &pending)
            .await
            .is_err()
    );
    let good = approval(&f, "web", PUSH_TOOL, &exact, Some(true));
    f.tasks
        .pushed(&who("web"), &integration, HEAD, &good)
        .await
        .unwrap();
    let again = f.tasks.pushed(&who("web"), &integration, HEAD, &good).await;
    assert!(
        matches!(again, Err(TasksError::Task(TaskError::Forbidden(_)))),
        "used once: {again:?}"
    );
    // Last, as it turns approval management on: another tool's approval.
    let id = approval(&f, "web", "Bash", &exact, Some(true));
    let r = f.tasks.pushed(&who("web"), &integration, HEAD, &id).await;
    assert!(
        matches!(r, Err(TasksError::Task(TaskError::Forbidden(_)))),
        "{r:?}"
    );
}

/// A request by `by` stored in koined, and the operator's decision if any.
/// Returns its id.
fn approval(f: &Fixture, by: &str, tool: &str, summary: &str, approved: Option<bool>) -> String {
    use koine_protocol::approval::{
        ApprovalDecision, ApprovalMessage, ApprovalRequest, SignedApproval,
    };
    let id = koine_protocol::MessageId::parse(uuid::Uuid::new_v4().simple().to_string()).unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    let now = f.world.clock.now();
    let request = ApprovalRequest {
        id: id.clone(),
        agent: who(by),
        conversation: "koine-tasks".into(),
        tool: tool.into(),
        summary: summary.into(),
        truncated: false,
        cwd: "/srv/shop".into(),
        expires_at: now + chrono::Duration::minutes(5),
        detail: None,
        questions: Vec::new(),
        asked_at: None,
        ring_at: None,
    };
    let audit = |action| crate::domain::audit::AuditEvent {
        at: now,
        action,
        subject: id.to_string(),
        actor: by.into(),
    };
    if tool != PUSH_TOOL {
        // Other tools reach the operator only while managed.
        f.world
            .store
            .set_approval_management(
                &who(by),
                None,
                true,
                &audit(AuditAction::ToolApprovalRequested),
            )
            .unwrap();
    }
    assert!(
        f.world
            .store
            .begin_approval(&request, &audit(AuditAction::ToolApprovalRequested))
            .unwrap(),
        "{tool}: kept"
    );
    if let Some(approved) = approved {
        let signed = SignedApproval::new(
            ApprovalMessage::Decision(ApprovalDecision {
                id: id.clone(),
                agent: who(by),
                approved,
                reason: None,
                answers: Default::default(),
            }),
            &key,
        );
        f.world
            .store
            .decide_approval(&id, &signed, &audit(AuditAction::ToolApproved))
            .unwrap();
    }
    id.to_string()
}

struct FixedAccounts(std::collections::HashMap<AgentIdentity, String>);

impl Accounts for FixedAccounts {
    fn accounts(&self) -> std::collections::HashMap<AgentIdentity, String> {
        self.0.clone()
    }
}

#[tokio::test]
async fn the_coordinator_sees_which_members_share_an_account() {
    let f = Fixture::new().await;
    let accounts = [("lead", "k1"), ("web", "k2"), ("api", "k2")]
        .into_iter()
        .map(|(a, k)| (who(a), k.to_owned()))
        .collect();
    let (tx, _rx) = mpsc::unbounded_channel();
    let tasks = Tasks::new(
        f.world.store.clone(),
        f.world.store.clone(),
        f.world.clock.clone(),
        f.live.clone(),
        TaskLimits::default(),
        tx,
    )
    .with_accounts(Arc::new(FixedAccounts(accounts)));
    let task = f.task().await;
    let v = tasks.get_for(&who("lead"), &task.id).unwrap();
    let account = |id: &str| {
        v["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == id)
            .unwrap()["account"]
            .clone()
    };
    assert_eq!(account("web"), account("api"));
    assert_ne!(account("web"), account("lead"));
    assert!(account("web").as_str().unwrap().starts_with("account "));
    assert_eq!(account("backup"), Value::Null);
    assert!(!v.to_string().contains("k2"), "never the key itself");
}

#[test]
fn account_names_depend_on_the_task() {
    let accounts = ["k1".to_owned(), "k2".to_owned(), "k3".to_owned()];
    let names = |task| work::account_aliases(task, accounts.iter());
    let mut seen = std::collections::BTreeSet::new();
    for t in ["tk-1", "tk-2", "tk-3", "tk-4", "tk-5", "tk-6"] {
        seen.insert(names(t)["k1"].clone());
    }
    assert!(seen.len() > 1, "{seen:?}");
    assert_eq!(names("tk-1").len(), 3);
}

// ----- quota -----

/// `id`'s card: connected, with `remaining` of its shortest window, and
/// paused for quota until `until` when given.
fn quota_card(
    id: &str,
    remaining: f64,
    paused_until: Option<chrono::DateTime<chrono::Utc>>,
) -> AgentCard {
    use koine_protocol::{AgentKind, AgentQuota, QuotaPause, QuotaWindow};
    let mut c = card(id, true);
    c.quota = Some(AgentQuota {
        source: AgentKind::Codex,
        plan: None,
        measured_at: chrono::DateTime::UNIX_EPOCH,
        windows: vec![
            QuotaWindow {
                id: "5h".into(),
                label: None,
                remaining,
                resets_at: None,
                window_secs: Some(18_000),
                disabled: false,
                other_model: false,
            },
            QuotaWindow {
                id: "7d".into(),
                label: None,
                remaining: 1.0 - remaining,
                resets_at: None,
                window_secs: Some(604_800),
                disabled: false,
                other_model: false,
            },
        ],
        account: None,
    });
    c.quota_pause = paused_until.map(|until| QuotaPause {
        since: chrono::DateTime::UNIX_EPOCH,
        until: Some(until),
        windows: vec!["5h".into()],
    });
    c
}

impl Fixture {
    fn set_card(&self, card: AgentCard) {
        self.live.apply(CardChange::Updated(Box::new(card)));
    }

    /// The same tasks, told which members share an account.
    fn with_accounts(&mut self, accounts: &[(&str, &str)]) {
        let (tx, notices) = mpsc::unbounded_channel();
        let accounts = accounts
            .iter()
            .map(|(a, k)| (who(a), (*k).to_owned()))
            .collect();
        self.tasks = Tasks::new(
            self.world.store.clone(),
            self.world.store.clone(),
            self.world.clock.clone(),
            self.live.clone(),
            TaskLimits::default(),
            tx,
        )
        .with_accounts(Arc::new(FixedAccounts(accounts)));
        self.notices = notices;
    }

    async fn member(&self, id: &str) {
        self.world.agent("ns", id).await;
        self.world
            .store
            .add_group_member(
                &ns(),
                &GroupName::parse("payments").unwrap(),
                &AgentId::parse(id).unwrap(),
            )
            .unwrap();
        self.set_card(card(id, true));
    }

    fn sub(&self, id: &str) -> Value {
        self.tasks.subtask_for(&who("lead"), id).unwrap()
    }
}

#[tokio::test]
async fn a_member_out_of_quota_pauses_its_subtask_and_the_coordinator_decides() {
    use crate::app::tasks::quota::PausedWork;
    let mut f = Fixture::new().await;
    let task = f.task().await;
    let sub = f.subtask(&task, &[]).await;
    f.tasks.assign(&who("lead"), &sub, "web").await.unwrap();
    f.tasks.quota_check().await.unwrap();
    f.told();
    let until = f.world.clock.now() + chrono::Duration::hours(2);

    f.set_card(quota_card("web", 0.0, Some(until)));
    f.tasks.quota_check().await.unwrap();
    let s = f.sub(&sub);
    assert_eq!(s["state"], "paused", "{s}");
    assert_eq!(s["pause"]["reason"], "quota", "{s}");
    let told = f.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!((told[0].0.as_str(), told[0].1), ("lead", true));
    assert!(
        told[0].2.contains(&sub) && told[0].2.contains("out of quota"),
        "{told:?}"
    );
    // The quota wake names the subtask that waits for web.
    assert_eq!(f.tasks.paused_subtask(&who("web")), Some(sub.clone()));
    // Nothing more on the next pass.
    f.tasks.quota_check().await.unwrap();
    assert!(f.told().is_empty());
    // Still web's: report_progress and hand_off_subtask work while paused.
    f.tasks
        .progress(&who("web"), &sub, "stopped at the tests", None)
        .await
        .unwrap();

    // Back with quota and still its owner: it goes on.
    f.set_card(quota_card("web", 0.8, None));
    f.tasks.quota_check().await.unwrap();
    let s = f.sub(&sub);
    assert_eq!(s["state"], "in_progress", "{s}");
    assert_eq!(s["pause"], Value::Null);
    let told = f.told();
    assert!(
        told.iter()
            .any(|(to, _, l)| to == "web" && l.contains("goes on with you")),
        "{told:?}"
    );
    assert!(
        told.iter()
            .any(|(to, c, l)| to == "lead" && *c && l.contains("back in progress")),
        "{told:?}"
    );
    assert_eq!(f.tasks.paused_subtask(&who("web")), None);

    // Paused again, the coordinator gives it to api: web gets it no more.
    f.set_card(quota_card("web", 0.0, Some(until)));
    f.tasks.quota_check().await.unwrap();
    f.tasks.assign(&who("lead"), &sub, "api").await.unwrap();
    let s = f.sub(&sub);
    assert_eq!(
        (s["state"].as_str(), s["owner"].as_str()),
        (Some("in_progress"), Some("api"))
    );
    f.set_card(quota_card("web", 0.8, None));
    f.tasks.quota_check().await.unwrap();
    assert_eq!(f.sub(&sub)["owner"], "api");
}

#[tokio::test]
async fn the_substitute_is_woken_when_the_coordinator_runs_out_of_quota() {
    let mut f = Fixture::new().await;
    let _task = f.task().await;
    f.tasks.quota_check().await.unwrap();
    f.told();
    let out = |f: &Fixture| {
        quota_card(
            "lead",
            0.0,
            Some(f.world.clock.now() + chrono::Duration::hours(1)),
        )
    };
    // Just after koined starts, cards are still arriving: nobody is woken.
    f.set_card(out(&f));
    f.tasks.quota_check().await.unwrap();
    assert!(f.told().is_empty());
    f.world.clock.advance(chrono::Duration::minutes(3));
    f.set_card(quota_card("lead", 0.8, None));
    f.tasks.quota_check().await.unwrap();
    let told = f.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].0, "lead", "back: {told:?}");
    f.set_card(out(&f));
    f.tasks.quota_check().await.unwrap();
    let told = f.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!((told[0].0.as_str(), told[0].1), ("backup", true));
    assert!(
        told[0]
            .2
            .contains("You coordinate the tasks of group `payments` now")
    );
    // Both out: nobody coordinates until the first reset.
    let first = f.world.clock.now() + chrono::Duration::minutes(30);
    f.set_card(quota_card("backup", 0.0, Some(first)));
    f.tasks.quota_check().await.unwrap();
    let overview = f.tasks.overview().unwrap();
    let group = &overview["coordinators"][0];
    assert_eq!(group["current"], Value::Null, "{overview}");
    assert_eq!(group["none_until"], json!(first), "{overview}");
}

#[tokio::test]
async fn without_a_coordinator_koined_gives_paused_work_by_fixed_rules() {
    let mut f = Fixture::new().await;
    f.member("docs").await;
    f.member("ops").await;
    // web and api share an account; docs and ops each have their own.
    f.with_accounts(&[("web", "k1"), ("api", "k1"), ("docs", "k2"), ("ops", "k3")]);
    let task = f.task().await;
    let sub = f.subtask(&task, &[]).await;
    f.tasks.assign(&who("lead"), &sub, "web").await.unwrap();
    let later = f.world.clock.now() + chrono::Duration::hours(3);
    f.set_card(quota_card("api", 0.9, None));
    f.set_card(quota_card("docs", 0.2, None));
    f.set_card(quota_card("ops", 0.6, None));
    f.tasks.quota_check().await.unwrap();
    f.told();

    // Coordinator, substitute and owner out of quota at once.
    for id in ["lead", "backup", "web"] {
        f.set_card(quota_card(id, 0.0, Some(later)));
    }
    f.tasks.quota_check().await.unwrap();
    // api has the most quota but shares web's account: ops, not docs.
    let s = f.sub(&sub);
    assert_eq!(
        (s["state"].as_str(), s["owner"].as_str()),
        (Some("in_progress"), Some("ops")),
        "{s}"
    );
    let told = f.told();
    assert!(
        told.iter()
            .any(|(to, _, l)| to == "ops" && l.contains(&format!("You were given subtask {sub}"))),
        "{told:?}"
    );
    assert!(
        told.iter()
            .any(|(to, _, l)| to == "web" && l.contains("given to someone else")),
        "{told:?}"
    );
    assert!(
        !told.iter().any(|(to, ..)| to == "lead" || to == "backup"),
        "{told:?}"
    );

    // ops runs out too, and nobody else can take it: it waits.
    f.set_card(card("api", false));
    f.set_card(card("docs", false));
    f.set_card(quota_card("ops", 0.0, Some(later)));
    f.tasks.quota_check().await.unwrap();
    let s = f.sub(&sub);
    assert_eq!(s["state"], "paused", "{s}");
    assert_eq!(s["pause"]["reason"], "no_one_available", "{s}");
    assert_eq!(s["owner"], "ops");
    // Its owner's quota comes back first: it goes on with it.
    f.set_card(quota_card("ops", 0.7, None));
    f.tasks.quota_check().await.unwrap();
    let s = f.sub(&sub);
    assert_eq!(
        (s["state"].as_str(), s["owner"].as_str()),
        (Some("in_progress"), Some("ops")),
        "{s}"
    );
}

#[tokio::test]
async fn paused_work_respects_the_reassignment_limit_notes_and_membership() {
    let mut f = Fixture::new().await;
    let task = f.task().await;
    let sub = f.subtask(&task, &[]).await;
    f.tasks.assign(&who("lead"), &sub, "web").await.unwrap();
    // Ten changes of owner use the hour's reassignments; it ends with web.
    for to in ["api", "web"].repeat(5) {
        f.tasks.assign(&who("lead"), &sub, to).await.unwrap();
    }
    f.tasks.quota_check().await.unwrap();
    let later = f.world.clock.now() + chrono::Duration::hours(3);
    for id in ["lead", "backup", "web"] {
        f.set_card(quota_card(id, 0.0, Some(later)));
    }
    f.tasks.quota_check().await.unwrap();
    // api could take it, but the task has no reassignment left: it waits,
    // and says why.
    let s = f.sub(&sub);
    assert_eq!(s["owner"], "web", "{s}");
    assert_eq!(s["pause"]["reason"], "reassignment_limit", "{s}");
    f.told();

    // koined's notes (assignments, pauses) leave the owner its own 50.
    for n in 0..task::MAX_NOTES {
        f.tasks
            .progress(&who("web"), &sub, &format!("note {n}"), None)
            .await
            .unwrap();
    }
    assert!(
        f.tasks
            .progress(&who("web"), &sub, "one more", None)
            .await
            .is_err()
    );

    // web leaves the group while paused: its quota coming back does not
    // hand the subtask back; reconcile frees it.
    f.world
        .store
        .remove_group_member(
            &ns(),
            &GroupName::parse("payments").unwrap(),
            &AgentId::parse("web").unwrap(),
        )
        .unwrap();
    f.set_card(quota_card("web", 0.9, None));
    f.tasks.quota_check().await.unwrap();
    assert_eq!(f.sub(&sub)["state"], "paused");
    assert!(!f.told().iter().any(|(to, ..)| to == "web"));
    f.tasks.reconcile().await.unwrap();
    let s = f.sub(&sub);
    assert_eq!(
        (s["state"].as_str(), s["owner"].as_str()),
        (Some("pending"), None),
        "{s}"
    );
}

impl Fixture {
    /// The notes of subtask `id`, as text.
    fn notes(&self, id: &str) -> Vec<String> {
        self.sub(id)["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["text"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Lets the minutes pass and runs the quota pass.
    async fn pass_after(&self, minutes: i64) {
        self.world.clock.advance(chrono::Duration::minutes(minutes));
        self.tasks.quota_check().await.unwrap();
    }
}

#[tokio::test]
async fn without_a_coordinator_for_a_while_koined_gives_pending_work_by_fixed_rules() {
    let mut f = Fixture::new().await;
    f.member("docs").await;
    let task = f.task().await;
    let subs = [
        f.subtask(&task, &[]).await,
        f.subtask(&task, &[]).await,
        f.subtask(&task, &[]).await,
    ];
    let needs_e2e = f.subtask(&task, &["e2e"]).await;
    f.set_card(quota_card("api", 0.9, None));
    f.set_card(quota_card("docs", 0.6, None));
    f.set_card(card("web", false));
    let pending = |f: &Fixture, id: &str| f.sub(id)["state"] == "pending";

    // With the coordinator there, koined leaves the pending work alone.
    f.pass_after(5).await;
    assert!(subs.iter().all(|s| pending(&f, s)));

    // Coordinator and substitute go: not at once, not under 2 minutes.
    f.set_card(card("lead", false));
    f.set_card(card("backup", false));
    f.pass_after(0).await;
    f.pass_after(1).await;
    assert!(subs.iter().all(|s| pending(&f, s)));
    f.told();

    // After 2 minutes: by number, the most quota first, one each.
    f.pass_after(1).await;
    let owners: Vec<Value> = subs.iter().map(|s| f.sub(s)["owner"].clone()).collect();
    assert_eq!(owners, [json!("api"), json!("docs"), Value::Null]);
    assert!(pending(&f, &subs[2]) && pending(&f, &needs_e2e));
    assert!(
        f.notes(&subs[0]).contains(
            &"assigned to api by koined's fixed rules: no coordinator was available".into()
        ),
        "{:?}",
        f.notes(&subs[0])
    );
    // Nobody could take the others: no note, nothing told about them.
    assert!(f.notes(&subs[2]).is_empty() && f.notes(&needs_e2e).is_empty());
    let told = f.told();
    for (to, sub) in [("api", &subs[0]), ("docs", &subs[1])] {
        assert!(
            told.iter()
                .any(|(t, _, l)| t == to && l.contains(&format!("You were given subtask {sub}"))),
            "{told:?}"
        );
    }
    assert_eq!(told.len(), 2, "{told:?}");
    let by_koined = f
        .world
        .store
        .recent_events(50)
        .unwrap()
        .into_iter()
        .filter(|e| e.action == AuditAction::SubtaskAssigned && e.actor == "koined")
        .count();
    assert_eq!(by_koined, 2);

    // The coordinator comes back with web free: it decides, koined waits.
    f.set_card(card("lead", true));
    f.set_card(card("web", true));
    f.pass_after(10).await;
    assert!(pending(&f, &subs[2]));
    // It leaves again: the 2 minutes start over.
    f.set_card(card("lead", false));
    f.pass_after(0).await;
    f.pass_after(1).await;
    assert!(pending(&f, &subs[2]));
    f.pass_after(1).await;
    assert_eq!(f.sub(&subs[2])["owner"], "web");
}

#[tokio::test]
async fn after_a_restart_koined_waits_the_whole_absence_before_giving_pending_work() {
    let mut f = Fixture::new().await;
    let task = f.task().await;
    let sub = f.subtask(&task, &[]).await;
    f.set_card(card("lead", false));
    f.set_card(card("backup", false));
    // Absence counts from the first pass koined saw: a restart (cards still
    // arriving) starts it over.
    f.pass_after(0).await;
    f.pass_after(1).await;
    assert_eq!(f.sub(&sub)["state"], "pending");
    f.pass_after(1).await;
    assert_eq!(f.sub(&sub)["state"], "in_progress");
    assert!(f.told().iter().any(|(_, coordinator, _)| !coordinator));
}

#[tokio::test]
async fn pending_work_handed_back_is_given_even_with_the_reassignments_used() {
    let f = Fixture::new().await;
    let task = f.task().await;
    let sub = f.subtask(&task, &[]).await;
    f.tasks.assign(&who("lead"), &sub, "web").await.unwrap();
    for to in ["api", "web"].repeat(5) {
        f.tasks.assign(&who("lead"), &sub, to).await.unwrap();
    }
    f.tasks
        .hand_off(&who("web"), &sub, "over to you", None)
        .await
        .unwrap();
    assert_eq!(f.sub(&sub)["state"], "pending");
    // A task the operator paused keeps its pending work.
    let other = f.task().await;
    let held = f.subtask(&other, &[]).await;
    f.tasks
        .act("admin", &other.id, OperatorAction::Pause, "later")
        .await
        .unwrap();
    f.set_card(card("lead", false));
    f.set_card(card("backup", false));
    f.pass_after(3).await;
    f.pass_after(2).await;
    // Nobody has it: giving it is an assignment, not a reassignment.
    let s = f.sub(&sub);
    assert_eq!(s["state"], "in_progress", "{s}");
    assert_eq!(f.sub(&held)["state"], "pending");
}

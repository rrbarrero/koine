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
        .progress(&who("web"), &sub, "half way")
        .await
        .unwrap();
    f.tasks
        .complete(&who("web"), &sub, "done, tests pass")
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
    assert!(f.tasks.complete(&who("web"), &sub, "done").await.is_err());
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

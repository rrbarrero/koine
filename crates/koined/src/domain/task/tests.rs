use super::*;

fn id(s: &str) -> AgentId {
    AgentId::parse(s).unwrap()
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

fn task() -> Task {
    Task::new(
        "tk-0a1b2c3d".into(),
        Namespace::parse("ns").unwrap(),
        GroupName::parse("payments").unwrap(),
        &NewTask {
            title: " Add refunds ".into(),
            description: "Refunds through the API.".into(),
            repo: "https://example.com/shop.git".into(),
            base: "main".into(),
        },
        "admin",
        now(),
    )
    .unwrap()
}

fn able(agent: &str) -> Candidate {
    Candidate {
        id: Some(id(agent)),
        member: true,
        online: true,
        paused: false,
        capabilities: vec!["push".into()],
        active: None,
    }
}

fn sub(t: &mut Task, requires: &[&str]) -> u32 {
    t.add_subtask(
        &id("lead"),
        &NewSubtask {
            title: "Endpoint".into(),
            description: "POST /refunds".into(),
            requires: requires.iter().map(|s| (*s).to_owned()).collect(),
        },
        &TaskLimits::default(),
        now(),
    )
    .unwrap()
}

#[test]
fn a_task_is_checked_and_trimmed() {
    let t = task();
    assert_eq!(t.title, "Add refunds");
    assert_eq!(t.state, TaskState::Open);
    for (title, base) in [
        ("", "main"),
        ("a\nb", "main"),
        ("ok", "-x"),
        ("ok", "a b"),
        ("ok", "a..b"),
    ] {
        let input = NewTask {
            title: title.into(),
            base: base.into(),
            ..NewTask::default()
        };
        assert!(
            Task::new(
                "tk-1".into(),
                t.namespace.clone(),
                t.group.clone(),
                &input,
                "a",
                now()
            )
            .is_err(),
            "{title:?} {base:?}"
        );
    }
    assert_eq!(branch("koine/tk-1/2").unwrap(), "koine/tk-1/2");
    assert!(text("x", "a\u{7}b", 10).is_err());
}

#[test]
fn subtasks_are_numbered_and_limited() {
    let mut t = task();
    assert_eq!(sub(&mut t, &[]), 1);
    assert_eq!(sub(&mut t, &["push"]), 2);
    assert_eq!(t.subtask_id(2), "tk-0a1b2c3d-2");
    assert_eq!(
        split_subtask_id("tk-0a1b2c3d-2").unwrap(),
        ("tk-0a1b2c3d", 2)
    );
    assert!(split_subtask_id("x-2").is_err());
    let limits = TaskLimits {
        subtasks_per_task: 2,
        ..TaskLimits::default()
    };
    let more = NewSubtask {
        title: "t".into(),
        description: "d".into(),
        requires: vec![],
    };
    assert!(matches!(
        t.add_subtask(&id("lead"), &more, &limits, now()),
        Err(TaskError::Conflict(_))
    ));
    let unknown = NewSubtask {
        requires: vec!["root".into()],
        ..more
    };
    assert!(matches!(
        t.add_subtask(&id("lead"), &unknown, &TaskLimits::default(), now()),
        Err(TaskError::Invalid(_))
    ));
}

#[test]
fn only_an_able_member_gets_a_subtask() {
    let mut t = task();
    let n = sub(&mut t, &["push", "e2e"]);
    let limits = TaskLimits::default();
    let mut c = able("web");
    let refused =
        |t: &mut Task, c: &Candidate| t.assign(n, &id("web"), c, &limits, now()).unwrap_err();
    assert!(matches!(refused(&mut t, &c), TaskError::Conflict(m) if m.contains("e2e")));
    c.capabilities.push("e2e".into());
    for change in [
        |c: &mut Candidate| c.member = false,
        |c: &mut Candidate| c.online = false,
        |c: &mut Candidate| c.paused = true,
        |c: &mut Candidate| c.active = Some("tk-other-1".into()),
    ] {
        let mut d = c.clone();
        change(&mut d);
        assert!(matches!(refused(&mut t, &d), TaskError::Conflict(_)));
    }
    assert_eq!(t.assign(n, &id("web"), &c, &limits, now()).unwrap(), None);
    let s = t.subtask(n).unwrap();
    assert_eq!(
        (s.state, s.owner.clone()),
        (SubtaskState::InProgress, Some(id("web")))
    );
    assert_eq!(t.active_of(&id("web")).unwrap().number, n);
}

#[test]
fn reassignments_per_hour_are_limited() {
    let mut t = task();
    let n = sub(&mut t, &[]);
    let limits = TaskLimits {
        reassignments_per_hour: 2,
        ..TaskLimits::default()
    };
    t.assign(n, &id("a"), &able("a"), &limits, now()).unwrap();
    t.assign(n, &id("b"), &able("b"), &limits, now()).unwrap();
    assert_eq!(
        t.assign(n, &id("c"), &able("c"), &limits, now()).unwrap(),
        Some(id("b"))
    );
    assert!(matches!(
        t.assign(n, &id("d"), &able("d"), &limits, now()),
        Err(TaskError::Conflict(m)) if m.contains("reassignments")
    ));
    let later = now() + REASSIGN_WINDOW;
    t.assign(n, &id("d"), &able("d"), &limits, later).unwrap();
}

#[test]
fn only_the_owner_reports_and_finishes() {
    let mut t = task();
    let n = sub(&mut t, &[]);
    let limits = TaskLimits::default();
    assert!(matches!(
        t.progress(n, &id("web"), "half", now()),
        Err(TaskError::Forbidden(_))
    ));
    t.assign(n, &id("web"), &able("web"), &limits, now())
        .unwrap();
    assert!(matches!(
        t.progress(n, &id("web"), "  ", now()),
        Err(TaskError::Invalid(_))
    ));
    t.progress(n, &id("web"), "half", now()).unwrap();
    assert!(matches!(
        t.progress(n, &id("api"), "mine", now()),
        Err(TaskError::Forbidden(_))
    ));
    assert!(
        t.complete(n, &id("web"), "done, tests pass", now())
            .unwrap()
    );
    let s = t.subtask(n).unwrap();
    assert_eq!(s.state, SubtaskState::Done);
    assert_eq!(
        s.notes.iter().map(|n| n.kind).collect::<Vec<_>>(),
        [NoteKind::System, NoteKind::Progress, NoteKind::Done]
    );
    assert!(matches!(
        t.complete(n, &id("web"), "again", now()),
        Err(TaskError::Forbidden(_))
    ));
}

#[test]
fn review_needs_every_subtask_over_and_the_operator_closes_it() {
    let mut t = task();
    let a = sub(&mut t, &[]);
    let b = sub(&mut t, &[]);
    let limits = TaskLimits::default();
    t.assign(a, &id("web"), &able("web"), &limits, now())
        .unwrap();
    assert!(!t.complete(a, &id("web"), "ok", now()).unwrap());
    assert!(matches!(
        t.submit(&id("lead"), "all done", now()),
        Err(TaskError::Conflict(m)) if m.contains("-2")
    ));
    t.cancel_subtask(b, "lead", NoteKind::Coordinator, "not needed", now())
        .unwrap();
    t.submit(&id("lead"), "all done", now()).unwrap();
    assert_eq!(t.state, TaskState::Review);
    assert!(matches!(
        t.operator(OperatorAction::Reopen, "admin", "", now()),
        Err(TaskError::Invalid(_))
    ));
    t.operator(OperatorAction::Reopen, "admin", "tests are missing", now())
        .unwrap();
    assert_eq!(t.state, TaskState::Open);
    t.submit(&id("lead"), "tests added", now()).unwrap();
    t.operator(OperatorAction::Close, "admin", "", now())
        .unwrap();
    assert_eq!(t.state, TaskState::Closed);
    assert!(
        t.operator(OperatorAction::Cancel, "admin", "", now())
            .is_err()
    );
}

#[test]
fn a_paused_task_stops_the_coordinator_and_cancelling_stops_owners() {
    let mut t = task();
    let n = sub(&mut t, &[]);
    let limits = TaskLimits::default();
    t.assign(n, &id("web"), &able("web"), &limits, now())
        .unwrap();
    t.operator(OperatorAction::Pause, "admin", "", now())
        .unwrap();
    assert!(
        t.add_subtask(&id("lead"), &NewSubtask::default(), &limits, now())
            .is_err()
    );
    assert!(
        t.assign(n, &id("api"), &able("api"), &limits, now())
            .is_err()
    );
    // The owner still records where it stopped, but cannot finish.
    assert_eq!(t.working(), [(id("web"), t.subtask_id(n))]);
    t.progress(n, &id("web"), "stopping here", now()).unwrap();
    assert!(matches!(
        t.complete(n, &id("web"), "done", now()),
        Err(TaskError::Conflict(_))
    ));
    t.operator(OperatorAction::Resume, "admin", "", now())
        .unwrap();
    assert_eq!(
        t.operator(OperatorAction::Cancel, "admin", "no longer needed", now())
            .unwrap(),
        [id("web")]
    );
    assert_eq!(t.subtask(n).unwrap().state, SubtaskState::Cancelled);
    assert_eq!(t.notes.len(), 1);
}

#[test]
fn owners_who_left_the_group_give_their_subtask_back() {
    let mut t = task();
    let n = sub(&mut t, &[]);
    t.assign(n, &id("web"), &able("web"), &TaskLimits::default(), now())
        .unwrap();
    assert!(t.free_owners(|_| true, now()).is_empty());
    assert_eq!(t.free_owners(|a| a != &id("web"), now()), [n]);
    let s = t.subtask(n).unwrap();
    assert_eq!((s.state, s.owner.clone()), (SubtaskState::Pending, None));
}

#[test]
fn the_coordinator_or_else_the_substitute() {
    let c = Coordinators {
        coordinator: Some(id("lead")),
        substitute: Some(id("backup")),
    };
    assert_eq!(c.current(|_| true), Some(&id("lead")));
    assert_eq!(c.current(|a| a == &id("backup")), Some(&id("backup")));
    assert_eq!(c.current(|_| false), None);
    assert_eq!(Coordinators::default().current(|_| true), None);
}

#[test]
fn capabilities_are_known_and_sorted() {
    assert_eq!(
        capabilities(&["review".into(), "push".into(), "push".into()]).unwrap(),
        ["push", "review"]
    );
    assert!(capabilities(&["admin".into()]).is_err());
}

#[test]
fn a_task_survives_storage_as_json() {
    let mut t = task();
    sub(&mut t, &["push"]);
    let back: Task = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
    assert_eq!(back, t);
}

#[test]
fn the_subtask_limit_skips_cancelled_ones_and_restarts_on_reopening() {
    let limits = TaskLimits {
        subtasks_per_task: 2,
        ..TaskLimits::default()
    };
    let more = NewSubtask {
        title: "t".into(),
        description: "d".into(),
        requires: vec![],
    };
    let mut t = task();
    let a = t.add_subtask(&id("lead"), &more, &limits, now()).unwrap();
    let b = t.add_subtask(&id("lead"), &more, &limits, now()).unwrap();
    assert!(t.add_subtask(&id("lead"), &more, &limits, now()).is_err());
    // A cancelled subtask frees its place.
    t.cancel_subtask(b, "lead", NoteKind::Coordinator, "not needed", now())
        .unwrap();
    let c = t.add_subtask(&id("lead"), &more, &limits, now()).unwrap();
    for n in [a, c] {
        t.assign(n, &id("web"), &able("web"), &limits, now())
            .unwrap();
        t.complete(n, &id("web"), "done", now()).unwrap();
    }
    assert!(t.add_subtask(&id("lead"), &more, &limits, now()).is_err());
    // Reopened, the done subtasks stay as they were and a new round starts.
    t.submit(&id("lead"), "all done", now()).unwrap();
    let later = now() + chrono::Duration::minutes(5);
    t.operator(OperatorAction::Reopen, "admin", "missing tests", later)
        .unwrap();
    assert_eq!(t.subtask(a).unwrap().state, SubtaskState::Done);
    t.add_subtask(&id("lead"), &more, &limits, later).unwrap();
    t.add_subtask(&id("lead"), &more, &limits, later).unwrap();
    assert!(t.add_subtask(&id("lead"), &more, &limits, later).is_err());
    // Creating and cancelling in a loop meets the ceiling.
    let mut t = task();
    let mut made = 0;
    while let Ok(n) = t.add_subtask(&id("lead"), &more, &limits, now()) {
        t.cancel_subtask(n, "lead", NoteKind::Coordinator, "x", now())
            .unwrap();
        made += 1;
    }
    assert_eq!(made, 2 * TOTAL_SUBTASKS_FACTOR);
}

//! Opening at once the sessions of a group's agents that are not connected.

use koine_protocol::launch::{FEATURE_WAKE, LaunchCommand, LaunchedSession, LauncherInfo};
use koine_protocol::{AgentCard, AgentKind};

use super::*;

fn card(id: &str, host: &str, cwd: &str, connected: bool) -> AgentCard {
    let mut card = online("team", id);
    card.kind = AgentKind::Codex;
    card.host = host.into();
    card.cwd = cwd.into();
    card.online = connected;
    card
}

fn launcher(id: &str, host: &str, online: bool, info: LauncherInfo) -> AgentCard {
    let mut card = card(id, host, "/srv", online);
    card.kind = AgentKind::Other("launcher".into());
    card.launcher = Some(info);
    card
}

fn offers(clients: &[&str], projects: &[&str]) -> LauncherInfo {
    LauncherInfo {
        clients: clients.iter().map(ToString::to_string).collect(),
        projects: projects.iter().map(ToString::to_string).collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_groups_offline_agents_open_at_once_where_a_launcher_can() {
    let api = api();
    let s = login(&api).await;
    let ns = json!({"name": "team"});
    post(&api, &s, "/api/v1/admin/namespaces", ns).await;
    let group = json!({"namespace": "team", "name": "ops"});
    post(&api, &s, "/api/v1/admin/groups", group).await;
    let names = [
        "m-here", "m-ready", "m-two", "m-hand", "m-off", "m-client", "m-folder", "m-stuck",
        "m-new", "m-just",
    ];
    for name in names {
        api.world.agent("team", name).await;
        let member = format!("/api/v1/admin/groups/team:ops/members/{name}");
        put(&api, &s, &member, Value::Null).await;
    }
    let mut box_ = offers(&["codex"], &["/srv/a", "/srv/b", "/srv/c", "/srv/d"]);
    box_.sessions = vec![LaunchedSession {
        name: "koine-codex-c-1".into(),
        client: "codex".into(),
        project: "/srv/c".into(),
        started_at: chrono::DateTime::UNIX_EPOCH,
    }];
    box_.sessions.push(LaunchedSession {
        name: "koine-codex-d-1".into(),
        project: "/srv/d".into(),
        started_at: chrono::Utc::now(),
        ..box_.sessions[0].clone()
    });
    for c in [
        launcher("l-box", "box", true, box_),
        launcher("l-far", "far", false, offers(&["codex"], &["/srv/a"])),
        launcher("l-bare", "bare", true, offers(&["claude"], &["/srv/a"])),
        card("m-here", "box", "/srv/z", true),
        card("m-ready", "box", "/srv/a", false),
        card("m-two", "box", "/srv/b", false),
        card("m-hand", "laptop", "/srv/a", false),
        card("m-off", "far", "/srv/a", false),
        card("m-client", "bare", "/srv/a", false),
        card("m-folder", "box", "/srv/x", false),
        card("m-stuck", "box", "/srv/c", false),
        card("m-just", "box", "/srv/d", false),
    ] {
        api.live
            .apply(crate::app::live::CardChange::Updated(Box::new(c)));
    }

    let uri = "/api/v1/admin/groups/team:ops/sessions";
    let r = get(&api, &s, uri).await;
    assert_eq!((r.status, &r.body["members"]), (StatusCode::OK, &json!(10)));
    let states: std::collections::BTreeMap<&str, &str> = r.body["offline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| (o["agent"].as_str().unwrap(), o["state"].as_str().unwrap()))
        .collect();
    let expected = [
        ("team:m-ready", "ready"),
        ("team:m-two", "ready"),
        ("team:m-hand", "no_launcher"),
        ("team:m-off", "not_connected"),
        ("team:m-client", "no_client"),
        ("team:m-folder", "no_project"),
        ("team:m-stuck", "still_open"),
        ("team:m-just", "opening"),
        ("team:m-new", "unknown"),
    ];
    assert_eq!(states, expected.into());

    let all = json!({
        "agents": ["m-ready", "m-two", "m-hand", "m-here", "m-alien"],
        "first_message": "Read your role",
    });
    let r = call(&api.public, "POST", uri, PANEL_PEER, &s.read(), all.clone()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "CSRF is required");
    let asked = || -> Vec<LaunchCommand> {
        let sent = api.operator_bus.delivered.lock().unwrap();
        sent.iter().filter_map(|(_, e)| e.launch.clone()).collect()
    };
    assert!(asked().is_empty());
    let r = post(&api, &s, uri, all).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let who = |list: &Value| -> Vec<String> {
        let list = list.as_array().unwrap().iter();
        list.map(|o| o["agent"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(who(&r.body["opened"]), ["team:m-ready", "team:m-two"]);
    assert_eq!(
        who(&r.body["failed"]),
        ["team:m-hand", "team:m-here", "team:m-alien"]
    );
    let start = |project: &str| LaunchCommand::Start {
        client: "codex".into(),
        project: project.into(),
    };
    assert_eq!(asked(), [start("/srv/a"), start("/srv/b")]);

    // A disabled one is not opened.
    post(
        &api,
        &s,
        "/api/v1/admin/agents/team:m-ready/disable",
        Value::Null,
    )
    .await;
    let r = get(&api, &s, uri).await;
    let ready = r.body["offline"].as_array().unwrap().iter();
    let ready = ready.filter(|o| o["state"] == "ready").count();
    assert_eq!(ready, 1);
}

#[tokio::test]
async fn an_idle_opencode_is_woken_not_opened_again() {
    let api = api();
    let s = login(&api).await;
    let ns = json!({"name": "team"});
    post(&api, &s, "/api/v1/admin/namespaces", ns).await;
    let group = json!({"namespace": "team", "name": "ops"});
    post(&api, &s, "/api/v1/admin/groups", group).await;
    for name in ["m-idle", "m-old"] {
        api.world.agent("team", name).await;
        let member = format!("/api/v1/admin/groups/team:ops/members/{name}");
        put(&api, &s, &member, Value::Null).await;
    }
    let open = |wakes: bool| LauncherInfo {
        sessions: vec![LaunchedSession {
            name: "koine-opencode-a-1".into(),
            client: "opencode".into(),
            project: "/srv/a".into(),
            started_at: chrono::DateTime::UNIX_EPOCH,
        }],
        features: wakes.then(|| FEATURE_WAKE.to_owned()).into_iter().collect(),
        ..offers(&["opencode"], &["/srv/a"])
    };
    let idle = |id: &str, host: &str, connected| AgentCard {
        kind: AgentKind::Opencode,
        ..card(id, host, "/srv/a", connected)
    };
    let apply = |c| {
        api.live
            .apply(crate::app::live::CardChange::Updated(Box::new(c)));
    };
    apply(launcher("l-new", "new", true, open(true)));
    apply(launcher("l-old", "old", true, open(false)));
    apply(idle("m-idle", "new", false));
    apply(idle("m-old", "old", false));

    let uri = "/api/v1/admin/groups/team:ops/sessions";
    let r = get(&api, &s, uri).await;
    let states: Vec<_> = r.body["offline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| (o["agent"].as_str().unwrap(), o["state"].as_str().unwrap()))
        .collect();
    assert_eq!(
        states,
        [("team:m-idle", "asleep"), ("team:m-old", "still_open")]
    );

    let wake = |l: &str, s: &str| format!("/api/v1/admin/launchers/team:{l}/sessions/{s}/wake");
    let good = wake("l-new", "koine-opencode-a-1");
    let r = call(
        &api.public,
        "POST",
        &good,
        PANEL_PEER,
        &s.read(),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "CSRF is required");
    for bad in [
        wake("l-new", "koine-gone"),
        wake("l-old", "koine-opencode-a-1"),
    ] {
        let r = post(&api, &s, &bad, Value::Null).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}: {}", r.body);
    }
    let asked = || -> Vec<LaunchCommand> {
        let sent = api.operator_bus.delivered.lock().unwrap();
        sent.iter().filter_map(|(_, e)| e.launch.clone()).collect()
    };
    assert!(asked().is_empty());
    let r = post(&api, &s, &good, Value::Null).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let both = json!({ "agents": ["m-idle", "m-old"], "first_message": "Go on" });
    let r = post(&api, &s, uri, both).await;
    assert_eq!(r.body["opened"][0]["agent"], "team:m-idle", "{}", r.body);
    assert_eq!(r.body["failed"][0]["agent"], "team:m-old");
    let woken = LaunchCommand::Wake {
        session: "koine-opencode-a-1".into(),
    };
    assert_eq!(asked(), [woken.clone(), woken]);
}

#[tokio::test]
async fn a_first_message_goes_only_to_the_session_it_was_written_for() {
    let api = api();
    tokio::spawn(api.operator.clone().deliver_first_messages());
    tokio::task::yield_now().await;
    let key = koine_protocol::SigningKey::from_bytes(&[7; 32]);
    let mut box_ = launcher("l-box", "box", true, offers(&["codex"], &["/srv/a"]));
    box_.public_key = Some(key.public_key());
    let apply = |c| {
        api.live
            .apply(crate::app::live::CardChange::Updated(Box::new(c)));
    };
    apply(box_);
    let take = || -> Vec<koine_protocol::Envelope> {
        let mut sent = api.operator_bus.delivered.lock().unwrap();
        sent.drain(..).map(|(_, e)| e).collect()
    };
    // Straight to the use case: the panel limits how many it opens a minute.
    let ask = async |text: &str| {
        let command = LaunchCommand::Start {
            client: "codex".into(),
            project: "/srv/a".into(),
        };
        let asked = api
            .operator
            .launch("admin", "team:l-box", command, Some(text.into()));
        asked.await.unwrap();
        take().remove(0)
    };
    let answer = |asked: &koine_protocol::Envelope, text: &str, signed: bool| {
        let mut e = koine_protocol::Envelope {
            id: koine_protocol::MessageId::parse(format!("r-{}", asked.id)).unwrap(),
            from: asked.to.clone().unwrap(),
            to: Some(asked.from.clone()),
            in_reply_to: Some(asked.id.clone()),
            text: text.into(),
            launch: None,
            signature: None,
            ..asked.clone()
        };
        if signed {
            key.sign(&mut e);
        }
        let bytes = serde_json::to_vec(&e).unwrap();
        let inbox = "koine/v1/team/agents/operator/inbox";
        api.operator.receive(inbox, &bytes);
    };
    let connects = async || -> Vec<String> {
        apply(card("m-a", "box", "/srv/a", false));
        let mut agent = card("m-a", "box", "/srv/a", true);
        agent.since = api.world.clock.now();
        apply(agent);
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        take().into_iter().map(|e| e.text).collect()
    };

    // Refused: it does not wait for the next session.
    answer(&ask("refused").await, "Not done: it is open", true);
    answer(&ask("its own").await, "Opened codex", true);
    assert_eq!(connects().await, ["its own"]);
    assert!(connects().await.is_empty());

    // Asked twice: the one that opened keeps its own.
    answer(&ask("first").await, "Opened codex", true);
    answer(&ask("again").await, "Not done: it is open", true);
    assert_eq!(connects().await, ["first"]);
    assert!(connects().await.is_empty());

    // Its session ended before connecting, and another one opened.
    answer(&ask("ended").await, "Opened codex", true);
    answer(&ask("next").await, "Opened codex", true);
    assert_eq!(connects().await, ["next"]);
    assert!(connects().await.is_empty());

    // Nobody but the launcher takes one away.
    answer(&ask("kept").await, "Not done: it is open", false);
    assert_eq!(connects().await, ["kept"]);
}

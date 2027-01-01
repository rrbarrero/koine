//! Opening at once the sessions of a group's agents that are not connected.

use koine_protocol::launch::{LaunchCommand, LaunchedSession, LauncherInfo};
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
        "m-here", "m-ready", "m-two", "m-hand", "m-off", "m-client", "m-folder", "m-stuck", "m-new",
    ];
    for name in names {
        api.world.agent("team", name).await;
        let member = format!("/api/v1/admin/groups/team:ops/members/{name}");
        put(&api, &s, &member, Value::Null).await;
    }
    let mut box_ = offers(&["codex"], &["/srv/a", "/srv/b", "/srv/c"]);
    box_.sessions = vec![LaunchedSession {
        name: "koine-codex-c-1".into(),
        client: "codex".into(),
        project: "/srv/c".into(),
        started_at: chrono::DateTime::UNIX_EPOCH,
    }];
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
    ] {
        api.live
            .apply(crate::app::live::CardChange::Updated(Box::new(c)));
    }

    let uri = "/api/v1/admin/groups/team:ops/sessions";
    let r = get(&api, &s, uri).await;
    assert_eq!((r.status, &r.body["members"]), (StatusCode::OK, &json!(9)));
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

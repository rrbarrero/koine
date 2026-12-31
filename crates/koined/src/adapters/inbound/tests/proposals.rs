//! Proposals and roles over HTTP: what agents may ask, and that only the
//! operator decides.

use std::collections::HashMap;

use koine_protocol::Envelope;

use super::*;

mod norms;

const ADMIN: &str = "/api/v1/admin/proposals";

struct Bus {
    api: Api,
    s: Session,
    tokens: HashMap<&'static str, String>,
}

/// Agents `ann`, `bob` and `cid` of `team`, connected, and the group `ops`
/// with ann and bob.
async fn bus() -> Bus {
    let api = api();
    let s = login(&api).await;
    let ns = json!({"name": "team"});
    post(&api, &s, "/api/v1/admin/namespaces", ns).await;
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    let mut tokens = HashMap::new();
    for (n, id) in [(41, "m-ann"), (42, "m-bob"), (43, "m-cid")] {
        let r = provision(&api, &machine, id, n).await;
        let token = r.body["token"].as_str().expect("provisioned").to_owned();
        tokens.insert(id, format!("Bearer {token}"));
        let card = Box::new(online("team", id));
        api.live.apply(crate::app::live::CardChange::Updated(card));
    }
    let group = json!({"namespace": "team", "name": "ops", "description": "Deploys"});
    post(&api, &s, "/api/v1/admin/groups", group).await;
    for id in ["m-ann", "m-bob"] {
        let uri = format!("/api/v1/admin/groups/team:ops/members/{id}");
        put(&api, &s, &uri, Value::Null).await;
    }
    api.operator_bus.delivered.lock().unwrap().clear();
    Bus { api, s, tokens }
}

fn role(agent: &str, role: &str) -> Value {
    json!({"kind": "set_role", "agent": agent, "role": role})
}

fn describe(text: &str) -> Value {
    json!({"kind": "describe_group", "group": "ops", "description": text})
}

impl Bus {
    async fn agent(&self, who: &str, method: &str, uri: &str, body: Value) -> Resp {
        let auth = [("authorization", self.tokens[who].as_str())];
        call(&self.api.public, method, uri, "198.51.100.2", &auth, body).await
    }

    async fn propose(&self, who: &str, changes: Value) -> Resp {
        let body = json!({"reason": "the user said so", "changes": changes});
        self.agent(who, "POST", "/api/v1/proposals", body).await
    }

    /// Proposes and expects it to be taken; its id.
    async fn proposed(&self, who: &str, changes: Value) -> String {
        let r = self.propose(who, changes).await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
        r.body["id"].as_str().unwrap().to_owned()
    }

    async fn overview(&self) -> Value {
        let r = call(
            &self.api.public,
            "GET",
            ADMIN,
            "203.0.113.1",
            &self.s.read(),
            Value::Null,
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        r.body
    }

    async fn version(&self, id: &str) -> String {
        let all = self.overview().await;
        let p = all["open"].as_array().unwrap().iter();
        let p = p.clone().find(|p| p["id"] == id).expect("open");
        p["version"].as_str().unwrap().to_owned()
    }

    async fn approve(&self, id: &str, version: &str, changes: Value) -> Resp {
        let body = json!({"version": version, "changes": changes});
        post(&self.api, &self.s, &format!("{ADMIN}/{id}/approve"), body).await
    }

    async fn reject(&self, id: &str, reason: &str) {
        let uri = format!("{ADMIN}/{id}/reject");
        let r = post(&self.api, &self.s, &uri, json!({"reason": reason})).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    }

    async fn roles(&self, who: &str) -> Value {
        let r = self.agent(who, "GET", "/api/v1/roles", Value::Null).await;
        r.body["roles"].clone()
    }

    async fn state(&self, who: &str, id: &str) -> Value {
        let r = self.agent(who, "GET", "/api/v1/proposals", Value::Null);
        let list = r.await.body["proposals"].as_array().unwrap().clone();
        list.into_iter().find(|p| p["id"] == id).expect("its own")
    }

    /// Who was told what since the last call.
    fn told(&self) -> Vec<(String, String)> {
        let mut all = self.api.operator_bus.delivered.lock().unwrap();
        all.drain(..)
            .map(|(_, e): (_, Envelope)| (e.to.unwrap().to_string(), e.text))
            .collect()
    }
}

#[tokio::test]
async fn nothing_changes_until_the_operator_approves() {
    let b = bus().await;
    let changes = json!([role("m-bob", "Deploys.\nNever codes."), describe("New")]);
    let id = b.proposed("m-ann", changes).await;
    assert_eq!(b.roles("m-bob").await, json!({}));
    assert!(b.told().is_empty(), "nobody hears of it yet");

    let all = b.overview().await;
    let p = &all["open"][0];
    assert_eq!(p["agent"], "team:m-ann");
    assert_eq!(p["reason"], "the user said so");
    assert_eq!(p["out_of_date"], false);
    assert_eq!(p["items"][0]["now"]["role"], "");
    assert_eq!(p["items"][0]["others"], true, "about bob");
    assert_eq!(p["items"][1]["before"]["description"], "Deploys");
    assert_eq!(p["items"][1]["others"], false, "ann is in ops");

    let r = b.approve(&id, &b.version(&id).await, Value::Null).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    assert_eq!(
        b.roles("m-ann").await["m-bob"]["text"],
        "Deploys.\nNever codes."
    );
    let groups = b.api.world.store.groups().unwrap();
    assert_eq!(groups[0].1.description, "New");
    let told = b.told();
    let to = |who: &str| told.iter().filter(|(t, _)| t == who).count();
    assert_eq!(
        (to("m-ann"), to("m-bob"), to("m-cid")),
        (1, 2, 0),
        "{told:?}"
    );
    let ann = &told.iter().find(|(t, _)| t == "m-ann").unwrap().1;
    assert!(ann.contains("approved, as you wrote it"), "{ann}");
    assert!(
        told.iter()
            .any(|(t, m)| t == "m-bob" && m.contains("Never codes."))
    );

    let all = b.overview().await;
    assert_eq!(all["open"], json!([]));
    assert_eq!(all["decided"][0]["state"], "approved");
    assert_eq!(all["roles"][0]["agent"], "team:m-bob");
    assert_eq!(all["roles"][0]["updated_by"], "admin");
    assert_eq!(b.state("m-ann", &id).await["state"], "approved");
    let r = b.approve(&id, "x", Value::Null).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "once");

    let events = b.api.world.store.recent_events(50).unwrap();
    let names: Vec<&str> = events.iter().map(|e| e.action.as_str()).collect();
    for name in ["proposal_created", "proposal_approved", "role_changed"] {
        assert!(names.contains(&name), "{names:?}");
    }
    assert!(!events.iter().any(|e| e.subject.contains("Never codes")));
}

#[tokio::test]
async fn only_an_operator_session_with_csrf_decides() {
    let b = bus().await;
    let id = b.proposed("m-ann", json!([role("m-ann", "Boss")])).await;
    let body = json!({"version": b.version(&id).await, "reason": "", "role": "Boss"});
    let p = "203.0.113.1";
    for (method, uri) in [
        ("POST", format!("{ADMIN}/{id}/approve")),
        ("POST", format!("{ADMIN}/{id}/reject")),
        ("PUT", "/api/v1/admin/agents/team:m-ann/role".to_owned()),
    ] {
        let r = b.agent("m-ann", method, &uri, body.clone()).await;
        assert_eq!(
            r.status,
            StatusCode::UNAUTHORIZED,
            "an agent's token: {uri}"
        );
        let r = call(&b.api.public, method, &uri, p, &b.s.read(), body.clone()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "no CSRF: {uri}");
    }
    let r = b.agent("m-ann", "GET", ADMIN, Value::Null).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    for uri in ["/api/v1/proposals", "/api/v1/roles"] {
        for headers in [vec![], vec![("authorization", "Bearer nope")], b.s.write()] {
            let r = call(&b.api.public, "GET", uri, p, &headers, Value::Null).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{uri}");
        }
    }
    assert_eq!(b.roles("m-ann").await, json!({}));
}

#[tokio::test]
async fn an_agent_speaks_only_for_itself_and_its_namespace() {
    let b = bus().await;
    // A name in the body is not who proposes.
    let body = json!({"reason": "x", "agent": "team:m-bob", "changes": [role("m-ann", "a")]});
    b.agent("m-ann", "POST", "/api/v1/proposals", body).await;
    let id = b.overview().await["open"][0]["id"].clone();
    assert_eq!(b.overview().await["open"][0]["agent"], "team:m-ann");
    let uri = format!("/api/v1/proposals/{}/withdraw", id.as_str().unwrap());
    let r = b.agent("m-bob", "POST", &uri, Value::Null).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "another's");
    let r = b.agent("m-ann", "POST", &uri, Value::Null).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(b.overview().await["open"], json!([]));
    let r = b.propose("m-ann", json!([role("elsewhere", "a")])).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "not in its namespace");
}

#[tokio::test]
async fn what_was_edited_meanwhile_is_not_overwritten() {
    let b = bus().await;
    let id = b
        .proposed("m-ann", json!([describe("Theirs"), role("m-ann", "Leads")]))
        .await;
    let seen = b.version(&id).await;
    let uri = "/api/v1/admin/groups/team:ops";
    put(&b.api, &b.s, uri, json!({"description": "Mine"})).await;
    let r = b.approve(&id, &seen, Value::Null).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "seen before the edit");
    let p = b.overview().await["open"][0].clone();
    assert_eq!(p["out_of_date"], true);
    assert_eq!(p["items"][0]["out_of_date"], true);
    assert_eq!(p["items"][0]["now"]["description"], "Mine");
    assert_eq!(p["items"][1]["out_of_date"], false);
    let now = b.version(&id).await;
    let r = b.approve(&id, &now, Value::Null).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "not as it is");
    assert_eq!(b.roles("m-ann").await, json!({}), "all or none");

    let edited = json!([describe("Both"), role("m-bob", "x")]);
    let r = b.approve(&id, &now, edited).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "bob was not in it");
    b.told();
    let edited = json!([describe("Both"), role("m-ann", "Leads")]);
    let r = b.approve(&id, &now, edited).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    assert_eq!(b.api.world.store.groups().unwrap()[0].1.description, "Both");
    let told = b.told();
    let ann = &told.iter().find(|(t, _)| t == "m-ann").unwrap().1;
    assert!(ann.contains("the user's own changes") && ann.contains("Both"));
}

#[tokio::test]
async fn a_rejected_change_is_not_proposed_again_while_nothing_changed() {
    let b = bus().await;
    let id = b.proposed("m-ann", json!([role("m-bob", "Deploys")])).await;
    b.reject(&id, "Bob is on holiday").await;
    let told = b.told();
    assert_eq!(told.len(), 1);
    assert!(told[0].0 == "m-ann" && told[0].1.contains("Bob is on holiday"));
    assert_eq!(
        b.state("m-ann", &id).await["user_said"],
        "Bob is on holiday"
    );
    for who in ["m-ann", "m-cid"] {
        let r = b.propose(who, json!([role("m-bob", "Deploys")])).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{who}");
        let e = r.body["error"].as_str().unwrap();
        assert!(e.contains("Bob is on holiday"), "{e}");
    }
    b.proposed("m-ann", json!([role("m-bob", "Reviews")])).await;
    let uri = "/api/v1/admin/agents/team:m-bob/role";
    put(&b.api, &b.s, uri, json!({"role": "Tests"})).await;
    b.proposed("m-cid", json!([role("m-bob", "Deploys")])).await;
}

#[tokio::test]
async fn limits_and_replacement() {
    let b = bus().await;
    let first = b.proposed("m-ann", json!([role("m-ann", "1")])).await;
    let r = b.propose("m-ann", json!([role("m-ann", "1")])).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "the same again");
    let r = b.propose("m-ann", json!([role("m-ann", "2")])).await;
    assert_eq!(r.body["replaced"], json!([first]));
    b.proposed("m-ann", json!([role("m-bob", "x")])).await;
    b.proposed("m-ann", json!([describe("x")])).await;
    let r = b.propose("m-ann", json!([role("m-cid", "x")])).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "three open");
    assert_eq!(b.overview().await["open"].as_array().unwrap().len(), 3);
    b.proposed("m-bob", json!([role("m-cid", "x")])).await;
    // Replacing is not a way around the hourly limit: ann has made four.
    b.proposed("m-ann", json!([role("m-ann", "5")])).await;
    b.proposed("m-ann", json!([role("m-ann", "6")])).await;
    let r = b.propose("m-ann", json!([role("m-ann", "7")])).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "six an hour");
    b.api.world.clock.advance(chrono::Duration::minutes(61));
    b.proposed("m-ann", json!([role("m-ann", "7")])).await;
}

#[tokio::test]
async fn texts_are_short_and_refusals_say_how_much() {
    let b = bus().await;
    let long = |n: usize| "ñ".repeat(n);
    for (changes, sent, max) in [
        (json!([role("m-ann", &long(1001))]), "1001", "1000"),
        (json!([describe(&long(1501))]), "1501", "1500"),
    ] {
        let r = b.propose("m-ann", changes).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        let e = r.body["error"].as_str().unwrap();
        assert!(e.contains(sent) && e.contains(max), "{e}");
        assert!(e.contains("shorten"), "{e}");
    }
    let body = json!({"reason": long(301), "changes": [role("m-ann", "x")]});
    let r = b.agent("m-ann", "POST", "/api/v1/proposals", body).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // The operator may write a longer description; then agents may only
    // make it shorter.
    let uri = "/api/v1/admin/groups/team:ops";
    put(&b.api, &b.s, uri, json!({"description": long(2000)})).await;
    let r = b
        .propose("m-ann", json!([describe(&"x".repeat(2001))]))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    b.proposed("m-ann", json!([describe(&long(1999))])).await;
    let uri = "/api/v1/admin/agents/team:m-bob/role";
    let r = put(&b.api, &b.s, uri, json!({"role": long(1001)})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "the operator too");
}

#[tokio::test]
async fn proposals_expire_and_those_of_a_disabled_agent_close() {
    let b = bus().await;
    let old = b.proposed("m-ann", json!([role("m-ann", "a")])).await;
    b.proposed("m-bob", json!([role("m-cid", "b")])).await;
    let uri = "/api/v1/admin/agents/team:m-bob/role";
    put(&b.api, &b.s, uri, json!({"role": "Tests"})).await;
    let r = post(
        &b.api,
        &b.s,
        "/api/v1/admin/agents/team:m-bob/disable",
        Value::Null,
    )
    .await;
    assert!(r.status.is_success(), "{:?}", r.body);
    let all = b.overview().await;
    assert_eq!(all["open"].as_array().unwrap().len(), 1, "bob's is closed");
    assert_eq!(all["roles"][0]["role"], "Tests", "disabled keeps its role");
    assert_eq!(
        b.roles("m-ann").await,
        json!({}),
        "but others do not see it"
    );
    b.api.world.clock.advance(chrono::Duration::days(8));
    assert_eq!(b.state("m-ann", &old).await["state"], "expired");
    let s = login(&b.api).await;
    let uri = format!("{ADMIN}/{old}/approve");
    let r = post(&b.api, &s, &uri, json!({"version": "x"})).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_group_is_deleted_alone_and_seen_whole() {
    let b = bus().await;
    let delete = json!({"kind": "delete_group", "group": "ops"});
    let r = b
        .propose("m-cid", json!([delete, role("m-cid", "x")]))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let id = b.proposed("m-cid", json!([delete])).await;
    let now = b.overview().await["open"][0]["items"][0]["now"].clone();
    assert_eq!(now["members"], json!(["m-ann", "m-bob"]));
    assert_eq!(now["description"], "Deploys");
    assert_eq!(now["open_tasks"], json!([]));
    let seen = b.version(&id).await;
    let task = json!({"group": "team:ops", "title": "Ship", "description": "x"});
    post(&b.api, &b.s, "/api/v1/admin/tasks", task).await;
    let r = b.approve(&id, &seen, Value::Null).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "a task was added");
    let version = b.version(&id).await;
    let r = b.approve(&id, &version, json!([delete])).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    assert!(b.api.world.store.groups().unwrap().is_empty());
}

#[tokio::test]
async fn groups_are_made_filled_and_named_by_alias() {
    let b = bus().await;
    let r = b.propose("m-ann", json!([{"kind": "create_group", "group": "ops"}]));
    assert_eq!(r.await.status, StatusCode::BAD_REQUEST, "it exists");
    let alias = koine_protocol::alias::derive(&koine_protocol::AgentId::parse("m-cid").unwrap());
    let changes = json!([
        {"kind": "create_group", "group": "web", "description": "Site", "members": [alias]},
        {"kind": "remove_members", "group": "ops", "members": ["m-bob"]},
        {"kind": "add_members", "group": "ops", "members": ["m-cid"]},
    ]);
    let id = b.proposed("m-ann", changes).await;
    let r = b.approve(&id, &b.version(&id).await, Value::Null).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    let groups = b.api.world.store.groups().unwrap();
    let of = |i: usize| serde_json::to_value(&groups[i].1.members).unwrap();
    assert_eq!(
        (of(0), of(1)),
        (json!(["m-ann", "m-cid"]), json!(["m-cid"]))
    );
    let told = b.told();
    let to = |who: &str| told.iter().filter(|(t, _)| t == who).count();
    assert_eq!(
        (to("m-ann"), to("m-bob"), to("m-cid")),
        (1, 1, 2),
        "{told:?}"
    );
    // By the name the panel shows; and a name another group has is refused.
    let rename = |g: &str, n: &str| json!([{"kind": "rename_group", "group": g, "shown_name": n}]);
    let r = b.propose("m-ann", rename("web", "ops")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{:?}", r.body);
    let id = b.proposed("m-ann", rename("web", "La web")).await;
    let r = b.approve(&id, &b.version(&id).await, Value::Null).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    b.proposed("m-ann", rename("La web", "Sitio")).await;
}

#[tokio::test]
async fn the_operator_sets_a_role_and_chooses_whether_to_tell() {
    let b = bus().await;
    let uri = "/api/v1/admin/agents/team:m-ann/role";
    for (role, notify, told) in [("Leads", false, 0), ("Leads all", true, 1), ("", true, 1)] {
        let r = put(&b.api, &b.s, uri, json!({"role": role, "notify": notify})).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
        assert_eq!(b.told().len(), told, "{role}");
        let text = b.roles("m-bob").await["m-ann"]["text"].clone();
        assert_eq!(text.as_str().unwrap_or(""), role);
    }
    let r = put(&b.api, &b.s, uri, json!({"role": "", "notify": true})).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(b.told().is_empty(), "nothing changed");
    let r = put(
        &b.api,
        &b.s,
        "/api/v1/admin/agents/team:nobody/role",
        json!({"role": "x"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

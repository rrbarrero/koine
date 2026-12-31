//! Norms over HTTP: the operator writes them, agents read and propose, and
//! no agent has one that was not approved or that was undone.

use super::*;

const NORMS: &str = "/api/v1/admin/norms";

fn add(text: &str, version: u64) -> Value {
    json!({"kind": "add_norm", "group": "ops", "text": text, "norms_version": version})
}

fn texts(list: &Value) -> Vec<&str> {
    let list = list.as_array().unwrap().iter();
    list.map(|n| n["text"].as_str().unwrap()).collect()
}

impl Bus {
    /// The norms of `ops` as an agent reads them, and their version.
    async fn norms(&self) -> (Value, u64) {
        let r = self.agent("m-cid", "GET", "/api/v1/norms", Value::Null);
        let ops = r.await.body["groups"]["ops"].clone();
        (ops["norms"].clone(), ops["norms_version"].as_u64().unwrap())
    }

    /// The version the bridges were told.
    fn announced(&self) -> u64 {
        let groups = self.api.group_bus.get("team").unwrap().unwrap();
        groups.find("ops").unwrap().norms
    }

    async fn save(&self, body: Value) -> Resp {
        let mut body = body;
        body["group"] = json!("team:ops");
        post(&self.api, &self.s, NORMS, body).await
    }

    /// Saves a norm and returns its id.
    async fn saved(&self, text: &str) -> String {
        let r = self.save(json!({"text": text})).await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
        r.body["id"].as_str().unwrap().to_owned()
    }

    async fn all_norms(&self) -> Value {
        get(&self.api, &self.s, NORMS).await.body
    }

    async fn ops(&self) -> Value {
        let all = self.all_norms().await;
        let groups = all["groups"].as_array().unwrap().clone();
        let ops = groups.into_iter().find(|g| g["group"] == "team:ops");
        ops.unwrap()["norms"].clone()
    }

    async fn delete_norm(&self, id: &str) -> StatusCode {
        let uri = format!("{NORMS}/{id}");
        delete(&self.api, &self.s.write(), &uri).await.status
    }

    /// Days go by, and the operator signs in again.
    async fn after(&mut self, days: i64) {
        self.api.world.clock.advance(chrono::Duration::days(days));
        self.s = login(&self.api).await;
    }

    async fn review(&self) -> Vec<String> {
        let all = self.all_norms().await;
        let ids = all["review"].as_array().unwrap().iter();
        ids.map(|v| v.as_str().unwrap().to_owned()).collect()
    }

    async fn keep(&self, norms: Value) -> StatusCode {
        let uri = format!("{NORMS}/confirm");
        let r = post(&self.api, &self.s, &uri, json!({"norms": norms}));
        r.await.status
    }
}

#[tokio::test]
async fn a_proposed_norm_reaches_nobody_until_it_is_approved() {
    let b = bus().await;
    let id = b
        .proposed("m-ann", json!([add("Ask before a deploy", 0)]))
        .await;
    assert_eq!(b.norms().await, (json!([]), 0));
    assert_eq!(b.announced(), 0);
    assert!(b.told().is_empty());

    let version = b.version(&id).await;
    let r = b.approve(&id, &version, Value::Null).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    let (norms, version) = b.norms().await;
    assert_eq!(texts(&norms), ["Ask before a deploy"]);
    assert_eq!((version, b.announced()), (1, 1));
    // Only who proposed it gets a message: the others' bridges tell them.
    let told = b.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].0 == "m-ann" && told[0].1.contains("New norm of `ops`: Ask before a deploy"));

    // Whose words they are is kept.
    let ops = b.ops().await;
    assert_eq!(ops[0]["from_agent"], "team:m-ann");
    assert_eq!(ops[0]["source"], id.as_str());
    let events = b.api.world.store.recent_events(20).unwrap();
    let added = events.iter().find(|e| e.action.as_str() == "norm_added");
    assert!(added.unwrap().subject.starts_with("team:ops n-"));
    assert!(events.iter().all(|e| !e.subject.contains("deploy")));
}

#[tokio::test]
async fn an_agent_reads_the_norms_before_it_proposes() {
    let b = bus().await;
    let id = b.saved("Commits in English").await;
    let blind = json!([{"kind": "add_norm", "group": "ops", "text": "Tests first"}]);
    for changes in [blind, json!([add("Tests first", 0)])] {
        let r = b.propose("m-ann", changes).await;
        assert_eq!(r.status, StatusCode::CONFLICT);
        let why = r.body["error"].as_str().unwrap();
        assert!(why.contains("norms_version 1"), "{why}");
        assert!(why.contains(&format!("{id}: Commits in English")), "{why}");
    }
    b.proposed("m-ann", json!([add("Tests first", 1)])).await;
    // The same in other words' clothes is not a new one.
    let r = b
        .propose("m-bob", json!([add("commits  in english.", 1)]))
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.body["error"].as_str().unwrap().contains("already has"));
    // One that waits does not take the place of another.
    let other = b.proposed("m-ann", json!([add("Small commits", 1)])).await;
    assert_eq!(b.overview().await["open"].as_array().unwrap().len(), 2);
    // The card shows the group's, to compare.
    let all = b.overview().await;
    let card = all["open"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == other.as_str());
    assert_eq!(
        texts(&card.unwrap()["items"][0]["norms"]),
        ["Commits in English"]
    );
}

#[tokio::test]
async fn a_full_group_takes_one_only_in_the_place_of_another() {
    let b = bus().await;
    let mut ids = Vec::new();
    for i in 0..6 {
        ids.push(b.saved(&format!("Norm {i}")).await);
    }
    let r = b.save(json!({"text": "One more"})).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = b.propose("m-ann", json!([add("One more", 6)])).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.body["error"].as_str().unwrap().contains("at most 6"));

    let remove =
        |id: &str| json!({"kind": "remove_norm", "group": "ops", "norm": id, "norms_version": 6});
    let id = b
        .proposed("m-ann", json!([add("One more", 6), remove(&ids[0])]))
        .await;
    let version = b.version(&id).await;
    // Leaving out the removal is not a way round the limit.
    let r = b.approve(&id, &version, json!([add("One more", 6)])).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{:?}", r.body);
    let why = r.body["error"].as_str().unwrap();
    assert!(why.ends_with("in the same proposal"), "it says why: {why}");
    assert_eq!(b.ops().await.as_array().unwrap().len(), 6);
    let r = b.approve(&id, &version, Value::Null).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    assert_eq!(
        texts(&b.ops().await),
        ["Norm 1", "Norm 2", "Norm 3", "Norm 4", "Norm 5", "One more"]
    );

    // The operator, from a message.
    let body = json!({"text": "From a chat", "replaces": ids[1], "source": "m1", "from_agent": "team:m-bob"});
    let r = b.save(body).await;
    assert_eq!(
        (r.status, &r.body["from_agent"]),
        (StatusCode::CREATED, &json!("team:m-bob"))
    );
    assert_eq!(b.ops().await.as_array().unwrap().len(), 6);
    let r = b
        .save(json!({"text": "x".repeat(121), "replaces": ids[2]}))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(b.ops().await.as_array().unwrap().len(), 6, "nothing went");
}

#[tokio::test]
async fn an_undone_change_is_one_more_and_leaves_nothing_behind() {
    let b = bus().await;
    let first = b.saved("Commits in English").await;
    assert_eq!(b.announced(), 1);
    // A save, undone.
    let second = b.saved("Tests first").await;
    assert_eq!(b.announced(), 2);
    assert_eq!(b.delete_norm(&second).await, StatusCode::NO_CONTENT);
    assert_eq!(b.announced(), 3, "bridges that read it read again");
    assert_eq!(texts(&b.norms().await.0), ["Commits in English"]);
    // A deletion, undone.
    assert_eq!(b.delete_norm(&first).await, StatusCode::NO_CONTENT);
    assert_eq!(b.delete_norm(&first).await, StatusCode::NOT_FOUND);
    let new = b.saved("Commits in English").await;
    assert_eq!(b.announced(), 5);
    // A save in the place of another, undone.
    let other = b
        .save(json!({"text": "Commits in Spanish", "replaces": new}))
        .await;
    let other = other.body["id"].as_str().unwrap().to_owned();
    b.save(json!({"text": "Commits in English", "replaces": other}))
        .await;
    let (norms, version) = b.norms().await;
    assert_eq!(texts(&norms), ["Commits in English"]);
    assert_eq!(version, b.announced());
}

#[tokio::test]
async fn rewording_makes_the_words_the_operators_and_a_waiting_proposal_old() {
    let b = bus().await;
    let r = b
        .save(json!({"text": "Deploy fridays", "from_agent": "team:m-bob"}))
        .await;
    let id = r.body["id"].as_str().unwrap().to_owned();
    let reword = json!([{"kind": "reword_norm", "group": "ops", "norm": id, "text": "Never on Fridays", "norms_version": 1}]);
    let p = b.proposed("m-ann", reword).await;
    let seen = b.version(&p).await;
    let uri = format!("{NORMS}/{id}");
    let r = put(&b.api, &b.s, &uri, json!({"text": "Deploy on Mondays"})).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    assert_eq!(b.ops().await[0]["from_agent"], Value::Null);
    let r = b.approve(&p, &seen, Value::Null).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "it is not what was seen");
    let card = b.overview().await["open"][0].clone();
    assert_eq!(card["out_of_date"], true);
    assert_eq!(card["items"][0]["now"]["norm"], "Deploy on Mondays");
    // A norm of another group's name is not found there.
    let elsewhere =
        json!([{"kind": "remove_norm", "group": "ops", "norm": "n-0", "norms_version": 2}]);
    assert_eq!(
        b.propose("m-ann", elsewhere).await.status,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn old_norms_come_up_together_and_are_kept_as_they_were_read() {
    let mut b = bus().await;
    let old = b.saved("Commits in English").await;
    b.after(10).await;
    let later = b.saved("Tests first").await;
    assert!(b.review().await.is_empty());
    b.after(20).await;
    assert_eq!(b.review().await, [old.as_str()], "30 days for the first");
    // Another gets old meanwhile: it waits for the next notice.
    b.after(11).await;
    assert_eq!(b.review().await, [old.as_str()]);

    let seen = |id: &str, text: &str| json!({"id": id, "text": text});
    // What is kept is what was read.
    let wrong = json!([seen(&old, "Commits in Spanish")]);
    assert_eq!(b.keep(wrong).await, StatusCode::CONFLICT);
    assert_eq!(b.review().await.len(), 1);
    let version = b.announced();
    assert_eq!(
        b.keep(json!([seen(&old, "Commits in English")])).await,
        StatusCode::NO_CONTENT
    );
    assert!(
        b.review().await.is_empty(),
        "nothing more until 30 days after"
    );
    assert_eq!(b.announced(), version, "agents have nothing to read again");

    b.after(19).await;
    assert_eq!(b.review().await, [later.as_str()]);
    // Deleting is an answer too.
    b.delete_norm(&later).await;
    assert!(b.review().await.is_empty());
}

#[tokio::test]
async fn only_the_operator_writes_them_and_they_go_with_their_group() {
    let b = bus().await;
    let id = b.saved("Tests first").await;
    let uri = format!("{NORMS}/{id}");
    let r = b.agent("m-ann", "DELETE", &uri, Value::Null).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = delete(&b.api, &b.s.read(), &uri).await;
    assert!(r.status.is_client_error(), "without CSRF: {}", r.status);
    assert_eq!(b.norms().await.0.as_array().unwrap().len(), 1);

    let ops = "/api/v1/admin/groups/team:ops";
    delete(&b.api, &b.s.write(), ops).await;
    assert_eq!(b.delete_norm(&id).await, StatusCode::NOT_FOUND);
    let r = b.save(json!({"text": "Tests first"})).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "there is no such group");
}

#[tokio::test]
async fn a_group_made_again_never_repeats_a_version() {
    let b = bus().await;
    b.saved("Tests first").await;
    b.saved("Small commits").await;
    let old = b.announced();
    delete(&b.api, &b.s.write(), "/api/v1/admin/groups/team:ops").await;
    let group = json!({"namespace": "team", "name": "ops"});
    post(&b.api, &b.s, "/api/v1/admin/groups", group).await;
    let mut seen = vec![b.announced()];
    b.saved("Commits in Spanish").await;
    seen.push(b.announced());
    b.saved("Never on Fridays").await;
    seen.push(b.announced());
    assert!(seen.iter().all(|v| *v > old), "{old}, then {seen:?}");
    // Nor can an agent propose on what it read of the one before.
    let r = b.propose("m-ann", json!([add("More", old)])).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
}

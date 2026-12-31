//! Questions of agents that wait for the operator's answer.

use koine_protocol::ForUser;

use super::*;

/// An agent writes to the operator, in `group` if given.
fn writes(api: &Api, from: &str, id: &str, for_user: Option<ForUser>, group: Option<&str>) {
    let key = koine_protocol::SigningKey::from_bytes(&[9; 32]);
    let mut card = online("team", from);
    card.public_key = Some(key.public_key());
    api.live
        .apply(crate::app::live::CardChange::Updated(Box::new(card)));
    let mut envelope: koine_protocol::Envelope = serde_json::from_value(json!({
        "id": id, "from": from, "to": "operator", "text": "hi", "group": group,
        "in_reply_to": null, "hops": 0, "sent_at": "2026-12-31T10:00:00Z",
    }))
    .unwrap();
    envelope.for_user = for_user;
    key.sign(&mut envelope);
    let payload = serde_json::to_vec(&envelope).unwrap();
    api.operator
        .receive("koine/v1/team/agents/operator/inbox", &payload);
}

async fn questions(api: &Api, s: &Session) -> Vec<(String, u64)> {
    let all = get(api, s, "/api/v1/admin/conversations").await.body;
    let of = |list: &Value, id: &str| -> Vec<(String, u64)> {
        let list = list.as_array().unwrap().iter();
        list.map(|c| {
            let name = c[id].as_str().unwrap().to_owned();
            (name, c["questions"].as_u64().unwrap())
        })
        .filter(|(_, n)| *n > 0)
        .collect()
    };
    [of(&all["agents"], "peer"), of(&all["groups"], "name")].concat()
}

#[tokio::test]
async fn a_question_waits_until_the_operator_writes_there_or_puts_it_away() {
    let api = api();
    let s = login(&api).await;
    let ns = json!({"name": "team"});
    post(&api, &s, "/api/v1/admin/namespaces", ns).await;
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    provision(&api, &machine, "m-ann", 41).await;
    let group = json!({"namespace": "team", "name": "ops"});
    post(&api, &s, "/api/v1/admin/groups", group).await;
    let member = "/api/v1/admin/groups/team:ops/members/m-ann";
    put(&api, &s, member, Value::Null).await;

    writes(&api, "m-ann", "q1", Some(ForUser::Question), None);
    writes(&api, "m-ann", "n1", Some(ForUser::Note), None);
    writes(&api, "m-ann", "q2", Some(ForUser::Question), Some("ops"));
    let both = [("team:m-ann".to_owned(), 1), ("ops".to_owned(), 1)];
    assert_eq!(questions(&api, &s).await, both);
    // Since the first question, whatever the agent writes after it.
    let asked = || async {
        get(&api, &s, "/api/v1/admin/conversations").await.body["agents"][0]["asked"].clone()
    };
    let first = asked().await;
    api.world.clock.advance(chrono::Duration::minutes(5));
    writes(&api, "m-ann", "n2", Some(ForUser::Note), None);
    assert_eq!(
        (&first["from"], &first["text"]),
        (&json!("m-ann"), &json!("hi"))
    );
    assert!(asked().await == first);
    // Reading is not answering, nor is what koined writes in their name.
    let chat = "/api/v1/admin/conversations/team:m-ann";
    post(&api, &s, &format!("{chat}/read"), Value::Null).await;
    api.operator
        .send(
            "admin",
            "team:m-ann",
            "Your role changed".into(),
            Vec::new(),
        )
        .await
        .unwrap();
    assert_eq!(questions(&api, &s).await, both);

    let mut ticks = api.operator.follow_questions();
    let sent = api
        .operator
        .send("admin", "team:m-ann", "Yes".into(), Vec::new())
        .await
        .unwrap();
    api.operator.answered(&[sent]);
    assert!(ticks.try_recv().is_ok(), "the other devices hear of it");
    assert_eq!(
        questions(&api, &s).await,
        [("ops".to_owned(), 1)],
        "only that chat's"
    );
    let shown = get(&api, &s, chat).await.body["messages"].clone();
    let q1 = shown.as_array().unwrap().iter().find(|m| m["id"] == "q1");
    assert_eq!(q1.unwrap()["question"], false);

    let away = "/api/v1/admin/messages/team:m-ann/received/q2/question";
    let r = delete(&api, &s.read(), away).await;
    assert!(r.status.is_client_error(), "without CSRF: {}", r.status);
    assert_eq!(questions(&api, &s).await.len(), 1);
    let r = delete(&api, &s.write(), away).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(questions(&api, &s).await.is_empty());
}

#[tokio::test]
async fn an_unverified_message_asks_nothing() {
    let api = api();
    let s = login(&api).await;
    post(
        &api,
        &s,
        "/api/v1/admin/namespaces",
        json!({"name": "team"}),
    )
    .await;
    let envelope = json!({
        "id": "q", "from": "m-ann", "to": "operator", "text": "hi", "for_user": "question",
        "in_reply_to": null, "hops": 0, "sent_at": "2026-12-31T10:00:00Z",
    });
    let payload = envelope.to_string();
    api.operator
        .receive("koine/v1/team/agents/operator/inbox", payload.as_bytes());
    assert!(questions(&api, &s).await.is_empty());
}

//! Agents that may be stuck, over HTTP.

use super::*;
use crate::app::live::CardChange;

const PATH: &str = "/api/v1/waiting";
const LIST: &str = "/api/v1/admin/waiting";

fn report() -> Value {
    json!({"waits": [{
        "id": "w1", "kind": "terminal", "since": "2026-01-01T00:00:00Z",
        "tool": "run_command", "command": "deploy --password hunter2",
    }]})
}

#[tokio::test]
async fn a_bridge_says_what_waits_and_only_the_operator_reads_it() {
    let api = api();
    let session = login(&api).await;
    let peer = "203.0.113.1";
    post(
        &api,
        &session,
        "/api/v1/admin/namespaces",
        json!({"name": "tools"}),
    )
    .await;
    let (_, _, machine) = enroll_machine(&api, &session, "tools", "host").await;
    let enrolled = provision(&api, &machine, "host-agy", 11).await;
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let agent = [("authorization", bearer.as_str())];
    api.live.apply(CardChange::Updated(Box::new(panel_card(
        "tools", "host-agy", true,
    ))));

    let put = |headers: &'static [(&str, &str)], body| {
        call(&api.public, "PUT", PATH, peer, headers, body)
    };
    assert_eq!(put(&[], report()).await.status, StatusCode::UNAUTHORIZED);
    let sent = call(&api.public, "PUT", PATH, peer, &agent, report()).await;
    assert_eq!(sent.status, StatusCode::NO_CONTENT);

    let refused = call(&api.public, "GET", LIST, peer, &agent, Value::Null).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    let list = get(&api, &session, LIST).await;
    assert_eq!(list.status, StatusCode::OK);
    let waiting = &list.body["waiting"];
    assert_eq!(waiting[0]["agent"], "tools:host-agy");
    assert_eq!(waiting[0]["kind"], "terminal");
    assert!(!waiting.to_string().contains("hunter2"));

    // Put away by the operator only, and for every device.
    let hide = "/api/v1/admin/waiting/w1/hide";
    let r = call(&api.public, "POST", hide, peer, &agent, Value::Null).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = call(
        &api.public,
        "POST",
        hide,
        peer,
        &session.read(),
        Value::Null,
    )
    .await;
    assert!(r.status.is_client_error(), "without CSRF: {}", r.status);
    assert_eq!(
        get(&api, &session, LIST).await.body["waiting"][0]["hidden"],
        false
    );
    let r = post(&api, &session, hide, Value::Null).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    // An app that does not know of hidden ones does not get them.
    assert_eq!(get(&api, &session, LIST).await.body["waiting"], json!([]));
    let all = get(&api, &session, &format!("{LIST}?hidden=true")).await;
    assert_eq!(all.body["waiting"][0]["hidden"], true);
    let r = post(&api, &session, "/api/v1/admin/waiting/w2/hide", Value::Null).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let none = json!({"waits": []});
    call(&api.public, "PUT", PATH, peer, &agent, none).await;
    assert_eq!(get(&api, &session, LIST).await.body["waiting"], json!([]));
    let audit = get(&api, &session, "/api/v1/admin/audit").await;
    assert!(!audit.body.to_string().contains("deploy"));
}

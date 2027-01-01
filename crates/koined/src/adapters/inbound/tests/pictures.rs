//! The picture of each agent.

use super::*;

#[tokio::test]
async fn an_administrator_chooses_an_agents_picture_and_it_goes_with_it() {
    let api = api();
    let s = login(&api).await;
    api.world.agent("ns", "a").await;
    let all = "/api/v1/admin/pictures";
    let r = call(&api.public, "GET", all, PANEL_PEER, &[], Value::Null).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = get(&api, &s, all).await;
    assert_eq!(r.body["words"]["lamp"], "💡");
    assert_eq!(r.body["chosen"], json!({}));

    let one = "/api/v1/admin/pictures/ns:a";
    let fox = json!({ "emoji": "🦊" });
    let r = call(&api.public, "PUT", one, PANEL_PEER, &s.read(), fox.clone()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "CSRF is required");
    let set = |uri: &'static str, body: Value| put(&api, &s, uri, body);
    assert_eq!(set(one, fox.clone()).await.status, StatusCode::NO_CONTENT);
    let chosen = || async { get(&api, &s, all).await.body["chosen"].clone() };
    assert_eq!(chosen().await, json!({ "ns:a": "🦊" }));
    let text = json!({ "emoji": "fox" });
    assert_eq!(set(one, text).await.status, StatusCode::BAD_REQUEST);
    let nobody = "/api/v1/admin/pictures/ns:nobody";
    assert_eq!(set(nobody, fox.clone()).await.status, StatusCode::NOT_FOUND);
    let none = json!({ "emoji": null });
    assert_eq!(set(one, none).await.status, StatusCode::NO_CONTENT);
    assert_eq!(chosen().await, json!({}));

    // Deleted with its agent.
    set(one, fox).await;
    let disable = "/api/v1/admin/agents/ns:a/disable";
    post(&api, &s, disable, Value::Null).await;
    let gone = "/api/v1/admin/agents/ns:a";
    let r = call(
        &api.public,
        "DELETE",
        gone,
        PANEL_PEER,
        &s.write(),
        Value::Null,
    )
    .await;
    assert!(r.status.is_success(), "{}", r.body);
    assert_eq!(chosen().await, json!({}));
}

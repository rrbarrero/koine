//! Commands the operator approves beforehand.

use koine_protocol::approval::{ApprovalMessage, ApprovalRequest, SignedApproval};
use koine_protocol::{AgentIdentity, MessageId, SigningKey};

use super::*;

const PEER: &str = "203.0.113.1";

#[tokio::test]
async fn a_rule_made_from_a_request_approves_the_next_ones_until_removed() {
    let api = api();
    let s = login(&api).await;
    let ns = json!({"name": "tools"});
    post(&api, &s, "/api/v1/admin/namespaces", ns).await;
    let (_, _, machine) = enroll_machine(&api, &s, "tools", "host").await;
    let mut agents = Vec::new();
    for (name, seed) in [("host-codex", 11), ("host-other", 12)] {
        let enrolled = provision(&api, &machine, name, seed).await;
        let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
        let id = AgentIdentity::parse(&format!("tools:{name}")).unwrap();
        let uri = format!("/api/v1/admin/approval-management/{id}");
        let on = json!({"managed": true, "conversation": null});
        let r = put(&api, &s, &uri, on).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
        agents.push((id, SigningKey::from_bytes(&[seed; 32]), bearer));
    }
    let ask = async |who: usize, id: &str, summary: &str| {
        let (agent, key, bearer) = &agents[who];
        let request = ApprovalRequest {
            id: MessageId::parse(id).unwrap(),
            agent: agent.clone(),
            conversation: "c".into(),
            tool: "Bash".into(),
            summary: summary.into(),
            truncated: false,
            cwd: "/srv".into(),
            expires_at: api.world.clock.now() + chrono::Duration::seconds(60),
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        };
        let body = json!(SignedApproval::new(ApprovalMessage::Request(request), key));
        let headers = [("authorization", bearer.as_str())];
        let r = call(
            &api.public,
            "POST",
            "/api/v1/approvals",
            PEER,
            &headers,
            body,
        )
        .await;
        assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
        // What its bridge reads next.
        let uri = format!("/api/v1/approvals/{id}");
        call(&api.public, "GET", &uri, PEER, &headers, Value::Null).await
    };
    let waiting = async || -> Vec<String> {
        let r = get(&api, &s, "/api/v1/admin/approvals").await;
        let all = r.body.as_array().unwrap().iter();
        let mut ids: Vec<_> = all.map(|a| a["id"].as_str().unwrap().to_owned()).collect();
        ids.sort();
        ids
    };
    let first = "adb -s x exec-out screencap -p > /tmp/a.png\n[outside the sandbox: ¿La guardo?]";
    assert_eq!(ask(0, "one", first).await.status, StatusCode::NO_CONTENT);
    ask(0, "two", "adb devices").await;
    ask(0, "three", "adb devices && rm -rf /srv").await;
    ask(1, "four", "adb devices").await;

    // What to offer, and what would not do.
    let uri = "/api/v1/admin/approvals/one/rule";
    let r = get(&api, &s, uri).await;
    assert_eq!(
        r.body,
        json!({"fits": true, "prefix": "adb", "exact": false})
    );
    let r = get(&api, &s, &format!("{uri}?prefix=adb%20%20exec-out")).await;
    assert_eq!(
        r.body,
        json!({"fits": true, "prefix": "adb exec-out", "exact": false})
    );
    let r = get(&api, &s, &format!("{uri}?prefix=git")).await;
    assert_eq!(r.body["why"], "not_known");
    let r = get(&api, &s, "/api/v1/admin/approvals/three/rule").await;
    assert_eq!(r.body["why"], "anything");
    let r = get(&api, &s, "/api/v1/admin/approvals/gone/rule").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let decide = "/api/v1/admin/approvals/one";
    let always = |approved: bool, prefix: &str| json!({"approved": approved, "always": prefix});
    let r = call(
        &api.public,
        "POST",
        decide,
        PEER,
        &s.read(),
        always(true, "adb"),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "CSRF is required");
    for bad in [
        always(false, "adb"),
        always(true, "git status"),
        always(true, "bash"),
        always(true, ""),
    ] {
        let r = post(&api, &s, decide, bad.clone()).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(waiting().await, ["four", "one", "three", "two"]);
    let r = post(&api, &s, decide, always(true, "adb")).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(
        waiting().await,
        ["four", "three"],
        "only its own, and only adb"
    );
    let r = post(&api, &s, decide, always(true, "adb")).await;
    assert_eq!(r.status, StatusCode::CONFLICT);

    // The next one does not wait, and no device hears of it.
    let mut heard = api.operator.follow_approvals();
    let r = ask(0, "five", "adb shell ls").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["message"]["approved"], true, "{}", r.body);
    assert_eq!(waiting().await, ["four", "three"]);
    assert!(
        heard.try_recv().is_ok() && heard.try_recv().is_err(),
        "once, when decided"
    );
    ask(0, "six", "adb shell ls; rm x").await;
    ask(1, "seven", "adb shell ls").await;
    assert_eq!(waiting().await, ["four", "seven", "six", "three"]);

    let rules = get(&api, &s, "/api/v1/admin/approval-rules").await.body;
    assert_eq!(rules.as_array().unwrap().len(), 1, "{rules}");
    assert_eq!(rules[0]["agent"], "tools:host-codex");
    assert_eq!(
        (&rules[0]["prefix"], &rules[0]["used"]),
        (&json!("adb"), &json!(2))
    );
    let uri = format!("/api/v1/admin/approval-rules/{}", rules[0]["id"]);
    assert_eq!(
        delete(&api, &s.read(), &uri).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        delete(&api, &s.write(), &uri).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        delete(&api, &s.write(), &uri).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ask(0, "eight", "adb shell ls").await.status,
        StatusCode::NO_CONTENT
    );

    let audit = get(&api, &s, "/api/v1/admin/audit").await.body;
    let of = |action: &str| {
        let all = audit.as_array().unwrap().iter();
        all.filter(|e| e["action"] == action)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(of("allow_rule_added")[0]["subject"], "tools:host-codex adb");
    assert_eq!(of("allow_rule_removed").len(), 1);
    let by: Vec<_> = of("tool_approved")
        .iter()
        .map(|e| e["actor"].clone())
        .collect();
    assert_eq!(
        by.iter().filter(|a| **a == json!("rule:adb")).count(),
        2,
        "{by:?}"
    );
}

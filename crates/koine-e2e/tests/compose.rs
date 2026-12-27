//! Checks the production compose file and broker/edge configuration keep
//! the hardening the deployment relies on. Uses `docker compose config`, so
//! anchors, overrides and variables are resolved exactly as Docker does.

use std::path::{Path, PathBuf};

use serde_json::Value;

fn deploy() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy")
}

fn compose_config() -> Value {
    compose_config_with(&[])
}

fn compose_config_with(env: &[(&str, &str)]) -> Value {
    compose_config_of(&["docker-compose.yml"], env)
}

fn compose_config_of(files: &[&str], env: &[(&str, &str)]) -> Value {
    let dir = deploy();
    // The secret files must exist for `config` to resolve them.
    let secrets = tempfile::tempdir().unwrap();
    let out = std::process::Command::new("docker")
        .arg("compose")
        .args(
            files
                .iter()
                .flat_map(|f| ["-f".into(), dir.join(f).into_os_string()]),
        )
        .args(["config", "--format", "json", "--no-path-resolution"])
        .env("KOINE_DOMAIN", "bus.example.com")
        .env("ACME_EMAIL", "ops@example.com")
        .env("RUSTFS_ACCESS_KEY", "a")
        .env("RUSTFS_SECRET_KEY", "b")
        .env_remove("KOINE_MQTT_MAX_OPEN_PER_IP")
        .env_remove("KOINE_MQTT_RATE_PER_MIN")
        .env_remove("KOINE_MQTT_RATE_BURST")
        .envs(env.iter().copied())
        .current_dir(secrets.path())
        .output()
        .expect("docker compose available");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn every_service_is_hardened() {
    let config = compose_config();
    let services = config["services"].as_object().unwrap();
    assert!(services.len() >= 5);
    for (name, s) in services {
        assert_eq!(
            s["cap_drop"],
            serde_json::json!(["ALL"]),
            "{name}: cap_drop"
        );
        assert!(
            s["security_opt"]
                .to_string()
                .contains("no-new-privileges:true"),
            "{name}: no-new-privileges"
        );
        assert_eq!(s["read_only"], true, "{name}: read_only");
        for key in ["mem_limit", "cpus", "pids_limit"] {
            assert!(!s[key].is_null(), "{name}: {key}");
        }
        assert!(s["network_mode"].is_null(), "{name}: network_mode");
        let ports = s["ports"].as_array().map_or(0, Vec::len);
        if name == "traefik" {
            assert_eq!(ports, 2, "traefik publishes 80 and 443");
            assert_eq!(s["cap_add"], serde_json::json!(["NET_BIND_SERVICE"]));
        } else {
            assert_eq!(ports, 0, "{name} must not publish ports");
            assert!(s["cap_add"].is_null(), "{name}: cap_add");
            assert!(
                s["networks"].get("edge").is_none(),
                "{name} must stay internal"
            );
        }
    }
}

#[test]
fn internal_network_and_trusted_proxy_match() {
    let config = compose_config();
    assert_eq!(config["networks"]["internal"]["internal"], true);
    let traefik_ip = config["services"]["traefik"]["networks"]["internal"]["ipv4_address"]
        .as_str()
        .unwrap();
    let trusted = config["services"]["koined"]["environment"]["KOINED_TRUSTED_PROXIES"]
        .as_str()
        .unwrap();
    assert_eq!(trusted, format!("{traefik_ip}/32"));
}

#[test]
fn only_notifications_give_koined_a_way_out() {
    let plain = &compose_config()["services"]["koined"];
    let networks = |k: &Value| {
        k["networks"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(networks(plain), ["internal"]);
    assert!(plain["environment"]["KOINED_FCM_KEY_FILE"].is_null());

    let config = compose_config_of(&["docker-compose.yml", "docker-compose.push.yml"], &[]);
    let push = &config["services"]["koined"];
    let mut on = networks(push);
    on.sort();
    assert_eq!(on, ["egress", "internal"]);
    assert_eq!(
        push["environment"]["KOINED_FCM_KEY_FILE"],
        "/run/secrets/fcm_key"
    );
    assert_eq!(push["secrets"].as_array().unwrap().len(), 5);
    assert_eq!(push["read_only"], true);
    assert!(push["ports"].is_null());
    for (name, s) in config["services"].as_object().unwrap() {
        assert!(
            name == "koined" || s["networks"].get("egress").is_none(),
            "{name} must not reach the Internet"
        );
    }
}

#[test]
fn edge_limits_mqtt_per_ip() {
    let dynamic = std::fs::read_to_string(deploy().join("traefik/dynamic/dynamic.yml")).unwrap();
    for needle in [
        "Path(`/mqtt`)",
        "middlewares: [mqtt-rate, mqtt-inflight]",
        "rateLimit:",
        "inFlightReq:",
        "sourceCriterion:\n          ipStrategy:\n            depth: 0",
        "url: http://mosquitto:9001",
    ] {
        assert!(dynamic.contains(needle), "dynamic.yml lacks {needle}");
    }
}

#[test]
fn the_panel_is_https_only_in_production() {
    let dynamic = std::fs::read_to_string(deploy().join("traefik/dynamic/dynamic.yml")).unwrap();
    for needle in [
        r#"middlewares: [panel-compress{{ if not (env "KOINE_DEV_CERT") }}, hsts{{ end }}]"#,
        "hsts:\n      headers:\n        stsSeconds: 31536000",
    ] {
        assert!(dynamic.contains(needle), "dynamic.yml lacks {needle}");
    }
}

#[test]
fn production_compose_passes_mqtt_limits_to_traefik() {
    let config = compose_config();
    let default = &config["services"]["traefik"]["environment"];
    assert_eq!(default["KOINE_MQTT_MAX_OPEN_PER_IP"], "10");
    assert_eq!(default["KOINE_MQTT_RATE_PER_MIN"], "20");
    assert_eq!(default["KOINE_MQTT_RATE_BURST"], "10");

    let limits = [
        ("KOINE_MQTT_MAX_OPEN_PER_IP", "15"),
        ("KOINE_MQTT_RATE_PER_MIN", "50"),
        ("KOINE_MQTT_RATE_BURST", "25"),
    ];
    let config = compose_config_with(&limits);
    let env = &config["services"]["traefik"]["environment"];
    for (name, limit) in limits {
        assert_eq!(env[name], limit);
    }
}

#[test]
fn mosquitto_sets_auth_and_resource_caps() {
    let conf = std::fs::read_to_string(deploy().join("mosquitto/mosquitto.conf")).unwrap();
    let settings: Vec<&str> = conf
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    for wanted in [
        "allow_anonymous false",
        "auth_opt_cache false",
        "memory_limit 192000000",
        "max_queued_bytes 4194304",
        "max_queued_messages 200",
        "max_packet_size 1048576",
        "max_inflight_messages 20",
        "max_connections 512",
        "persistent_client_expiration 7d",
    ] {
        assert!(
            settings.contains(&wanted),
            "mosquitto.conf lacks `{wanted}`"
        );
    }
}

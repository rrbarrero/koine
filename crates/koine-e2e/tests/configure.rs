//! `koine configure opencode` with the real `koine` binary and a temporary
//! `HOME`: what it leaves in OpenCode's configuration, and, when OpenCode
//! 2.1.2 or later is on the `PATH`, that `opencode serve` loads it.
//!
//! ```sh
//! make test-e2e
//! ```

#[allow(dead_code)]
mod common;

use common::koine_bin;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;

/// Variables that move OpenCode's configuration directory.
const MOVERS: [&str; 2] = ["OPENCODE_CONFIG_DIR", "XDG_CONFIG_HOME"];

/// The block `configure` prints for the MCP server.
const MCP_BLOCK: &str = r#""mcp": {
  "servers": {
    "koine": {
      "type": "local",
      "command": [
        "koine",
        "bridge",
        "--target",
        "opencode",
        "--project"
      ],
      "codemode": false
    }
  }
}"#;

/// The block `configure` prints for the idle timeout.
const IDLE_BLOCK: &str = r#""experimental": {
  "location_idle_timeout": false
}"#;

/// `koine configure opencode` with `home` as `HOME`, plus `env`.
fn configure(home: &Path, env: &[(&str, &Path)]) -> Output {
    let mut cmd = Command::new(koine_bin());
    cmd.args(["configure", "opencode"])
        .env("HOME", home)
        .env_remove("KOINE_CONFIG_DIR")
        .stdin(Stdio::null());
    for name in MOVERS {
        cmd.env_remove(name);
    }
    for (name, value) in env {
        cmd.env(name, value);
    }
    let out = cmd.output().expect("run koine (make test-e2e builds it)");
    assert!(
        out.status.success(),
        "koine configure opencode failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn read(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn expected_config() -> Value {
    json!({
        "mcp": { "servers": { "koine": {
            "type": "local",
            "command": ["koine", "bridge", "--target", "opencode", "--project"],
            "codemode": false,
        } } },
        "experimental": { "location_idle_timeout": false },
    })
}

#[test]
#[ignore = "needs the koine binary (make test-e2e)"]
fn without_a_config_it_creates_opencode_json() {
    let home = TempDir::new().unwrap();
    let file = home.path().join(".config/opencode/opencode.json");

    let out = stdout(&configure(home.path(), &[]));

    assert_eq!(read(&file), expected_config());
    assert!(out.contains(&format!("Added the koine MCP server to {}", file.display())));
    assert!(out.contains(&format!(
        "Set experimental.location_idle_timeout to false in {}",
        file.display()
    )));
    // Running it again changes nothing.
    let again = stdout(&configure(home.path(), &[]));
    assert!(again.contains("The koine MCP server is already configured"));
    assert!(again.contains("OpenCode already keeps the bridge running in idle directories"));
    assert_eq!(read(&file), expected_config());
}

#[test]
#[ignore = "needs the koine binary (make test-e2e)"]
fn a_commented_jsonc_is_left_alone_and_the_blocks_are_printed() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(".config/opencode");
    std::fs::create_dir_all(&dir).unwrap();
    let jsonc = dir.join("opencode.jsonc");
    let original = "{\n  // the user's theme\n  \"theme\": \"dark\",\n}\n";
    std::fs::write(&jsonc, original).unwrap();

    let out = stdout(&configure(home.path(), &[]));

    assert_eq!(std::fs::read_to_string(&jsonc).unwrap(), original);
    assert!(!dir.join("opencode.json").exists());
    let by_hand = format!(
        "{} has comments or trailing commas, which koine does not rewrite. \
         Add this by hand at the top level of the object:\n\n",
        jsonc.display()
    );
    assert!(
        out.contains(&format!("{by_hand}{MCP_BLOCK}\n")),
        "MCP block: {out}"
    );
    assert!(
        out.contains(&format!("{by_hand}{IDLE_BLOCK}\n")),
        "idle block: {out}"
    );
}

#[test]
#[ignore = "needs the koine binary (make test-e2e)"]
fn opencode_config_dir_is_where_it_writes() {
    let home = TempDir::new().unwrap();
    let elsewhere = TempDir::new().unwrap();
    let dir = elsewhere.path().join("oc");

    configure(home.path(), &[("OPENCODE_CONFIG_DIR", &dir)]);

    assert_eq!(read(&dir.join("opencode.json")), expected_config());
    assert!(!home.path().join(".config/opencode").exists());
}

/// `opencode` on the `PATH`, if it is 2.1.2 or later.
fn opencode() -> Result<PathBuf, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let bin = std::env::split_paths(&path)
        .map(|d| d.join("opencode"))
        .find(|p| p.is_file())
        .ok_or("opencode is not on the PATH")?;
    let out = Command::new(&bin)
        .arg("--version")
        .output()
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let version: Vec<u32> = text
        .split_whitespace()
        .last()
        .unwrap_or_default()
        .trim_start_matches('v')
        .split('.')
        .map_while(|n| n.parse().ok())
        .collect();
    if version.len() == 3 && version >= vec![2, 1, 2] {
        Ok(bin)
    } else {
        Err(format!("{} is {}; needs 2.1.2", bin.display(), text.trim()))
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test]
#[ignore = "needs the koine binary (make test-e2e)"]
async fn opencode_serve_loads_the_koine_mcp_server() {
    let bin = match opencode() {
        Ok(bin) => bin,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    configure(home.path(), &[]);
    let file = home.path().join(".config/opencode/opencode.json");

    // `koine` first on the PATH, so OpenCode starts the binary under test.
    let koine_dir = koine_bin().parent().unwrap().to_owned();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(koine_dir).chain(std::env::split_paths(&path)))
        .unwrap();
    let port = free_port();
    let password = uuid::Uuid::new_v4().simple().to_string();
    let mut cmd = tokio::process::Command::new(&bin);
    cmd.args([
        "serve",
        "--hostname",
        "127.0.0.1",
        "--port",
        &port.to_string(),
    ])
    .current_dir(project.path())
    .env("HOME", home.path())
    .env("PATH", path)
    .env("OPENCODE_SERVER_PASSWORD", &password)
    .env("OPENCODE_DISABLE_AUTOUPDATE", "1")
    .env("OPENCODE_DISABLE_MODELS_FETCH", "1")
    .env_remove("KOINE_CONFIG_DIR")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    for name in MOVERS
        .iter()
        .chain(&["XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"])
    {
        cmd.env_remove(name);
    }
    let mut server = cmd.spawn().unwrap();

    koine::adapters::tls::install_crypto_provider();
    let http = reqwest::Client::new();
    let get = |route: &str| {
        http.get(format!("http://127.0.0.1:{port}/api/{route}"))
            .basic_auth("opencode", Some(&password))
            .timeout(Duration::from_secs(5))
            .send()
    };
    // The MCP server leaves "pending" once OpenCode has started it.
    let mut koine = Value::Null;
    for _ in 0..120 {
        if let Ok(r) = get("mcp").await
            && let Ok(body) = r.json::<Value>().await
            && let Some(entry) = body["data"]
                .as_array()
                .and_then(|a| a.iter().find(|s| s["name"] == "koine"))
            && entry["status"]["status"] != "pending"
        {
            koine = entry.clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let config: Value = get("config").await.unwrap().json().await.unwrap();
    server.kill().await.unwrap();

    // OpenCode ran `koine bridge --target opencode`: with no machine
    // profile under this HOME it exits, saying so.
    assert_eq!(koine["status"]["status"], "failed", "{koine}");
    let error = koine["status"]["error"].as_str().unwrap_or_default();
    assert!(error.contains("no koine agent for opencode"), "{koine}");
    // And read the file koine wrote, idle timeout included.
    let doc = config
        .as_array()
        .and_then(|a| {
            a.iter().find(|d| {
                d["path"]
                    .as_str()
                    .and_then(|p| Path::new(p).canonicalize().ok())
                    == file.canonicalize().ok()
            })
        })
        .unwrap_or_else(|| panic!("{} not loaded: {config}", file.display()));
    assert_eq!(doc["info"], expected_config());
}

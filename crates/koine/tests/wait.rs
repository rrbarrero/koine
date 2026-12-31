//! `koine wait` against a real `koine bridge` process on an embedded broker,
//! up to killing the bridge with no warning.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::time::{Duration, Instant};

use koine_protocol::{AgentId, Envelope, MessageId, Topics};
use rumqttc::{Client, MqttOptions, QoS};
use serde_json::{Value, json};

const AGENT: &str = "default/me";

/// Starts an in-process broker and returns its port.
fn broker() -> u16 {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config: rumqttd::Config = serde_json::from_value(json!({
        "id": 0,
        "router": { "max_connections": 100, "max_outgoing_packet_count": 200,
                    "max_segment_size": 104_857_600, "max_segment_count": 10 },
        "v4": { "1": {
            "name": "v4-1", "listen": format!("127.0.0.1:{port}"), "next_connection_delay_ms": 1,
            "connections": { "connection_timeout_ms": 60000, "max_payload_size": 1_048_576,
                             "max_inflight_count": 100, "dynamic_filters": true }
        }}
    }))
    .unwrap();
    std::thread::spawn(move || {
        let _ = rumqttd::Broker::new(config).start();
    });
    for _ in 0..200 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return port;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("broker did not start");
}

fn koine(home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_koine"));
    cmd.args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .current_dir(home)
        .stderr(Stdio::piped())
        .stdout(Stdio::piped());
    cmd
}

struct Bridge {
    process: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    instructions: String,
}

impl Bridge {
    fn start(home: &Path, port: u16) -> Self {
        let url = format!("mqtt://127.0.0.1:{port}");
        let mut process = koine(
            home,
            &[
                "bridge",
                "--target",
                "claude",
                "--id",
                "me",
                "--broker",
                &url,
                "--no-quota",
            ],
        )
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
        let mut bridge = Self {
            stdin: process.stdin.take().unwrap(),
            stdout: BufReader::new(process.stdout.take().unwrap()),
            process,
            instructions: String::new(),
        };
        let hello = bridge.call(
            "initialize",
            &json!({ "protocolVersion": "2025-06-18", "capabilities": {},
                     "clientInfo": { "name": "test", "version": "0" } }),
        );
        bridge.instructions = hello["instructions"].as_str().unwrap().to_owned();
        bridge.write(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        bridge
    }

    fn write(&mut self, message: &Value) {
        writeln!(self.stdin, "{message}").unwrap();
    }

    fn call(&mut self, method: &str, params: &Value) -> Value {
        self.write(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }));
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).unwrap() > 0, "bridge gone");
            let mut answer: Value = serde_json::from_str(&line).unwrap();
            // Skips the channel notifications.
            if answer["id"] == 1 {
                return answer["result"].take();
            }
        }
    }

    fn inbox(&mut self) -> String {
        self.call("tools/call", &json!({ "name": "inbox", "arguments": {} }))
            .to_string()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn send(port: u16, id: &str, text: &str) {
    let mut options = MqttOptions::new(format!("bob-{id}"), "127.0.0.1", port);
    options.set_keep_alive(Duration::from_secs(5));
    let (client, mut events) = Client::new(options, 10);
    let me = AgentId::parse("me").unwrap();
    let env = Envelope {
        id: MessageId::parse(id).unwrap(),
        from: AgentId::parse("bob").unwrap(),
        to: Some(me.clone()),
        group: None,
        wake: false,
        fyi: false,
        for_user: None,
        launch: None,
        text: text.into(),
        in_reply_to: None,
        hops: 0,
        sent_at: chrono::Utc::now(),
        attachments: Vec::new(),
        signature: None,
    };
    let topic = Topics::new("default".parse().unwrap()).inbox(&me);
    client
        .publish(
            topic,
            QoS::AtLeastOnce,
            false,
            serde_json::to_vec(&env).unwrap(),
        )
        .unwrap();
    for event in events.iter() {
        if let rumqttc::Event::Incoming(rumqttc::Packet::PubAck(_)) = event.unwrap() {
            return;
        }
    }
}

fn waiting(home: &Path, extra: &[&str]) -> Child {
    let mut args = vec!["wait", "--agent", AGENT];
    args.extend(extra);
    koine(home, &args).spawn().unwrap()
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap()
}

#[test]
fn it_wakes_for_a_message_and_notices_a_killed_bridge() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let port = broker();
    let mut bridge = Bridge::start(home, port);
    assert!(
        bridge
            .instructions
            .contains("`koine wait --agent default/me`"),
        "{}",
        bridge.instructions
    );
    let quiet = waiting(home, &["--timeout", "1"])
        .wait_with_output()
        .unwrap();
    assert_eq!(code(&quiet), 4, "{quiet:?}");

    // A message ends it, with who wrote it and not what.
    let wait = waiting(home, &[]);
    std::thread::sleep(Duration::from_millis(300));
    send(port, "m1", "very private text");
    let woken = wait.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&woken.stdout).into_owned();
    assert_eq!(code(&woken), 0, "{woken:?}");
    assert!(
        said.starts_with("1 unread koine message for default:me, from bob"),
        "{said}"
    );
    assert!(!said.contains("private"), "{said}");

    // Until inbox returns it, and no longer.
    let again = waiting(home, &[]).wait_with_output().unwrap();
    assert_eq!(code(&again), 0);
    assert!(bridge.inbox().contains("very private text"));
    let read = waiting(home, &["--timeout", "1"])
        .wait_with_output()
        .unwrap();
    assert_eq!(code(&read), 4, "{read:?}");

    // SIGKILL: nothing is cleaned up.
    let wait = waiting(home, &[]);
    std::thread::sleep(Duration::from_millis(300));
    let killed = Instant::now();
    drop(bridge);
    let gone = wait.wait_with_output().unwrap();
    assert_eq!(code(&gone), 3, "{gone:?}");
    assert!(killed.elapsed() < Duration::from_secs(20));
    let why = String::from_utf8_lossy(&gone.stderr).into_owned();
    assert!(
        why.contains("no running bridge") && why.contains("restart it"),
        "{why}"
    );
}

/// The reminder to run `koine wait` again, told apart from the instructions.
const STOPPED: &str = "`koine wait` is not running";

/// Until `inbox` reminds of `koine wait`, or no longer does.
fn until_reminded(bridge: &mut Bridge, reminded: bool) {
    let started = Instant::now();
    while bridge.inbox().contains(STOPPED) != reminded {
        assert!(started.elapsed() < Duration::from_secs(10), "{reminded}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_bridge_reminds_of_a_wait_that_ended_or_was_killed() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    // With no bridge, a short timeout does not pass for an agent in silence.
    let nobody = waiting(home, &["--timeout", "1"])
        .wait_with_output()
        .unwrap();
    assert_eq!(code(&nobody), 3, "{nobody:?}");

    let mut bridge = Bridge::start(home, broker());
    assert!(!bridge.inbox().contains(STOPPED), "never used");
    // Over before the bridge looks.
    let brief = waiting(home, &["--timeout", "1"])
        .wait_with_output()
        .unwrap();
    assert_eq!(code(&brief), 4, "{brief:?}");
    until_reminded(&mut bridge, true);

    let kill = |mut wait: Child| {
        wait.kill().unwrap();
        wait.wait().unwrap();
    };
    let (one, two) = (waiting(home, &[]), waiting(home, &[]));
    until_reminded(&mut bridge, false);
    // Both had time to start.
    std::thread::sleep(Duration::from_millis(500));
    kill(one);
    assert!(!bridge.inbox().contains(STOPPED), "the other one runs");
    kill(two);
    until_reminded(&mut bridge, true);
}

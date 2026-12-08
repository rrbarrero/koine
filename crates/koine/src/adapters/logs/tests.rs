use std::io::Write;

use koine_protocol::{AgentId, AgentIdentity, LastFailure, Namespace};

use super::*;

fn identity() -> AgentIdentity {
    AgentIdentity::new(
        Namespace::parse("team").unwrap(),
        AgentId::parse("mac-agy-x").unwrap(),
    )
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn paths_sit_under_logs_by_namespace_and_agent() {
    let state = Path::new("/s");
    assert_eq!(
        log_file(state, &identity()),
        Path::new("/s/logs/team/mac-agy-x.log")
    );
    assert_eq!(
        failure_file(state, &identity()),
        Path::new("/s/logs/team/mac-agy-x.last-failure.json")
    );
}

#[test]
fn rotation_keeps_a_bounded_number_of_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("logs/team/a.log");
    let mut file = RotatingFile::open(&path, 100, 3).unwrap();
    for i in 0..20 {
        writeln!(file, "line {i:02} {}", "x".repeat(40)).unwrap();
    }
    let mut names: Vec<_> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["a.log", "a.log.1", "a.log.2"]);
    for name in &names {
        let len = fs::metadata(path.parent().unwrap().join(name))
            .unwrap()
            .len();
        assert!(len <= 100, "{name} has {len} bytes");
    }
    // Two lines fit in each file: the newest two are in the current one.
    let current = fs::read_to_string(&path).unwrap();
    assert!(current.starts_with("line 18") && current.contains("line 19"));
    assert!(
        fs::read_to_string(path.with_extension("log.1"))
            .unwrap()
            .starts_with("line 16")
    );
}

#[test]
fn reopening_continues_the_size_count() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.log");
    fs::write(&path, "y".repeat(90)).unwrap();
    let mut file = RotatingFile::open(&path, 100, 2).unwrap();
    writeln!(file, "{}", "z".repeat(20)).unwrap();
    assert_eq!(
        fs::read_to_string(path.with_extension("log.1"))
            .unwrap()
            .len(),
        90
    );
    assert_eq!(fs::read_to_string(&path).unwrap().len(), 21);
}

#[cfg(unix)]
#[test]
fn log_and_failure_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    // A directory and a file made wider beforehand are narrowed.
    fs::create_dir_all(state.join("logs/team")).unwrap();
    fs::set_permissions(state.join("logs"), fs::Permissions::from_mode(0o755)).unwrap();
    let log = log_file(state, &identity());
    fs::write(&log, "old\n").unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o644)).unwrap();

    let journal = Journal::default();
    journal.attach(state, &identity());
    journal.finish(&Err(anyhow::anyhow!("boom")), Utc::now());
    let mut sink = journal.sink().make_writer();
    sink.write_all(b"after\n").unwrap();

    assert_eq!(mode(&state.join("logs")), 0o700);
    assert_eq!(mode(&state.join("logs/team")), 0o700);
    assert_eq!(mode(&log), 0o600);
    assert_eq!(mode(&failure_file(state, &identity())), 0o600);
    assert_eq!(fs::read_to_string(&log).unwrap(), "old\nafter\n");
}

#[test]
fn a_failed_run_is_recorded_and_a_clean_one_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let at: DateTime<Utc> = "2026-12-07T09:30:00Z".parse().unwrap();

    let first = Journal::default();
    assert!(first.attach(state, &identity()).is_none());
    let error =
        anyhow::anyhow!("connection closed: initialize request").context("MCP handshake failed");
    first.finish(&Err(error), at);

    let second = Journal::default();
    let previous = second.attach(state, &identity()).expect("recorded");
    assert_eq!(previous.at, at);
    assert_eq!(
        previous.error,
        "MCP handshake failed: connection closed: initialize request"
    );
    second.finish(&Ok(()), Utc::now());
    assert!(!failure_file(state, &identity()).exists());

    let third = Journal::default();
    assert!(third.attach(state, &identity()).is_none());
}

#[test]
fn finish_before_attach_writes_nothing() {
    let journal = Journal::default();
    journal.finish(&Err(anyhow::anyhow!("no profile")), Utc::now());
    let mut sink = journal.sink().make_writer();
    sink.write_all(b"dropped\n").unwrap();
}

#[test]
fn a_damaged_record_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.last-failure.json");
    fs::write(&path, "not json").unwrap();
    assert!(read_failure(&path).is_none());
}

#[test]
fn sanitize_removes_secrets_and_shortens() {
    let text = "broker mqtts://team:dev:koi_abc.def@bus.example.org:8883/mqtt refused\n\
                token koi_AbCdEf.123456 key ed25519:QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo0123456789 \
                in /srv/rr/.config/koine/profiles/team/dev.toml (rmcp-macros 3.12.1)";
    let clean = sanitize(text, Some("/srv/rr"));
    assert_eq!(
        clean,
        "broker mqtts://***@bus.example.org:8883/mqtt refused token [redacted] key \
         ed25519:[redacted] in ~/.config/koine/profiles/team/dev.toml (rmcp-macros 3.12.1)"
    );
    let long = sanitize(&"word ".repeat(200), None);
    assert_eq!(long.chars().count(), LastFailure::MAX_ERROR_CHARS);
    assert!(long.ends_with('…'));
}

//! `koine status`: for each enrolled profile, checks the API, the broker
//! login, the agent's card, whether its bridge is running and whether the
//! card carries the profile's signing key. Probes use a probe client id,
//! so a running bridge is never disconnected.

use std::io::Write;
use std::time::Duration;

use koine_protocol::{AgentCard, LastFailure, Topics};

use crate::adapters::logs;
use crate::adapters::mqtt::{self, BrokerUrl, Connection};
use crate::adapters::profiles::{Profile, ProfileDir, ProfileRef};
use crate::adapters::tls;

/// Longest wait for each network check.
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

/// Outcome of one check line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Fine.
    Ok,
    /// Informative, not a failure (e.g. the bridge is not running).
    Info,
    /// Broken.
    Fail,
}

impl Mark {
    fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok  ",
            Self::Info => "--  ",
            Self::Fail => "FAIL",
        }
    }
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// What was checked.
    pub what: &'static str,
    /// Result.
    pub mark: Mark,
    /// Details.
    pub detail: String,
}

fn line(what: &'static str, mark: Mark, detail: impl Into<String>) -> Line {
    Line {
        what,
        mark,
        detail: detail.into(),
    }
}

/// What the broker showed about the agent.
pub struct BrokerView {
    /// Every card of the namespace.
    pub cards: Vec<AgentCard>,
    /// Whether the agent's bridge answered a liveness probe.
    pub alive: bool,
}

/// Turns the raw observations into report lines (pure, for tests).
pub fn assess(
    profile: &Profile,
    api: Result<(), String>,
    broker: Result<BrokerView, String>,
    key: Result<koine_protocol::PublicKey, String>,
) -> Vec<Line> {
    let mut out = vec![match api {
        Ok(()) => line("api", Mark::Ok, profile.api_url.clone()),
        Err(e) => line("api", Mark::Fail, format!("{}: {e}", profile.api_url)),
    }];
    let view = match broker {
        Ok(v) => v,
        Err(e) => {
            out.push(line(
                "broker",
                Mark::Fail,
                format!("{}: {e}", profile.broker_url),
            ));
            return out;
        }
    };
    let online = view.cards.iter().filter(|c| c.online).count();
    out.push(line(
        "broker",
        Mark::Ok,
        format!(
            "{}: logged in, {} agents in {} ({online} online)",
            profile.broker_url,
            view.cards.len(),
            profile.namespace
        ),
    ));
    let card = view.cards.iter().find(|c| c.id == profile.agent_id);
    out.push(match card {
        Some(c) => line(
            "card",
            Mark::Ok,
            format!(
                "{}, alias {}, {} on {} ({}), version {}",
                if c.online { "online" } else { "offline" },
                c.alias.as_ref().map_or("-", |a| a.as_str()),
                c.kind.as_str(),
                c.host,
                c.cwd,
                c.version
            ),
        ),
        None => line("card", Mark::Info, "no card yet: the bridge has not run"),
    });
    out.push(if view.alive {
        line("bridge", Mark::Ok, "running (answered a liveness probe)")
    } else {
        line("bridge", Mark::Info, "not running")
    });
    out.push(match (key, card.and_then(|c| c.public_key.as_ref())) {
        (Err(e), _) => line("signing", Mark::Fail, e),
        (Ok(_), None) => line("signing", Mark::Info, "the card has no key yet"),
        (Ok(k), Some(c)) if &k == c => line("signing", Mark::Ok, "the card carries this key"),
        (Ok(_), Some(_)) => line(
            "signing",
            Mark::Fail,
            "the card carries a different key (another machine uses this id?)",
        ),
    });
    out
}

async fn check_api(http: &reqwest::Client, api_url: &str) -> Result<(), String> {
    let base = reqwest::Url::parse(api_url).map_err(|e| e.to_string())?;
    let url = base.join("/healthz").map_err(|e| e.to_string())?;
    let resp = http.get(url).send().await.map_err(|e| format!("{e:#}"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("HTTP {}", resp.status().as_u16()))
    }
}

async fn check_broker(conn: &Connection, r: &ProfileRef) -> Result<BrokerView, String> {
    let topics = Topics::new(r.namespace.clone());
    let identity = r.identity();
    let cards = tokio::time::timeout(CHECK_TIMEOUT, mqtt::read_cards(conn, &topics, &identity))
        .await
        .map_err(|_| "no answer".to_owned())?
        .map_err(|e| format!("{e:#}"))?;
    let alive = tokio::time::timeout(CHECK_TIMEOUT, mqtt::is_alive(conn, &topics, &identity))
        .await
        .is_ok_and(|r| r.unwrap_or(false));
    Ok(BrokerView { cards, alive })
}

/// Checks one profile over the network.
pub async fn check(dirs: &ProfileDir, r: &ProfileRef) -> Vec<Line> {
    let profile = match dirs.load(r) {
        Ok(p) => p,
        Err(e) => return vec![line("profile", Mark::Fail, format!("{e:#}"))],
    };
    let mut lines = vec![line(
        "profile",
        Mark::Ok,
        dirs.profile_path(r).display().to_string(),
    )];
    let tls_config = match tls::client_config(profile.ca_cert.as_deref()) {
        Ok(t) => t,
        Err(e) => {
            lines.push(line("tls", Mark::Fail, format!("{e:#}")));
            return lines;
        }
    };
    let api = match tls::http_client(&tls_config, CHECK_TIMEOUT) {
        Ok(http) => check_api(&http, &profile.api_url).await,
        Err(e) => Err(format!("{e:#}")),
    };
    let broker = match BrokerUrl::parse(&profile.broker_url, false) {
        Ok(url) => {
            let conn = Connection {
                url,
                credentials: Some((profile.username.clone(), profile.token())),
                tls: tls_config,
            };
            check_broker(&conn, r).await
        }
        Err(e) => Err(format!("{e:#}")),
    };
    let key = profile
        .signing_key()
        .map(|k| k.public_key())
        .map_err(|e| format!("{e:#}"));
    lines.extend(assess(&profile, api, broker, key));
    let failure = crate::adapters::quota::default_state_dir()
        .and_then(|dir| logs::read_failure(&logs::failure_file(&dir, &r.identity())));
    lines.extend(last_exit(failure.as_ref()));
    lines
}

/// The line for the bridge's last failed run, if one is recorded. It is
/// informative: a later run may be working, and a clean end clears it.
pub fn last_exit(failure: Option<&LastFailure>) -> Option<Line> {
    failure.map(|f| {
        line(
            "last exit",
            Mark::Info,
            format!("{}: {}", f.at.format("%Y-%m-%d %H:%M UTC"), f.error),
        )
    })
}

/// Runs `koine status`. Returns whether every check passed.
pub async fn run(
    dirs: &ProfileDir,
    only: Option<&ProfileRef>,
    out: &mut dyn Write,
) -> anyhow::Result<bool> {
    let profiles = match only {
        Some(r) => vec![r.clone()],
        None => dirs.list()?,
    };
    if profiles.is_empty() {
        writeln!(
            out,
            "No profiles in {}. Enroll with `koine init`.",
            dirs.root().display()
        )?;
        return Ok(false);
    }
    let mut all_ok = true;
    for r in profiles {
        writeln!(out, "{r}")?;
        for l in check(dirs, &r).await {
            all_ok &= l.mark != Mark::Fail;
            writeln!(out, "  {} {:<8} {}", l.mark.label(), l.what, l.detail)?;
        }
    }
    Ok(all_ok)
}

#[cfg(test)]
mod tests {
    use koine_protocol::{AgentId, AgentKind, SigningKey};

    use super::*;

    fn profile() -> Profile {
        Profile {
            namespace: koine_protocol::Namespace::parse("team").unwrap(),
            agent_id: AgentId::parse("dev").unwrap(),
            username: "team:dev".into(),
            client_id: "team:dev".into(),
            token: "koi_x.y".into(),
            broker_url: "wss://bus/mqtt".into(),
            api_url: "https://bus".into(),
            private_key_path: "/k".into(),
            ca_cert: None,
            target: "codex".into(),
        }
    }

    fn card(id: &str, online: bool, key: Option<&SigningKey>) -> AgentCard {
        AgentCard {
            id: AgentId::parse(id).unwrap(),
            alias: None,
            namespace: koine_protocol::Namespace::parse("team").unwrap(),
            kind: AgentKind::Codex,
            host: "h".into(),
            cwd: "/w".into(),
            description: String::new(),
            online,
            since: chrono::DateTime::UNIX_EPOCH,
            version: "1".into(),
            public_key: key.map(SigningKey::public_key),
            wake: false,
            group_modes: false,
            norms: false,
            for_user: false,
            prompts: false,
            approvals: Vec::new(),
            launcher: None,
            quota: None,
            os: None,
            arch: None,
            last_failure: None,
            quota_pause: None,
            watches: Vec::new(),
        }
    }

    fn marks(lines: &[Line]) -> Vec<(&str, Mark)> {
        lines.iter().map(|l| (l.what, l.mark)).collect()
    }

    #[test]
    fn a_running_enrolled_agent_is_all_ok() {
        let key = SigningKey::from_bytes(&[1; 32]);
        let view = BrokerView {
            cards: vec![card("dev", true, Some(&key)), card("other", false, None)],
            alive: true,
        };
        let lines = assess(&profile(), Ok(()), Ok(view), Ok(key.public_key()));
        assert_eq!(
            marks(&lines),
            [
                ("api", Mark::Ok),
                ("broker", Mark::Ok),
                ("card", Mark::Ok),
                ("bridge", Mark::Ok),
                ("signing", Mark::Ok)
            ]
        );
        assert!(lines[1].detail.contains("2 agents in team (1 online)"));
    }

    #[test]
    fn a_fresh_profile_is_informative_not_failing() {
        let key = SigningKey::from_bytes(&[1; 32]);
        let view = BrokerView {
            cards: vec![],
            alive: false,
        };
        let lines = assess(&profile(), Ok(()), Ok(view), Ok(key.public_key()));
        assert!(lines.iter().all(|l| l.mark != Mark::Fail), "{lines:?}");
    }

    #[test]
    fn failures_are_reported() {
        let key = SigningKey::from_bytes(&[1; 32]);
        let other = SigningKey::from_bytes(&[2; 32]);
        let view = BrokerView {
            cards: vec![card("dev", true, Some(&other))],
            alive: true,
        };
        let lines = assess(
            &profile(),
            Err("HTTP 502".into()),
            Ok(view),
            Ok(key.public_key()),
        );
        assert_eq!(lines[0].mark, Mark::Fail);
        assert_eq!(lines.last().unwrap().mark, Mark::Fail, "different key");
        let lines = assess(
            &profile(),
            Ok(()),
            Err("connection refused".into()),
            Ok(key.public_key()),
        );
        assert_eq!(marks(&lines), [("api", Mark::Ok), ("broker", Mark::Fail)]);
    }

    #[test]
    fn last_exit_shows_a_recorded_failure() {
        assert!(last_exit(None).is_none());
        let failure = LastFailure {
            at: "2026-12-07T09:30:00Z".parse().unwrap(),
            error: "MCP handshake failed: connection closed".into(),
        };
        let l = last_exit(Some(&failure)).unwrap();
        assert_eq!(l.mark, Mark::Info);
        assert_eq!(
            l.detail,
            "2026-12-07 09:30 UTC: MCP handshake failed: connection closed"
        );
    }
}

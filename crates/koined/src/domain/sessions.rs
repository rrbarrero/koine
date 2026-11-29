//! Registry of the MQTT sessions each identity has authenticated, so ACL
//! checks can refuse anything from a revoked or outdated session, and
//! revocation knows which client ids to disconnect.
//!
//! Mosquitto does not report disconnections to the auth backend, so probe
//! sessions carry a TTL, and a main session is replaced on every CONNECT.

use std::collections::{HashMap, VecDeque};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::{AgentIdentity, ProbeClientId};

use super::acl::Role;

/// Most probe sessions alive at once per identity.
pub const MAX_PROBES: usize = 4;

/// Lifetime of a probe session.
pub const PROBE_TTL: Duration = Duration::seconds(30);

/// Role of `client_id` for `identity`, or `None` if the client id belongs
/// to someone else (which must be refused at CONNECT).
pub fn classify(identity: &AgentIdentity, client_id: &str) -> Option<Role> {
    if client_id == identity.to_string() {
        return Some(Role::Main);
    }
    ProbeClientId::parse(client_id)
        .ok()
        .filter(|p| p.identity() == identity)
        .map(|_| Role::Probe)
}

#[derive(Debug, Clone)]
struct ProbeSession {
    client_id: String,
    generation: u64,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, Default)]
struct Entry {
    main: Option<(String, u64)>,
    probes: VecDeque<ProbeSession>,
}

/// Sessions per identity.
#[derive(Debug, Default)]
pub struct SessionRegistry {
    entries: HashMap<AgentIdentity, Entry>,
}

impl SessionRegistry {
    /// Records the main session authenticated with `generation`.
    pub fn register_main(&mut self, identity: &AgentIdentity, client_id: &str, generation: u64) {
        self.entries.entry(identity.clone()).or_default().main =
            Some((client_id.to_owned(), generation));
    }

    /// Records a probe session. Expired probes are dropped first; if
    /// [`MAX_PROBES`] are still alive, the oldest is evicted. Returns the
    /// client ids that lost their session and must be disconnected.
    pub fn register_probe(
        &mut self,
        identity: &AgentIdentity,
        client_id: &str,
        generation: u64,
        now: DateTime<Utc>,
    ) -> Vec<String> {
        let entry = self.entries.entry(identity.clone()).or_default();
        let mut gone = Vec::new();
        entry.probes.retain(|p| {
            let keep = p.expires_at > now && p.client_id != client_id;
            if !keep && p.client_id != client_id {
                gone.push(p.client_id.clone());
            }
            keep
        });
        while entry.probes.len() >= MAX_PROBES {
            if let Some(oldest) = entry.probes.pop_front() {
                gone.push(oldest.client_id);
            }
        }
        entry.probes.push_back(ProbeSession {
            client_id: client_id.to_owned(),
            generation,
            expires_at: now + PROBE_TTL,
        });
        gone
    }

    /// Whether `client_id` holds a live session of `identity` authenticated
    /// with the current `generation`.
    pub fn is_active(
        &self,
        identity: &AgentIdentity,
        client_id: &str,
        generation: u64,
        now: DateTime<Utc>,
    ) -> bool {
        let Some(entry) = self.entries.get(identity) else {
            return false;
        };
        let main = entry
            .main
            .as_ref()
            .is_some_and(|(id, g)| id == client_id && *g == generation);
        main || entry
            .probes
            .iter()
            .any(|p| p.client_id == client_id && p.generation == generation && p.expires_at > now)
    }

    /// Removes expired probes and returns their client ids.
    pub fn sweep(&mut self, now: DateTime<Utc>) -> Vec<String> {
        let mut gone = Vec::new();
        for entry in self.entries.values_mut() {
            entry.probes.retain(|p| {
                let alive = p.expires_at > now;
                if !alive {
                    gone.push(p.client_id.clone());
                }
                alive
            });
        }
        gone
    }

    /// Forgets every session of `identity` and returns their client ids.
    pub fn drain(&mut self, identity: &AgentIdentity) -> Vec<String> {
        let Some(entry) = self.entries.remove(identity) else {
            return Vec::new();
        };
        entry
            .main
            .map(|(id, _)| id)
            .into_iter()
            .chain(entry.probes.into_iter().map(|p| p.client_id))
            .collect()
    }

    /// Number of live probe sessions of `identity` (for tests and metrics).
    pub fn probe_count(&self, identity: &AgentIdentity) -> usize {
        self.entries.get(identity).map_or(0, |e| e.probes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> AgentIdentity {
        AgentIdentity::parse("ns:a").unwrap()
    }

    fn probe(n: u32) -> String {
        ProbeClientId::new(me(), n).to_string()
    }

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + Duration::seconds(secs)
    }

    #[test]
    fn classify_binds_client_ids_to_the_username() {
        assert_eq!(classify(&me(), "ns:a"), Some(Role::Main));
        assert_eq!(classify(&me(), "ns:a:probe:deadbeef"), Some(Role::Probe));
        for foreign in [
            "ns:b",
            "ns:b:probe:deadbeef",
            "other:a",
            "ns:a:probe:xyz",
            "ns:a-probe-deadbeef",
            "",
        ] {
            assert_eq!(classify(&me(), foreign), None, "{foreign}");
        }
    }

    #[test]
    fn main_session_is_bound_to_its_generation() {
        let mut r = SessionRegistry::default();
        r.register_main(&me(), "ns:a", 1);
        assert!(r.is_active(&me(), "ns:a", 1, at(0)));
        assert!(!r.is_active(&me(), "ns:a", 2, at(0)), "outdated generation");
        assert!(!r.is_active(&me(), "ns:b", 1, at(0)));
    }

    #[test]
    fn sequential_probes_never_run_out_of_slots() {
        let mut r = SessionRegistry::default();
        for n in 0..6 {
            // Each new probe arrives after the previous one expired.
            let gone = r.register_probe(&me(), &probe(n), 1, at(i64::from(n) * 31));
            assert!(gone.len() <= 1);
            assert!(r.is_active(&me(), &probe(n), 1, at(i64::from(n) * 31)));
        }
        assert_eq!(r.probe_count(&me()), 1);
    }

    #[test]
    fn a_fifth_concurrent_probe_evicts_the_oldest() {
        let mut r = SessionRegistry::default();
        for n in 0..4 {
            assert!(r.register_probe(&me(), &probe(n), 1, at(1)).is_empty());
        }
        let gone = r.register_probe(&me(), &probe(4), 1, at(2));
        assert_eq!(gone, vec![probe(0)]);
        assert_eq!(r.probe_count(&me()), MAX_PROBES);
        assert!(!r.is_active(&me(), &probe(0), 1, at(2)));
        assert!(r.is_active(&me(), &probe(4), 1, at(2)));
    }

    #[test]
    fn probes_expire_and_are_swept() {
        let mut r = SessionRegistry::default();
        r.register_probe(&me(), &probe(1), 1, at(0));
        assert!(r.is_active(&me(), &probe(1), 1, at(29)));
        assert!(!r.is_active(&me(), &probe(1), 1, at(30)), "TTL is strict");
        assert_eq!(r.sweep(at(30)), vec![probe(1)]);
        assert_eq!(r.probe_count(&me()), 0);
    }

    #[test]
    fn drain_returns_every_session() {
        let mut r = SessionRegistry::default();
        r.register_main(&me(), "ns:a", 1);
        r.register_probe(&me(), &probe(1), 1, at(0));
        let mut ids = r.drain(&me());
        ids.sort();
        assert_eq!(ids, vec!["ns:a".to_owned(), probe(1)]);
        assert!(!r.is_active(&me(), "ns:a", 1, at(0)));
        assert!(r.drain(&me()).is_empty());
    }
}

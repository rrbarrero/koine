//! Rate limits for the public API, with client IP resolution behind the trusted proxy.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use axum::http::HeaderMap;
use koine_protocol::AgentIdentity;

use crate::domain::rate::{Limiter, Rate};
use crate::ports::Clock;

/// Header the edge proxy (Traefik) overwrites with the real client IP.
pub const CLIENT_IP_HEADER: &str = "x-real-ip";

/// Default limit for `login` and `enroll` per IP.
pub const DEFAULT_PER_IP: Rate = Rate {
    per_minute: 10.0,
    burst: 5.0,
};

/// Sessions an administrator may open through launchers.
const LAUNCHES_PER_ADMIN: Rate = Rate {
    per_minute: 6.0,
    burst: 3.0,
};

/// Typing into launcher terminals: the panel sends what was typed every
/// 100 ms at most.
const KEYS_PER_ADMIN: Rate = Rate {
    per_minute: 900.0,
    burst: 60.0,
};

const APPROVALS_PER_AGENT: Rate = Rate {
    per_minute: 30.0,
    burst: 30.0,
};

/// An IP network (`a.b.c.d/n`, `addr/n` for IPv6, or a bare address).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    net: IpAddr,
    prefix: u8,
}

impl Cidr {
    /// Parses `addr[/prefix]`.
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        let (addr, prefix) = match s.trim().split_once('/') {
            Some((a, p)) => (a, Some(p.parse::<u8>()?)),
            None => (s.trim(), None),
        };
        let net: IpAddr = addr.parse()?;
        let max = if net.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(max);
        anyhow::ensure!(prefix <= max, "prefix /{prefix} too long for {net}");
        Ok(Self { net, prefix })
    }

    /// Whether `ip` is inside the network.
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.net, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

/// The client's IP: the proxy header only when the TCP peer is a trusted
/// proxy, otherwise the peer itself.
pub fn client_ip(peer: SocketAddr, headers: &HeaderMap, trusted: &[Cidr]) -> IpAddr {
    if trusted.iter().any(|c| c.contains(peer.ip()))
        && let Some(ip) = headers
            .get(CLIENT_IP_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok())
    {
        return ip;
    }
    peer.ip()
}

/// Which public endpoint is being limited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endpoint {
    /// `POST /api/v1/auth/login`.
    Login,
    /// `POST /api/v1/auth/device`.
    Device,
    /// `POST /api/v1/enroll` and `POST /api/v1/machine/agents`.
    Enroll,
}

/// Public API limits for client IPs and authenticated agents.
pub struct HttpLimits {
    login: Mutex<Limiter>,
    device: Mutex<Limiter>,
    enroll: Mutex<Limiter>,
    approvals: Mutex<Limiter>,
    confirmations: Mutex<Limiter>,
    waiting: Mutex<Limiter>,
    launches: Mutex<Limiter>,
    keys: Mutex<Limiter>,
    trusted: Vec<Cidr>,
    clock: Arc<dyn Clock>,
}

impl HttpLimits {
    /// Limits with `rate` per IP, trusting the header from `trusted`.
    pub fn new(rate: Rate, trusted: Vec<Cidr>, clock: Arc<dyn Clock>) -> Self {
        Self {
            login: Mutex::new(Limiter::new(rate)),
            device: Mutex::new(Limiter::new(rate)),
            enroll: Mutex::new(Limiter::new(rate)),
            approvals: Mutex::new(Limiter::new(APPROVALS_PER_AGENT)),
            confirmations: Mutex::new(Limiter::new(APPROVALS_PER_AGENT)),
            waiting: Mutex::new(Limiter::new(APPROVALS_PER_AGENT)),
            launches: Mutex::new(Limiter::new(LAUNCHES_PER_ADMIN)),
            keys: Mutex::new(Limiter::new(KEYS_PER_ADMIN)),
            trusted,
            clock,
        }
    }

    /// Takes an approval submission from the authenticated agent's budget.
    pub fn take_approval(&self, agent: &AgentIdentity) -> Result<(), u64> {
        let now = self.clock.now();
        let mut limiter = self.approvals.lock().expect("approval limiter");
        limiter.forget_idle(now - chrono::Duration::minutes(2));
        limiter.take(&agent.to_string(), now)
    }

    /// Takes a report about a confirmation from the agent's budget, apart
    /// from the approvals: reporting never uses up theirs.
    pub fn take_confirmation(&self, agent: &AgentIdentity) -> Result<(), u64> {
        let now = self.clock.now();
        let mut limiter = self.confirmations.lock().expect("confirmation limiter");
        limiter.forget_idle(now - chrono::Duration::minutes(2));
        limiter.take(&agent.to_string(), now)
    }

    /// Takes a report of what waits from the agent's budget for them.
    pub fn take_waiting(&self, agent: &AgentIdentity) -> Result<(), u64> {
        let now = self.clock.now();
        let mut limiter = self.waiting.lock().expect("waiting limiter");
        limiter.forget_idle(now - chrono::Duration::minutes(2));
        limiter.take(&agent.to_string(), now)
    }

    /// Takes one request to type into a terminal from the administrator's
    /// budget. `Err(retry_after_secs)` when exhausted.
    pub fn take_keys(&self, admin: &str) -> Result<(), u64> {
        let now = self.clock.now();
        let mut limiter = self.keys.lock().expect("keys limiter");
        limiter.forget_idle(now - chrono::Duration::minutes(2));
        limiter.take(admin, now)
    }

    /// Whether the administrator may open another session now.
    pub fn check_launch(&self, admin: &str) -> Result<(), u64> {
        let now = self.clock.now();
        let mut limiter = self.launches.lock().expect("launch limiter");
        limiter.forget_idle(now - chrono::Duration::minutes(2));
        limiter.check(admin, now)
    }

    /// Counts a session the administrator opened.
    pub fn record_launch(&self, admin: &str) {
        let now = self.clock.now();
        self.launches
            .lock()
            .expect("launch limiter")
            .record(admin, now);
    }

    /// The client's IP (see [`client_ip`]).
    pub fn client_ip(&self, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
        client_ip(peer, headers, &self.trusted)
    }

    /// Takes one request from the client's budget. `Err(retry_after_secs)`
    /// when exhausted.
    pub fn take(
        &self,
        endpoint: Endpoint,
        peer: SocketAddr,
        headers: &HeaderMap,
    ) -> Result<(), u64> {
        let ip = client_ip(peer, headers, &self.trusted).to_string();
        let limiter = match endpoint {
            Endpoint::Login => &self.login,
            Endpoint::Device => &self.device,
            Endpoint::Enroll => &self.enroll,
        };
        limiter.lock().expect("limiter").take(&ip, self.clock.now())
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn cidr_matching() {
        let caddy = Cidr::parse("172.30.0.10/32").unwrap();
        assert!(caddy.contains("172.30.0.10".parse().unwrap()));
        assert!(!caddy.contains("172.30.0.11".parse().unwrap()));
        let net = Cidr::parse("10.0.0.0/8").unwrap();
        assert!(net.contains("10.255.1.2".parse().unwrap()));
        assert!(!net.contains("::1".parse().unwrap()));
        assert!(
            Cidr::parse("::1/128")
                .unwrap()
                .contains("::1".parse().unwrap())
        );
        assert!(Cidr::parse("1.2.3.4/33").is_err());
        assert!(
            Cidr::parse("0.0.0.0/0")
                .unwrap()
                .contains("8.8.8.8".parse().unwrap())
        );
    }

    #[test]
    fn header_is_trusted_only_from_the_proxy() {
        let trusted = vec![Cidr::parse("172.30.0.10/32").unwrap()];
        let mut h = HeaderMap::new();
        h.insert(CLIENT_IP_HEADER, HeaderValue::from_static("203.0.113.7"));
        let from_proxy: SocketAddr = "172.30.0.10:5555".parse().unwrap();
        let from_other: SocketAddr = "172.30.0.99:5555".parse().unwrap();
        assert_eq!(
            client_ip(from_proxy, &h, &trusted).to_string(),
            "203.0.113.7"
        );
        assert_eq!(
            client_ip(from_other, &h, &trusted).to_string(),
            "172.30.0.99"
        );
        h.insert(CLIENT_IP_HEADER, HeaderValue::from_static("not-an-ip"));
        assert_eq!(
            client_ip(from_proxy, &h, &trusted).to_string(),
            "172.30.0.10"
        );
    }
}

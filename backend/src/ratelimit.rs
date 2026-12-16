//! Fixed-window, in-memory rate limiting, keyed by client IP.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rocket::request::{FromRequest, Outcome};
use rocket::Request;

/// Most keys remembered at once; past this, stale windows are dropped, and if every
/// window is still live the table is cleared rather than allowed to grow.
const MAX_KEYS: usize = 10_000;

pub struct RateLimiter {
    limit: u32,
    window: Duration,
    windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        RateLimiter {
            limit,
            window,
            windows: Mutex::new(HashMap::new()),
        }
    }

    /// Counts one hit for this IP and says whether it is within the limit.
    /// Unknown IPs share one bucket.
    pub fn allow(&self, ip: Option<IpAddr>) -> bool {
        let key = ip.map(bucket).unwrap_or(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
        let now = Instant::now();
        let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        if windows.len() >= MAX_KEYS && !windows.contains_key(&key) {
            windows.retain(|_, (start, _)| now.duration_since(*start) < self.window);
            if windows.len() >= MAX_KEYS {
                windows.clear();
            }
        }
        let entry = windows.entry(key).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 = entry.1.saturating_add(1);
        entry.1 <= self.limit
    }
}

/// IPv4 addresses count individually; IPv6 by /64, since one subscriber usually gets
/// a whole /64 and could otherwise rotate through addresses.
pub(crate) fn bucket(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
    }
}

/// The client's IP as Azure's ingress reports it.
pub struct ClientIp(pub Option<IpAddr>);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for ClientIp {
    type Error = ();

    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        Outcome::Success(ClientIp(crate::analytics::client_ip(
            req.headers().get_one("X-Forwarded-For"),
            req.remote().map(|a| a.ip()),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Option<IpAddr> {
        Some(s.parse().unwrap())
    }

    #[test]
    fn limits_per_ip() {
        let l = RateLimiter::new(2, Duration::from_secs(60));
        assert!(l.allow(ip("1.2.3.4")));
        assert!(l.allow(ip("1.2.3.4")));
        assert!(!l.allow(ip("1.2.3.4")));
        assert!(l.allow(ip("1.2.3.5")));
    }

    #[test]
    fn groups_ipv6_by_64() {
        let l = RateLimiter::new(1, Duration::from_secs(60));
        assert!(l.allow(ip("2001:db8:1:2::1")));
        assert!(!l.allow(ip("2001:db8:1:2:ffff::9")));
        assert!(l.allow(ip("2001:db8:1:3::1")));
        // IPv4-mapped IPv6 counts as the IPv4 address.
        assert!(l.allow(ip("9.9.9.9")));
        assert!(!l.allow(ip("::ffff:9.9.9.9")));
    }

    #[test]
    fn windows_reset() {
        let l = RateLimiter::new(1, Duration::from_millis(20));
        assert!(l.allow(ip("1.2.3.4")));
        assert!(!l.allow(ip("1.2.3.4")));
        std::thread::sleep(Duration::from_millis(30));
        assert!(l.allow(ip("1.2.3.4")));
    }

    #[test]
    fn table_stays_bounded() {
        let l = RateLimiter::new(5, Duration::from_secs(60));
        for i in 0..(MAX_KEYS as u32 + 50) {
            l.allow(Some(IpAddr::V4(i.into())));
        }
        assert!(l.windows.lock().unwrap().len() <= MAX_KEYS);
    }
}

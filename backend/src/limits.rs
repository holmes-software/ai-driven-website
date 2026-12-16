//! Limits on new-theme generation, since each one costs an LLM call.
//!
//! Counted per calendar period in UTC, both site-wide and per visitor (by IP, IPv6 by
//! /64). Counters live in Redis so they survive deploys and are shared by replicas;
//! without Redis (local dev, or if it's unreachable) they are kept in memory.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

pub const GLOBAL_PER_MINUTE: u32 = 100;
pub const USER_PER_DAY: u32 = 1_000;
pub const USER_PER_MONTH: u32 = 10_000;
pub const GLOBAL_PER_MONTH: u32 = 100_000;

/// Which limit stopped a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    GlobalMinute,
    GlobalMonth,
    UserDay,
    UserMonth,
}

impl Blocked {
    pub fn message(self) -> &'static str {
        match self {
            Blocked::GlobalMinute => {
                "Lots of people are trying to restyle right now! Looks like the minute limit \
                 has been reached across the site. You can access cached themes, but you'll \
                 have to wait to generate new themes."
            }
            Blocked::GlobalMonth => {
                "Lots of people are trying to restyle right now! Looks like the month limit \
                 has been reached across the site. You can access cached themes, but you'll \
                 have to wait to generate new themes."
            }
            Blocked::UserDay => "You've rethemed a LOT today. Your fingers must be exhausted...",
            Blocked::UserMonth => {
                "You've rethemed a LOT this month. Your fingers must be exhausted..."
            }
        }
    }
}

/// One counter: its key, its limit, how long to keep it, and what hitting it means.
/// Listed longest block first, so the message names the wait that actually matters.
fn counters(now: DateTime<Utc>, visitor: &str) -> [(String, u32, u64, Blocked); 4] {
    let month = now.format("%Y%m");
    let day = now.format("%Y%m%d");
    let minute = now.format("%Y%m%d%H%M");
    [
        (
            format!("llmlimit:site:month:{month}"),
            GLOBAL_PER_MONTH,
            32 * 86_400,
            Blocked::GlobalMonth,
        ),
        (
            format!("llmlimit:user:{visitor}:month:{month}"),
            USER_PER_MONTH,
            32 * 86_400,
            Blocked::UserMonth,
        ),
        (
            format!("llmlimit:user:{visitor}:day:{day}"),
            USER_PER_DAY,
            2 * 86_400,
            Blocked::UserDay,
        ),
        (
            format!("llmlimit:site:minute:{minute}"),
            GLOBAL_PER_MINUTE,
            120,
            Blocked::GlobalMinute,
        ),
    ]
}

/// The visitor's key: a hash of their IP bucket, so Redis holds no plain addresses.
fn visitor_key(ip: Option<IpAddr>) -> String {
    let Some(ip) = ip else {
        return "unknown".into();
    };
    let digest = Sha256::digest(format!("llmlimit:{}", crate::ratelimit::bucket(ip)));
    digest[..12].iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks every counter and, only if none is at its limit, counts the request in all of
/// them, atomically. Returns 0 when allowed, else the 1-based index of the full counter.
const CHECK_AND_COUNT: &str = r"
for i = 1, #KEYS do
  if tonumber(redis.call('GET', KEYS[i]) or '0') >= tonumber(ARGV[i]) then
    return i
  end
end
for i = 1, #KEYS do
  if redis.call('INCR', KEYS[i]) == 1 then
    redis.call('EXPIRE', KEYS[i], ARGV[#KEYS + i])
  end
end
return 0
";

pub struct LlmLimits {
    redis: Option<redis::aio::ConnectionManager>,
    memory: Mutex<HashMap<String, (u32, Instant)>>,
}

impl LlmLimits {
    pub async fn from_env() -> Self {
        let redis = match std::env::var("REDIS_URL") {
            Ok(url) => match redis::Client::open(url) {
                Ok(client) => match redis::aio::ConnectionManager::new(client).await {
                    Ok(conn) => Some(conn),
                    Err(e) => {
                        eprintln!("[limits] Redis unreachable, counting in memory: {e}");
                        None
                    }
                },
                Err(e) => {
                    eprintln!("[limits] invalid REDIS_URL, counting in memory: {e}");
                    None
                }
            },
            Err(_) => None,
        };
        LlmLimits {
            redis,
            memory: Mutex::new(HashMap::new()),
        }
    }

    /// Counts one new-theme generation for this visitor, unless a limit is reached.
    pub async fn check(&self, ip: Option<IpAddr>) -> Result<(), Blocked> {
        let counters = counters(Utc::now(), &visitor_key(ip));
        if let Some(redis) = &self.redis {
            let mut cmd = redis::cmd("EVAL");
            cmd.arg(CHECK_AND_COUNT).arg(counters.len());
            for (key, ..) in &counters {
                cmd.arg(key);
            }
            for (_, limit, ..) in &counters {
                cmd.arg(*limit);
            }
            for (_, _, ttl, _) in &counters {
                cmd.arg(*ttl);
            }
            match cmd.query_async::<i64>(&mut redis.clone()).await {
                Ok(0) => return Ok(()),
                Ok(i) => return Err(counters[(i - 1) as usize].3),
                Err(e) => eprintln!("[limits] Redis error, counting in memory: {e}"),
            }
        }
        self.check_in_memory(&counters)
    }

    fn check_in_memory(&self, counters: &[(String, u32, u64, Blocked)]) -> Result<(), Blocked> {
        let now = Instant::now();
        let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        if memory.len() > 50_000 {
            memory.retain(|_, (_, expires)| *expires > now);
        }
        let current = |key: &str| match memory.get(key) {
            Some((n, expires)) if *expires > now => *n,
            _ => 0,
        };
        if let Some((.., blocked)) = counters
            .iter()
            .find(|(key, limit, ..)| current(key) >= *limit)
        {
            return Err(*blocked);
        }
        for (key, _, ttl, _) in counters {
            let entry = memory
                .entry(key.clone())
                .or_insert((0, now + Duration::from_secs(*ttl)));
            if entry.1 <= now {
                *entry = (0, now + Duration::from_secs(*ttl));
            }
            entry.0 += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn memory_only() -> LlmLimits {
        LlmLimits {
            redis: None,
            memory: Mutex::new(HashMap::new()),
        }
    }

    #[test]
    fn keys_follow_utc_calendar_periods() {
        let now = Utc.with_ymd_and_hms(2026, 12, 31, 23, 59, 30).unwrap();
        let keys: Vec<String> = counters(now, "v").into_iter().map(|c| c.0).collect();
        assert_eq!(
            keys,
            [
                "llmlimit:site:month:202612",
                "llmlimit:user:v:month:202612",
                "llmlimit:user:v:day:20261231",
                "llmlimit:site:minute:202612312359",
            ]
        );
    }

    #[test]
    fn visitors_are_hashed_and_grouped() {
        let ip = |s: &str| Some(s.parse::<IpAddr>().unwrap());
        let a = visitor_key(ip("203.0.113.7"));
        assert_eq!(a.len(), 24);
        assert!(!a.contains("203"));
        assert_ne!(a, visitor_key(ip("203.0.113.8")));
        assert_eq!(
            visitor_key(ip("2001:db8:1:2::1")),
            visitor_key(ip("2001:db8:1:2::ffff"))
        );
    }

    #[tokio::test]
    async fn site_minute_limit() {
        let limits = memory_only();
        for i in 0..GLOBAL_PER_MINUTE {
            let ip = Some(IpAddr::from([10, 0, (i / 256) as u8, (i % 256) as u8]));
            assert_eq!(limits.check(ip).await, Ok(()));
        }
        let fresh = Some(IpAddr::from([192, 0, 2, 1]));
        assert_eq!(limits.check(fresh).await, Err(Blocked::GlobalMinute));
    }

    #[test]
    fn user_day_limit_and_blocked_requests_dont_count() {
        let limits = memory_only();
        let now = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
        // Spread one visitor's calls across minutes so only the daily limit applies.
        for i in 0..USER_PER_DAY {
            let at = now + chrono::Duration::minutes((i / 50) as i64);
            let mut c = counters(at, "v");
            c[2].0 = format!("llmlimit:user:v:day:{}", now.format("%Y%m%d"));
            assert_eq!(limits.check_in_memory(&c), Ok(()));
        }
        let c = counters(now, "v");
        assert_eq!(limits.check_in_memory(&c), Err(Blocked::UserDay));
        // The refused call wasn't counted anywhere: the site-wide minute is untouched.
        let memory = limits.memory.lock().unwrap();
        assert_eq!(memory.get(&c[3].0).map(|e| e.0).unwrap_or(0), 50);
    }

    #[test]
    fn longest_block_is_reported_first() {
        let limits = memory_only();
        let c = counters(Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap(), "v");
        {
            let mut memory = limits.memory.lock().unwrap();
            let later = Instant::now() + Duration::from_secs(60);
            memory.insert(c[1].0.clone(), (USER_PER_MONTH, later));
            memory.insert(c[3].0.clone(), (GLOBAL_PER_MINUTE, later));
        }
        assert_eq!(limits.check_in_memory(&c), Err(Blocked::UserMonth));
    }

    #[test]
    fn messages() {
        assert!(Blocked::GlobalMinute.message().contains("the minute limit"));
        assert!(Blocked::GlobalMonth.message().contains("the month limit"));
        assert!(Blocked::UserDay.message().contains("a LOT today"));
        assert!(Blocked::UserMonth.message().contains("a LOT this month"));
    }
}

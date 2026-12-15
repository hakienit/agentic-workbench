//! Login throttle (docs/specs/WB-003-tasks.md 2.8, T-6, T-8).
//!
//! In memory, one `Throttle` per server, lost on restart (accepted). The client address is the
//! socket peer only; the caller never passes a forwarded header. Time comes in as an argument, so
//! the tests need no clock.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(60);
const BASE_DELAY_SECONDS: u64 = 2;
const MAX_DELAY_SECONDS: u64 = 900;
/// Entries per map. `ponytail:` the cap bounds memory; a distributed flood is out of scope (spec
/// risk list). Eviction scans the map (O(n)): only a flood from 100 000 addresses reaches it.
const MAX_ENTRIES: usize = 100_000;

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "used by B-09 (auth handlers)"))]
pub enum Verdict {
    Allow,
    Limited { retry_after_seconds: u64 },
}

struct AddrState {
    seq: u64,
    hits: VecDeque<Instant>,
}

struct EmailState {
    seq: u64,
    failures: u32,
    last_failure: Instant,
}

#[derive(Default)]
struct Inner {
    seq: u64,
    addrs: HashMap<IpAddr, AddrState>,
    emails: HashMap<String, EmailState>,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by B-08 (state) and B-09 (auth handlers)")
)]
pub struct Throttle {
    fail_limit: u32,
    addr_per_minute: u32,
    max_entries: usize,
    inner: Mutex<Inner>,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by B-08 (state) and B-09 (auth handlers)")
)]
impl Throttle {
    pub fn new(fail_limit: u32, addr_per_minute: u32) -> Throttle {
        Throttle::with_cap(fail_limit, addr_per_minute, MAX_ENTRIES)
    }

    fn with_cap(fail_limit: u32, addr_per_minute: u32, max_entries: usize) -> Throttle {
        Throttle {
            fail_limit,
            addr_per_minute,
            max_entries,
            inner: Mutex::new(Inner::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // Counters stay usable after a panic elsewhere; refusing every login would be worse.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts the attempt for the address. `Limited` when the address is over its minute budget or
    /// the email is in its failure delay. An attempt refused here is not a failure.
    pub fn check(&self, email_lower: &str, addr: IpAddr, now: Instant) -> Verdict {
        let mut inner = self.lock();
        let inner = &mut *inner;

        // Per address: at most `addr_per_minute` attempts in any 60-second window.
        if !inner.addrs.contains_key(&addr) && inner.addrs.len() >= self.max_entries {
            evict_oldest(&mut inner.addrs, |s| s.seq);
        }
        inner.seq += 1;
        let seq = inner.seq;
        let state = inner.addrs.entry(addr).or_insert_with(|| AddrState {
            seq,
            hits: VecDeque::new(),
        });
        while let Some(&oldest) = state.hits.front() {
            if now.saturating_duration_since(oldest) >= WINDOW {
                state.hits.pop_front();
            } else {
                break;
            }
        }
        if state.hits.len() >= self.addr_per_minute as usize {
            let oldest = state.hits.front().copied().unwrap_or(now);
            let leaves_in = WINDOW.saturating_sub(now.saturating_duration_since(oldest));
            return Verdict::Limited {
                retry_after_seconds: ceil_seconds(leaves_in),
            };
        }
        state.hits.push_back(now);

        // Per email: after `fail_limit` consecutive failures, a delay that doubles with each
        // further failure.
        if let Some(email) = inner.emails.get(email_lower)
            && email.failures >= self.fail_limit
        {
            let until = email.last_failure + delay(email.failures - self.fail_limit);
            if now < until {
                return Verdict::Limited {
                    retry_after_seconds: ceil_seconds(until - now),
                };
            }
        }
        Verdict::Allow
    }

    pub fn record_failure(&self, email_lower: &str, now: Instant) {
        let mut inner = self.lock();
        let inner = &mut *inner;
        inner.seq += 1;
        let seq = inner.seq;
        if let Some(email) = inner.emails.get_mut(email_lower) {
            email.failures = email.failures.saturating_add(1);
            email.last_failure = now;
            return;
        }
        if inner.emails.len() >= self.max_entries {
            evict_oldest(&mut inner.emails, |s| s.seq);
        }
        inner.emails.insert(
            email_lower.to_owned(),
            EmailState {
                seq,
                failures: 1,
                last_failure: now,
            },
        );
    }

    pub fn record_success(&self, email_lower: &str) {
        self.lock().emails.remove(email_lower);
    }
}

/// `min(2 s * 2^excess, 900 s)`.
fn delay(excess_failures: u32) -> Duration {
    // 2 * 2^9 = 1024 is already above the cap; clamping the shift avoids overflow.
    let seconds = BASE_DELAY_SECONDS << excess_failures.min(20);
    Duration::from_secs(seconds.min(MAX_DELAY_SECONDS))
}

/// Whole seconds, rounded up, at least 1 (a `Retry-After` of 0 invites an instant retry).
fn ceil_seconds(d: Duration) -> u64 {
    (d.as_secs() + u64::from(d.subsec_nanos() > 0)).max(1)
}

fn evict_oldest<K: Clone + Eq + std::hash::Hash, V>(
    map: &mut HashMap<K, V>,
    seq: impl Fn(&V) -> u64,
) {
    let oldest = map
        .iter()
        .min_by_key(|(_, v)| seq(v))
        .map(|(k, _)| k.clone());
    if let Some(key) = oldest {
        map.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));
    const B: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 2));

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn limited(seconds: u64) -> Verdict {
        Verdict::Limited {
            retry_after_seconds: seconds,
        }
    }

    #[test]
    fn address_window_allows_the_limit_then_refuses_with_the_time_until_the_oldest_leaves() {
        let t = Throttle::new(100, 3);
        let t0 = Instant::now();
        assert_eq!(t.check("a@x", A, t0), Verdict::Allow);
        assert_eq!(t.check("a@x", A, t0 + secs(10)), Verdict::Allow);
        assert_eq!(t.check("a@x", A, t0 + secs(20)), Verdict::Allow);
        // Oldest attempt (t0) leaves the window at t0 + 60.
        assert_eq!(t.check("a@x", A, t0 + secs(30)), limited(30));
        assert_eq!(t.check("a@x", A, t0 + secs(59)), limited(1));
        // At exactly 60 s the oldest has left; the refused attempts did not count.
        assert_eq!(t.check("a@x", A, t0 + secs(60)), Verdict::Allow);
        assert_eq!(t.check("a@x", A, t0 + secs(61)), limited(9));
    }

    #[test]
    fn address_limit_is_per_address_and_rounds_retry_after_up() {
        let t = Throttle::new(100, 1);
        let t0 = Instant::now();
        assert_eq!(t.check("a@x", A, t0), Verdict::Allow);
        assert_eq!(t.check("a@x", B, t0), Verdict::Allow);
        assert_eq!(
            t.check("a@x", A, t0 + Duration::from_millis(500)),
            limited(60)
        );
    }

    #[test]
    fn email_is_refused_after_the_failure_limit_even_with_the_right_password() {
        let t = Throttle::new(3, 1000);
        let t0 = Instant::now();
        for i in 0..2 {
            assert_eq!(t.check("a@x", A, t0), Verdict::Allow, "{i}");
            t.record_failure("a@x", t0);
        }
        // Two failures: below the limit.
        assert_eq!(t.check("a@x", A, t0), Verdict::Allow);
        t.record_failure("a@x", t0);
        // Third failure reaches the limit: 2 s delay.
        assert_eq!(t.check("a@x", A, t0), limited(2));
        assert_eq!(t.check("a@x", A, t0 + secs(1)), limited(1));
        assert_eq!(t.check("a@x", A, t0 + secs(2)), Verdict::Allow);
        // Another email and another case of the same email string are separate keys.
        assert_eq!(t.check("b@x", A, t0), Verdict::Allow);
    }

    #[test]
    fn email_delay_doubles_with_each_failure_and_is_capped_at_900_seconds() {
        let t = Throttle::new(1, 1_000_000);
        let t0 = Instant::now();
        let mut expected = 2;
        for _ in 0..8 {
            t.record_failure("a@x", t0);
            assert_eq!(t.check("a@x", A, t0), limited(expected));
            expected *= 2;
        }
        // 8 failures gave 2..=256; the 9th gives 512, the 10th would be 1024 and is capped.
        t.record_failure("a@x", t0);
        assert_eq!(t.check("a@x", A, t0), limited(512));
        t.record_failure("a@x", t0);
        assert_eq!(t.check("a@x", A, t0), limited(900));
        for _ in 0..100 {
            t.record_failure("a@x", t0);
        }
        assert_eq!(t.check("a@x", A, t0), limited(900));
    }

    #[test]
    fn a_refused_attempt_does_not_extend_the_delay() {
        let t = Throttle::new(1, 1000);
        let t0 = Instant::now();
        t.record_failure("a@x", t0);
        assert_eq!(t.check("a@x", A, t0 + secs(1)), limited(1));
        assert_eq!(t.check("a@x", A, t0 + secs(1)), limited(1));
        assert_eq!(t.check("a@x", A, t0 + secs(2)), Verdict::Allow);
    }

    #[test]
    fn success_resets_the_email() {
        let t = Throttle::new(1, 1000);
        let t0 = Instant::now();
        t.record_failure("a@x", t0);
        assert_eq!(t.check("a@x", A, t0), limited(2));
        t.record_success("a@x");
        assert_eq!(t.check("a@x", A, t0), Verdict::Allow);
        // The count restarts: one failure puts it at the limit again with the base delay.
        t.record_failure("a@x", t0);
        assert_eq!(t.check("a@x", A, t0), limited(2));
    }

    #[test]
    fn maps_are_capped_and_drop_the_oldest_entry() {
        let t = Throttle::with_cap(1, 1000, 2);
        let t0 = Instant::now();
        t.record_failure("one@x", t0);
        t.record_failure("two@x", t0);
        t.record_failure("three@x", t0);
        {
            let inner = t.lock();
            assert_eq!(inner.emails.len(), 2);
            assert!(!inner.emails.contains_key("one@x"));
        }
        // A failure on a key already present does not evict.
        t.record_failure("two@x", t0);
        assert_eq!(t.lock().emails.len(), 2);

        let ips: Vec<IpAddr> = (1..=3)
            .map(|i| IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, i)))
            .collect();
        for ip in &ips {
            t.check("x@x", *ip, t0);
        }
        let inner = t.lock();
        assert_eq!(inner.addrs.len(), 2);
        assert!(!inner.addrs.contains_key(&ips[0]));
    }
}

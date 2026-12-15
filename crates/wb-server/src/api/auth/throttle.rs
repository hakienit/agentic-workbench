//! Login throttle (docs/specs/WB-003-tasks.md 2.8, T-6, T-8, as changed by the review of part A).
//!
//! In memory, one `Throttle` per server, lost on restart (accepted). The client address is the
//! socket peer only; the caller never passes a forwarded header. Time comes in as an argument, so
//! the tests need no clock.
//!
//! `check` reserves the attempt: an allowed attempt is counted at once as a provisional failure of
//! its email, so N parallel guesses for one email cannot all pass. `record_success` clears the
//! email, `record_failure` only confirms (refreshes `last_failure`), `release` takes the
//! provisional failure back (an internal error is not a guess). An attempt whose handler is
//! dropped (client gone, request timeout) calls none of them and stays counted: it fails closed.
//! A refused attempt counts nowhere and does not extend a delay.
//!
//! Both maps are least-recently-used caches: `BTreeMap<seq, key>` orders the entries, every hit
//! moves the entry to the back, and a full map first drops entries whose window or delay is over
//! (from the front, while they are expired), then the least recently used one. No operation scans
//! a map.

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::Hash;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(60);
const BASE_DELAY_SECONDS: u64 = 2;
const MAX_DELAY_SECONDS: u64 = 900;
/// Entries per map. `ponytail:` the cap bounds memory; a distributed flood is out of scope (spec
/// risk list). A flood from more than 100 000 addresses or emails evicts honest entries (least
/// recently used first); the upgrade is a shared store.
const MAX_ENTRIES: usize = 100_000;

/// `first_refusal` is true for the first refusal of a limited state (the address window, or the
/// email delay): the only one the caller audits.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Limited {
        retry_after_seconds: u64,
        first_refusal: bool,
    },
}

/// A refusal, as `Throttle::admit` returns it.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    pub retry_after_seconds: u64,
    pub first_refusal: bool,
}

struct AddrState {
    hits: VecDeque<Instant>,
    /// The state "over the budget" was already reported; cleared when an attempt is admitted.
    limited: bool,
}

struct EmailState {
    /// Consecutive failures, the provisional ones of attempts still running included.
    failures: u32,
    last_failure: Instant,
    /// The state "in delay" was already reported; cleared when an attempt is admitted.
    refused: bool,
}

/// A map with least-recently-used order, `O(log n)` per operation.
struct Lru<K, V> {
    seq: u64,
    map: HashMap<K, (u64, V)>,
    order: BTreeMap<u64, K>,
}

impl<K: Clone + Eq + Hash, V> Lru<K, V> {
    fn new() -> Lru<K, V> {
        Lru {
            seq: 0,
            map: HashMap::new(),
            order: BTreeMap::new(),
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }

    /// The value, and it becomes the most recently used.
    fn touch<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let (slot, value) = self.map.get_mut(key)?;
        if let Some(owned) = self.order.remove(slot) {
            self.seq += 1;
            *slot = self.seq;
            self.order.insert(self.seq, owned);
        }
        Some(value)
    }

    fn remove<Q>(&mut self, key: &Q)
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        if let Some((slot, _)) = self.map.remove(key) {
            self.order.remove(&slot);
        }
    }

    /// Removes the least recently used entry.
    fn pop_front(&mut self) {
        if let Some((_, key)) = self.order.pop_first() {
            self.map.remove(&key);
        }
    }

    /// Inserts a key that is not present. At `cap` entries it first drops every expired entry at
    /// the front of the line (the least recently used ones), then, if still full, the least
    /// recently used one. Each entry leaves once, so the cost per insert is amortized `O(log n)`.
    fn insert(&mut self, key: K, value: V, cap: usize, expired: impl Fn(&V) -> bool) -> &mut V {
        let cap = cap.max(1);
        if self.map.len() >= cap {
            while self
                .order
                .first_key_value()
                .and_then(|(_, k)| self.map.get(k))
                .is_some_and(|(_, v)| expired(v))
            {
                self.pop_front();
            }
            if self.map.len() >= cap {
                self.pop_front();
            }
        }
        self.seq += 1;
        self.order.insert(self.seq, key.clone());
        &mut self.map.entry(key).or_insert((self.seq, value)).1
    }
}

struct Inner {
    addrs: Lru<IpAddr, AddrState>,
    emails: Lru<String, EmailState>,
}

pub struct Throttle {
    fail_limit: u32,
    addr_per_minute: u32,
    max_entries: usize,
    inner: Mutex<Inner>,
}

/// The key of an address: IPv4-mapped IPv6 as IPv4, other IPv6 by its /64 prefix (one subscriber
/// owns a whole /64, so a per-address count would give an attacker 2^64 addresses).
fn addr_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        v4 => v4,
    }
}

fn prune(hits: &mut VecDeque<Instant>, now: Instant) {
    while let Some(&oldest) = hits.front() {
        if now.saturating_duration_since(oldest) >= WINDOW {
            hits.pop_front();
        } else {
            break;
        }
    }
}

impl Throttle {
    pub fn new(fail_limit: u32, addr_per_minute: u32) -> Throttle {
        Throttle::with_cap(fail_limit, addr_per_minute, MAX_ENTRIES)
    }

    fn with_cap(fail_limit: u32, addr_per_minute: u32, max_entries: usize) -> Throttle {
        Throttle {
            fail_limit,
            addr_per_minute,
            max_entries,
            inner: Mutex::new(Inner {
                addrs: Lru::new(),
                emails: Lru::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // Counters stay usable after a panic elsewhere; refusing every login would be worse.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Both verdicts are decided before anything is counted: a refused attempt counts nowhere.
    /// An allowed one is added to the address window and to the failures of the email (provisional
    /// until `record_failure`, `record_success` or `release`).
    pub fn check(&self, email_lower: &str, addr: IpAddr, now: Instant) -> Verdict {
        let addr = addr_key(addr);
        let mut guard = self.lock();
        let inner = &mut *guard;

        // Per address: at most `addr_per_minute` attempts in any 60-second window.
        if let Some(state) = inner.addrs.touch(&addr) {
            prune(&mut state.hits, now);
            if state.hits.len() >= self.addr_per_minute as usize {
                let oldest = state.hits.front().copied().unwrap_or(now);
                let leaves_in = WINDOW.saturating_sub(now.saturating_duration_since(oldest));
                return Verdict::Limited {
                    retry_after_seconds: ceil_seconds(leaves_in),
                    first_refusal: !std::mem::replace(&mut state.limited, true),
                };
            }
        }

        // Per email: from `fail_limit` consecutive failures on, a delay that doubles with each
        // further one, counted from the last failure.
        if let Some(state) = inner.emails.touch(email_lower)
            && state.failures >= self.fail_limit
        {
            let until = state.last_failure + delay(state.failures - self.fail_limit);
            if now < until {
                return Verdict::Limited {
                    retry_after_seconds: ceil_seconds(until - now),
                    first_refusal: !std::mem::replace(&mut state.refused, true),
                };
            }
        }

        // Admitted: count it.
        match inner.addrs.touch(&addr) {
            Some(state) => {
                state.hits.push_back(now);
                state.limited = false;
            }
            None => {
                let state = AddrState {
                    hits: VecDeque::from([now]),
                    limited: false,
                };
                inner.addrs.insert(addr, state, self.max_entries, |s| {
                    s.hits
                        .back()
                        .is_none_or(|t| now.saturating_duration_since(*t) >= WINDOW)
                });
            }
        }
        match inner.emails.touch(email_lower) {
            Some(state) => {
                state.failures = state.failures.saturating_add(1);
                state.last_failure = now;
                state.refused = false;
            }
            None => {
                inner.emails.insert(
                    email_lower.to_owned(),
                    EmailState {
                        failures: 1,
                        last_failure: now,
                        refused: false,
                    },
                    self.max_entries,
                    |s| expired_email(s, now),
                );
            }
        }
        Verdict::Allow
    }

    /// The attempt failed: it was counted by `check`, so this only refreshes the time of the last
    /// failure. An email that is not known (cleared by a success, or evicted) starts at one.
    pub fn record_failure(&self, email_lower: &str, now: Instant) {
        let mut guard = self.lock();
        let inner = &mut *guard;
        if let Some(state) = inner.emails.touch(email_lower) {
            state.last_failure = now;
            return;
        }
        inner.emails.insert(
            email_lower.to_owned(),
            EmailState {
                failures: 1,
                last_failure: now,
                refused: false,
            },
            self.max_entries,
            |s| expired_email(s, now),
        );
    }

    pub fn record_success(&self, email_lower: &str) {
        self.lock().emails.remove(email_lower);
    }

    /// The attempt ended in an internal error, not in a guess: takes its provisional failure back.
    pub fn release(&self, email_lower: &str) {
        if let Some(state) = self.lock().emails.touch(email_lower) {
            state.failures = state.failures.saturating_sub(1);
        }
    }

    /// `check`, and on `Allow` the attempt as a `Reservation`.
    pub fn admit(
        self: &Arc<Self>,
        email_lower: &str,
        addr: IpAddr,
    ) -> Result<Reservation, Refused> {
        match self.check(email_lower, addr, Instant::now()) {
            Verdict::Allow => Ok(Reservation {
                throttle: Arc::clone(self),
                email: email_lower.to_owned(),
            }),
            Verdict::Limited {
                retry_after_seconds,
                first_refusal,
            } => Err(Refused {
                retry_after_seconds,
                first_refusal,
            }),
        }
    }
}

/// An admitted attempt. The caller ends it with one of the three methods; dropping it unended (the
/// handler was cancelled) leaves the provisional failure in place.
pub struct Reservation {
    throttle: Arc<Throttle>,
    email: String,
}

// The key is an email address: it never reaches a log through `Debug`.
impl std::fmt::Debug for Reservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reservation")
    }
}

impl Reservation {
    pub fn failure(self) {
        self.throttle.record_failure(&self.email, Instant::now());
    }

    pub fn success(self) {
        self.throttle.record_success(&self.email);
    }

    pub fn release(self) {
        self.throttle.release(&self.email);
    }
}

/// No failure for longer than the largest delay: a cap-pressure purge may forget the entry.
fn expired_email(s: &EmailState, now: Instant) -> bool {
    now.saturating_duration_since(s.last_failure) >= Duration::from_secs(MAX_DELAY_SECONDS)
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

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    const A: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    const B: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// The first refusal of a state.
    fn limited(seconds: u64) -> Verdict {
        Verdict::Limited {
            retry_after_seconds: seconds,
            first_refusal: true,
        }
    }

    /// A later refusal of the same state.
    fn limited_again(seconds: u64) -> Verdict {
        Verdict::Limited {
            retry_after_seconds: seconds,
            first_refusal: false,
        }
    }

    /// One attempt that fails: `check` allowed, then `record_failure`.
    fn fail(t: &Throttle, email: &str, now: Instant) {
        assert_eq!(t.check(email, A, now), Verdict::Allow, "{email}");
        t.record_failure(email, now);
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
        assert_eq!(t.check("a@x", A, t0 + secs(59)), limited_again(1));
        // At exactly 60 s the oldest has left; the refused attempts did not count.
        assert_eq!(t.check("a@x", A, t0 + secs(60)), Verdict::Allow);
        // A new state: its first refusal is reported again.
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
    fn ipv6_addresses_share_their_64_bit_prefix_and_mapped_ipv4_is_ipv4() {
        let t = Throttle::new(100, 2);
        let t0 = Instant::now();
        let v6 = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(t.check("a@x", v6("2001:db8:1:2::1"), t0), Verdict::Allow);
        assert_eq!(
            t.check("a@x", v6("2001:db8:1:2:ffff:ffff:ffff:ffff"), t0),
            Verdict::Allow
        );
        // Same /64: over the budget of 2.
        assert_eq!(t.check("a@x", v6("2001:db8:1:2:5::9"), t0), limited(60));
        // Another /64 has its own budget.
        assert_eq!(t.check("a@x", v6("2001:db8:1:3::1"), t0), Verdict::Allow);

        // ::ffff:192.0.2.1 is the IPv4 address 192.0.2.1.
        let t = Throttle::new(100, 1);
        assert_eq!(t.check("a@x", v6("::ffff:192.0.2.1"), t0), Verdict::Allow);
        assert_eq!(t.check("a@x", A, t0), limited(60));
        assert_eq!(addr_key(v6("::ffff:192.0.2.1")), A);
        assert_eq!(addr_key(v6("2001:db8::1")), v6("2001:db8::"));
    }

    #[test]
    fn email_is_refused_after_the_failure_limit_even_with_the_right_password() {
        let t = Throttle::new(3, 1000);
        let t0 = Instant::now();
        fail(&t, "a@x", t0);
        fail(&t, "a@x", t0);
        // Two failures: below the limit. The third attempt is admitted and counts at once.
        assert_eq!(t.check("a@x", A, t0), Verdict::Allow);
        t.record_failure("a@x", t0);
        // Third failure reaches the limit: 2 s delay.
        assert_eq!(t.check("a@x", A, t0), limited(2));
        assert_eq!(t.check("a@x", A, t0 + secs(1)), limited_again(1));
        assert_eq!(t.check("a@x", A, t0 + secs(2)), Verdict::Allow);
        // Another email is a separate key.
        assert_eq!(t.check("b@x", A, t0), Verdict::Allow);
    }

    #[test]
    fn email_delay_doubles_with_each_failure_and_is_capped_at_900_seconds() {
        let t = Throttle::new(1, 1_000_000);
        let t0 = Instant::now();
        // Each loop: the attempt is admitted once its delay is over, fails, and the next delay is
        // twice as long.
        let mut now = t0;
        let mut expected = 2;
        for _ in 0..8 {
            fail(&t, "a@x", now);
            assert_eq!(t.check("a@x", A, now), limited(expected));
            now += secs(expected);
            expected *= 2;
        }
        // 8 failures gave 2..=256; the 9th gives 512, the 10th would be 1024 and is capped.
        fail(&t, "a@x", now);
        assert_eq!(t.check("a@x", A, now), limited(512));
        now += secs(512);
        fail(&t, "a@x", now);
        assert_eq!(t.check("a@x", A, now), limited(900));
        for _ in 0..100 {
            now += secs(900);
            fail(&t, "a@x", now);
        }
        assert_eq!(t.check("a@x", A, now), limited(900));
    }

    #[test]
    fn a_refused_attempt_does_not_extend_the_delay_or_count_for_the_address() {
        let t = Throttle::new(1, 3);
        let t0 = Instant::now();
        fail(&t, "a@x", t0);
        assert_eq!(t.check("a@x", A, t0 + secs(1)), limited(1));
        assert_eq!(t.check("a@x", A, t0 + secs(1)), limited_again(1));
        assert_eq!(t.check("a@x", A, t0 + secs(2)), Verdict::Allow);
        // The address saw two admitted attempts (t0 and t0 + 2), not the two refused ones.
        t.record_success("a@x");
        assert_eq!(t.check("a@x", A, t0 + secs(3)), Verdict::Allow);
        assert_eq!(t.check("a@x", A, t0 + secs(3)), limited(57));
    }

    /// Parallel guesses for one email: with a limit of 5, 20 concurrent `check`s admit at most 5.
    #[test]
    fn parallel_checks_reserve_the_attempt() {
        let t = Throttle::new(5, 1_000_000);
        let t0 = Instant::now();
        let allowed: usize = std::thread::scope(|s| {
            let handles: Vec<_> = (0..20)
                .map(|_| s.spawn(|| t.check("a@x", A, t0) == Verdict::Allow))
                .collect();
            handles
                .into_iter()
                .map(|h| usize::from(h.join().unwrap()))
                .sum()
        });
        assert_eq!(allowed, 5);
        // Nothing has been confirmed yet, and the delay of the limit is already in force (the
        // state was reported by the first refused thread).
        assert_eq!(t.check("a@x", A, t0), limited_again(2));
        // The same one after the other.
        let t = Throttle::new(5, 1_000_000);
        let n = (0..20)
            .filter(|_| t.check("b@x", B, t0) == Verdict::Allow)
            .count();
        assert_eq!(n, 5);
    }

    #[test]
    fn a_reservation_ends_in_failure_success_or_release() {
        let t = Arc::new(Throttle::new(2, 1000));
        let a = t.admit("a@x", A).expect("first");
        let b = t.admit("a@x", A).expect("second: the limit is 2");
        assert!(t.admit("a@x", A).is_err(), "two in flight reach the limit");
        // An internal error is not a guess: the slot comes back.
        b.release();
        let b = t.admit("a@x", A).expect("slot returned");
        // A success clears the email, the attempts still running included.
        a.success();
        let c = t.admit("a@x", A).expect("cleared");
        let d = t.admit("a@x", A).expect("cleared, second");
        assert!(t.admit("a@x", A).expect_err("limit").first_refusal);
        // A confirmed failure only refreshes the time: no new count, no new state.
        for r in [b, c, d] {
            r.failure();
        }
        let refused = t.admit("a@x", A).expect_err("limit reached");
        assert!(refused.retry_after_seconds >= 1 && !refused.first_refusal);
    }

    #[test]
    fn a_reservation_that_is_dropped_stays_counted() {
        let t = Arc::new(Throttle::new(1, 1000));
        drop(t.admit("a@x", A).expect("admitted"));
        assert!(t.admit("a@x", A).is_err(), "the cancelled guess counted");
    }

    #[test]
    fn success_resets_the_email() {
        let t = Throttle::new(1, 1000);
        let t0 = Instant::now();
        fail(&t, "a@x", t0);
        assert_eq!(t.check("a@x", A, t0), limited(2));
        t.record_success("a@x");
        assert_eq!(t.check("a@x", A, t0), Verdict::Allow);
        // The count restarts: one failure puts it at the limit again with the base delay.
        t.record_failure("a@x", t0);
        assert_eq!(t.check("a@x", A, t0), limited(2));
    }

    /// The first refusal of each state is flagged once; a new failure or an admission starts a new
    /// state (the handler audits only the flagged ones).
    #[test]
    fn only_the_first_refusal_of_a_state_is_flagged() {
        let t = Throttle::new(1, 1000);
        let t0 = Instant::now();
        fail(&t, "a@x", t0);
        let flags: Vec<bool> = (0..4)
            .map(|_| match t.check("a@x", A, t0) {
                Verdict::Limited { first_refusal, .. } => first_refusal,
                Verdict::Allow => panic!("must be limited"),
            })
            .collect();
        assert_eq!(flags, [true, false, false, false]);
        // The delay ends, the attempt fails: a new delay, reported once more.
        fail(&t, "a@x", t0 + secs(2));
        assert_eq!(t.check("a@x", A, t0 + secs(2)), limited(4));
        assert_eq!(t.check("a@x", A, t0 + secs(2)), limited_again(4));
    }

    #[test]
    fn release_takes_the_provisional_failure_back() {
        let t = Throttle::new(1, 1000);
        let t0 = Instant::now();
        assert_eq!(t.check("a@x", A, t0), Verdict::Allow);
        t.release("a@x");
        assert_eq!(t.check("a@x", A, t0), Verdict::Allow);
        t.release("nobody@x"); // an unknown email is ignored
    }

    fn ip(i: u32) -> IpAddr {
        IpAddr::V4(Ipv4Addr::from(0xC633_6400 + i))
    }

    #[test]
    fn maps_are_capped_and_drop_the_least_recently_used_entry() {
        let t = Throttle::with_cap(1, 1000, 2);
        let t0 = Instant::now();
        t.record_failure("one@x", t0);
        t.record_failure("two@x", t0);
        // A hit refreshes "one@x": "two@x" is now the least recently used.
        t.record_failure("one@x", t0);
        t.record_failure("three@x", t0);
        {
            let inner = t.lock();
            assert_eq!(inner.emails.len(), 2);
            assert!(inner.emails.map.contains_key("one@x"));
            assert!(inner.emails.map.contains_key("three@x"));
            assert!(!inner.emails.map.contains_key("two@x"));
        }
        // A failure on a key already present does not evict.
        t.record_failure("three@x", t0);
        assert_eq!(t.lock().emails.len(), 2);

        let t = Throttle::with_cap(1000, 1000, 2);
        for i in 1..=3 {
            t.check("x@x", ip(i), t0);
        }
        // `ip(2)` is hit again, so `ip(3)` is the next one out, not `ip(2)`.
        t.check("x@x", ip(2), t0);
        t.check("x@x", ip(4), t0);
        let inner = t.lock();
        assert_eq!(inner.addrs.len(), 2);
        assert!(inner.addrs.map.contains_key(&ip(2)));
        assert!(inner.addrs.map.contains_key(&ip(4)));
        assert_eq!(inner.addrs.order.len(), inner.addrs.map.len());
    }

    /// At the cap, every expired entry at the front goes at once, and a live one stays: plain
    /// least-recently-used eviction would have dropped one entry only.
    #[test]
    fn a_full_map_drops_the_expired_entries_before_a_live_one() {
        let t = Throttle::with_cap(1000, 1000, 3);
        let t0 = Instant::now();
        t.check("old1@x", ip(1), t0);
        t.check("old2@x", ip(2), t0);
        let t1 = t0 + secs(1000);
        t.check("live@x", ip(3), t1 - secs(10));
        t.check("new@x", ip(4), t1);
        let inner = t.lock();
        let addrs: Vec<_> = (1..=4)
            .filter(|i| inner.addrs.map.contains_key(&ip(*i)))
            .collect();
        assert_eq!(addrs, [3, 4]);
        let mut emails: Vec<_> = inner.emails.map.keys().cloned().collect();
        emails.sort();
        assert_eq!(emails, ["live@x", "new@x"]);
    }

    /// A flood of new keys against a full map costs `O(log n)` each: 300 000 inserts into a map of
    /// 100 000 finish at once. A scan for the oldest entry (the old code) would take 3 * 10^10
    /// steps and never finish.
    #[test]
    fn eviction_cost_is_bounded() {
        let t = Throttle::new(u32::MAX, 1000);
        let t0 = Instant::now();
        for i in 0..300_000u32 {
            t.check("flood@x", IpAddr::V4(Ipv4Addr::from(i)), t0);
        }
        let inner = t.lock();
        assert_eq!(inner.addrs.len(), MAX_ENTRIES);
        assert_eq!(inner.addrs.order.len(), MAX_ENTRIES);
        assert!(
            !inner
                .addrs
                .map
                .contains_key(&IpAddr::V4(Ipv4Addr::from(0u32)))
        );
        assert!(
            inner
                .addrs
                .map
                .contains_key(&IpAddr::V4(Ipv4Addr::from(299_999u32)))
        );
    }
}

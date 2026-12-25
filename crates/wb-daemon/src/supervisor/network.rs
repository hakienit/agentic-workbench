//! The proxy of one attempt and the evidence of it (WB-010 part C, section 5).
//!
//! The attempt calls [`Egress::start`] with a fresh `run/` before the worker starts,
//! [`Egress::tick`] from its loop at least every second, [`Egress::stop`] when the tree is dead and
//! before it copies the evidence, and [`Egress::finish`] after that copy. The report of the proxy only puts into a
//! bounded queue, or into the one place of the latest denial; the lines and the events are written
//! on the thread of the attempt.

use std::io;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use wb_domain::policy::Network;
use wb_domain::redact::Redactor;
use wb_proto::pb;

use super::journal::{self, Entry};
use super::{RETRY_FULL, Shared, Space, lock};
use crate::egress::{Denied, Proxy, Report};

/// Log lines that wait for a tick. In 10 s the proxy sends at most some 200 of them.
const QUEUE: usize = 1024;

pub struct Egress {
    // Dropped before `told`: a proxy that stops reports what it holds.
    proxy: Proxy,
    told: Told,
    max_denials: u64,
}

/// What the proxy said, and what of it is not written yet.
struct Told {
    entry: Entry,
    reports: Receiver<Report>,
    /// Reports that found the queue full.
    lost: Arc<AtomicU64>,
    /// The latest denial, not read yet. It has its own place: no flood of lines drops it.
    latest: Arc<Mutex<Option<Denied>>>,
    /// The refusals that the events in the spool cover.
    sent: u32,
    /// The latest denial whose event is not in the spool.
    due: Option<Denied>,
    /// A full spool is not asked again before this.
    send_again: Instant,
}

/// A limit of 0 allows no denial at all: the first one reaches it.
fn reached(count: u32, max: u64) -> bool {
    u64::from(count) >= max.max(1)
}

/// The report function of the proxy. It runs under a lock of the proxy, so it never waits for the
/// attempt: the lock of `latest` is only held to put or to take.
fn hand(
    send: SyncSender<Report>,
    lost: Arc<AtomicU64>,
    latest: Arc<Mutex<Option<Denied>>>,
) -> impl Fn(Report) + Send + Sync {
    move |report| match report {
        Report::Denied(denied) => *lock(&latest) = Some(denied),
        line => {
            if send.try_send(line).is_err() {
                lost.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
}

impl Egress {
    pub fn start(
        run: &OwnedFd,
        entry: Entry,
        network: Network,
        max_denials: u64,
        redactor: Arc<Redactor>,
    ) -> io::Result<Egress> {
        let (send, reports) = mpsc::sync_channel(QUEUE);
        let lost = Arc::new(AtomicU64::new(0));
        let latest = Arc::default();
        let report = hand(send, Arc::clone(&lost), Arc::clone(&latest));
        let proxy = Proxy::start(run, network, redactor, report)?;
        let told = Told {
            entry,
            reports,
            lost,
            latest,
            sent: 0,
            due: None,
            send_again: Instant::now(),
        };
        Ok(Egress {
            proxy,
            told,
            max_denials,
        })
    }

    /// Writes what the proxy reported. `true`: `maxPolicyDenials` is reached, and the attempt is to
    /// stop with `policy.violation`.
    #[must_use]
    pub fn tick(&mut self, shared: &Shared) -> bool {
        self.told.write();
        self.told.tell(|events| shared.try_daemon_append(events));
        reached(self.proxy.count(), self.max_denials)
    }

    /// For a worker whose tree is dead, in place of the last [`Egress::tick`] and before the copy of
    /// the evidence: stops the proxy and then does what `tick` does. No refusal counts after it, so
    /// this answer is final. A request that nobody read by then was never decided.
    #[must_use]
    pub fn stop(&mut self, shared: &Shared) -> bool {
        self.proxy.stop();
        self.tick(shared)
    }

    /// Stops the proxy, writes what is left and appends the last event, so that it stands before
    /// `WORKER_EXITED`: call it after the evidence is copied and before the attempt is concluded.
    /// Call [`Egress::stop`] before that copy, which stores the held success: it says whether the
    /// limit is reached.
    /// A full spool is waited out; `space` is then deleted first, as at the end of an attempt,
    /// since its files may be what fills the disk.
    pub fn finish(self, shared: &Shared, space: &mut Option<Box<dyn Space>>) {
        let Egress {
            mut proxy,
            mut told,
            ..
        } = self;
        proxy.stop();
        told.write();
        let name = told.entry.name();
        // The last try: it waits for room and not for the pause.
        told.send_again = Instant::now();
        told.tell(|events| {
            if !shared.try_daemon_append(events.clone()) {
                if let Some(space) = space.take() {
                    shared.drop_workspace(name, space);
                }
                shared.daemon_append(events);
            }
            true
        });
    }
}

impl Told {
    /// The log lines of what has arrived; the latest denial is kept for its event.
    fn write(&mut self) {
        // Not more than the queue holds, so that a flood does not keep the attempt here.
        for report in self.reports.try_iter().take(QUEUE) {
            log!("{}", line(&report, &self.entry));
        }
        if let Some(denied) = lock(&self.latest).take() {
            self.due = Some(denied);
        }
        let lost = self.lost.swap(0, Ordering::SeqCst);
        if lost > 0 {
            let execution = self.entry.execution;
            log!("egress: {lost} reports lost execution={execution}");
        }
    }

    /// The event carries the refusals since the last one in the spool. `append` is false while the
    /// spool is full: the denial stays due, the next event covers it, and the next try waits
    /// `RETRY_FULL`.
    fn tell(&mut self, append: impl FnOnce(Vec<pb::PlatformEvent>) -> bool) {
        if Instant::now() < self.send_again {
            return;
        }
        if let Some(denied) = &self.due {
            let new = denied.count.saturating_sub(self.sent);
            let event = journal::policy_denied(&self.entry, &denied.host, denied.port, new);
            if append(vec![event]) {
                self.sent = denied.count;
                self.due = None;
            } else {
                self.send_again = Instant::now() + RETRY_FULL;
            }
        }
    }
}

/// An attempt that ends without `finish`, at a stop of the daemon: the lines are still written, and
/// an event that is not in the spool is named.
impl Drop for Told {
    fn drop(&mut self) {
        self.write();
        if let Some(denied) = self.due.take() {
            log!("{}", line(&Report::Denied(denied), &self.entry));
        }
    }
}

/// The log line of a report: what was decided, for which target, how much, and the ids. A `Denied`
/// has a line only when its event is not written.
fn line(report: &Report, entry: &Entry) -> String {
    let what = match report {
        Report::Refused { host, port } => format!("decision=refused host={host} port={port}"),
        Report::Allowed {
            host,
            port,
            sent,
            received,
        } => format!("decision=allowed host={host} port={port} sent={sent} received={received}"),
        Report::Rest(rest) => format!(
            "decision=allowed connections={} sent={} received={}",
            rest.connections, rest.sent, rest.received
        ),
        Report::RefusedRest { refusals } => format!("decision=refused refusals={refusals}"),
        Report::Denied(denied) => {
            format!("event=policy.denied written=false count={}", denied.count)
        }
    };
    format!(
        "egress: {what} execution={} correlation={}",
        entry.execution, entry.correlation
    )
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::UnixStream;
    use std::thread;

    use super::super::testing::{Node, Options, entry};
    use super::super::{RETRY_FULL, lock};
    use super::*;
    use crate::egress::{Rest, SOCKET, unanswered};
    use crate::identity::testing::TempDir;

    fn start(max_denials: u64) -> (TempDir, Egress) {
        let run = TempDir::new();
        let folder: OwnedFd = File::open(run.path()).unwrap().into();
        let none = Network {
            allow: Vec::new(),
            allow_ip_literals: false,
            allow_private_ranges: false,
            allow_plain_http: false,
        };
        let redactor = Arc::new(Redactor::new(None));
        let egress = Egress::start(&folder, entry(1), none, max_denials, redactor).unwrap();
        (run, egress)
    }

    /// One `CONNECT` that no rule allows.
    fn refused(run: &TempDir, target: &str) {
        let mut stream = UnixStream::connect(run.path().join(SOCKET)).unwrap();
        write!(stream, "CONNECT {target} HTTP/1.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    }

    /// Host, port and count of each `policy.denied` of the daemon stream.
    fn denials(node: &Node) -> Vec<(String, u32, u32)> {
        let events = node.daemon_events().into_iter();
        events
            .filter_map(|e| match e.payload {
                Some(pb::platform_event::Payload::ExecutionProgress(p)) => {
                    assert_eq!(p.kind, "policy.denied");
                    let execution = entry(1).execution.to_string();
                    assert_eq!(e.execution_id, Some(execution));
                    Some((p.host?, p.port?, p.denials?))
                }
                _ => None,
            })
            .collect()
    }

    fn denied(host: &str, port: u32, count: u32) -> (String, u32, u32) {
        (host.to_owned(), port, count)
    }

    #[test]
    fn an_event_counts_the_refusals_since_the_last_one_and_the_limit_stops() {
        let node = Node::new();
        let (run, mut egress) = start(3);
        assert!(!egress.tick(&node.shared));
        refused(&run, "a.example:1");
        assert!(!egress.tick(&node.shared));
        assert_eq!(denials(&node), [denied("a.example", 1, 1)]);
        refused(&run, "b.example:2");
        assert!(!egress.tick(&node.shared));
        refused(&run, "c.example:3");
        assert!(egress.tick(&node.shared), "the third");
        // Those of the window that is open come with the end, as one event.
        assert_eq!(denials(&node).len(), 1);
        egress.finish(&node.shared, &mut None);
        assert_eq!(
            denials(&node),
            [denied("a.example", 1, 1), denied("c.example", 3, 2)]
        );
    }

    #[test]
    fn a_stop_says_that_the_limit_was_reached_also_without_a_tick() {
        let node = Node::new();
        for (max, refusals, over) in [(0, 0, false), (0, 1, true), (2, 1, false), (2, 2, true)] {
            let (run, mut egress) = start(max);
            for _ in 0..refusals {
                refused(&run, "a.example:1");
            }
            assert_eq!(egress.stop(&node.shared), over, "{max} {refusals}");
        }
        assert!(!reached(0, 0) && reached(1, 0) && !reached(19, 20) && reached(20, 20));
    }

    #[test]
    fn a_full_spool_keeps_the_denial_for_the_next_tick() {
        let node = Node::new();
        let (run, mut egress) = start(20);
        refused(&run, "a.example:1");
        egress.told.write();
        egress.told.tell(|_| false);
        assert!(egress.told.due.is_some());
        egress.told.send_again = Instant::now();
        egress
            .told
            .tell(|events| node.shared.try_daemon_append(events));
        assert!(egress.told.due.is_none());
        assert_eq!(denials(&node), [denied("a.example", 1, 1)]);
    }

    #[test]
    fn an_event_that_finds_no_room_does_not_lower_the_next_number() {
        let node = Node::new();
        let (_run, mut egress) = start(20);
        let due = |host: &str, port, count| {
            Some(Denied {
                host: host.to_owned(),
                port,
                count,
            })
        };
        let append = |events| node.shared.try_daemon_append(events);
        egress.told.due = due("a.example", 1, 2);
        egress.told.tell(append);
        egress.told.due = due("b.example", 2, 5);
        egress.told.tell(|_| false);
        egress.told.send_again = Instant::now();
        egress.told.due = due("c.example", 3, 9);
        egress.told.tell(append);
        assert_eq!(
            denials(&node),
            [denied("a.example", 1, 2), denied("c.example", 3, 7)]
        );
    }

    #[test]
    fn a_full_spool_is_asked_again_after_a_pause_and_at_the_end_at_once() {
        let node = Node::new();
        let (run, mut egress) = start(20);
        refused(&run, "a.example:1");
        egress.told.write();
        let mut tries = 0;
        let mut full = |_| {
            tries += 1;
            false
        };
        egress.told.tell(&mut full);
        egress.told.tell(&mut full);
        egress.told.send_again = Instant::now();
        egress.told.tell(&mut full);
        assert_eq!(tries, 2);
        egress.finish(&node.shared, &mut None);
        assert_eq!(denials(&node), [denied("a.example", 1, 1)]);
    }

    /// After the stop nothing answers and nothing counts, so the answer of `stop` is final.
    #[test]
    fn after_a_stop_the_socket_takes_nobody_and_the_count_is_final() {
        let node = Node::new();
        for (max, over) in [(1, true), (2, false)] {
            let (run, mut egress) = start(max);
            refused(&run, "a.example:1");
            assert_eq!(egress.stop(&node.shared), over);
            assert!(unanswered(&run.path().join(SOCKET)));
            assert_eq!(egress.proxy.count(), 1);
            let events = denials(&node).len();
            egress.finish(&node.shared, &mut None);
            assert_eq!(denials(&node).len(), events);
        }
        let one = denied("a.example", 1, 1);
        assert_eq!(denials(&node), [one.clone(), one]);
    }

    /// The order of the end: the workspace goes first, then the daemon waits for room.
    #[test]
    fn the_end_waits_for_room_in_the_spool_after_the_workspace_is_gone() {
        const CAP: u64 = 4 << 20;
        let node = Node::with(Options {
            cap: CAP,
            old_bytes: CAP / 2,
            ..Options::default()
        });
        let (run, egress) = start(20);
        refused(&run, "a.example:1");
        for size in [10_000, 500, 0] {
            let filler = pb::PlatformEvent {
                event_id: "x".repeat(size),
                ..Default::default()
            };
            while lock(&node.spool).append(vec![filler.clone()]).is_ok() {}
        }
        let work = node.tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let mut space = Some(node.shared.parts.workspace(&work, "a-1").unwrap());
        thread::scope(|scope| {
            scope.spawn(|| {
                node.until("the workspace is deleted", || !work.join("a-1").exists());
                thread::sleep(RETRY_FULL);
                lock(&node.spool).ack(node.old.0, node.old.1);
            });
            egress.finish(&node.shared, &mut space);
        });
        assert!(space.is_none());
        let found: Vec<_> = node.daemon_events();
        assert!(found.iter().any(|e| matches!(
            e.payload,
            Some(pb::platform_event::Payload::ExecutionProgress(_))
        )));
    }

    /// An attempt that does not tick for long: the lines fill the queue, the number stays.
    #[test]
    fn a_full_queue_counts_what_it_loses_and_keeps_the_latest_denial() {
        let (send, reports) = mpsc::sync_channel(1);
        let lost = Arc::new(AtomicU64::new(0));
        let latest = Arc::default();
        let report = hand(send, Arc::clone(&lost), Arc::clone(&latest));
        for refusals in 1..=3 {
            report(Report::RefusedRest { refusals });
        }
        let denied = |count| Denied {
            host: "a.example".to_owned(),
            port: 1,
            count,
        };
        report(Report::Denied(denied(5)));
        report(Report::Denied(denied(9)));
        assert_eq!(lost.load(Ordering::SeqCst), 2);
        assert_eq!(reports.try_recv(), Ok(Report::RefusedRest { refusals: 1 }));
        assert_eq!(*lock(&latest), Some(denied(9)));
    }

    #[test]
    fn each_report_has_a_line_with_the_decision_and_the_ids() {
        let e = entry(1);
        let ids = format!("execution={} correlation={}", e.execution, e.correlation);
        let host = || "a.example".to_owned();
        for (report, what) in [
            (
                Report::Refused {
                    host: host(),
                    port: 1,
                },
                "decision=refused host=a.example port=1",
            ),
            (
                Report::Allowed {
                    host: host(),
                    port: 2,
                    sent: 3,
                    received: 4,
                },
                "decision=allowed host=a.example port=2 sent=3 received=4",
            ),
            (
                Report::Rest(Rest {
                    connections: 5,
                    sent: 6,
                    received: 7,
                }),
                "decision=allowed connections=5 sent=6 received=7",
            ),
            (
                Report::RefusedRest { refusals: 8 },
                "decision=refused refusals=8",
            ),
            (
                Report::Denied(Denied {
                    host: host(),
                    port: 1,
                    count: 9,
                }),
                "event=policy.denied written=false count=9",
            ),
        ] {
            assert_eq!(line(&report, &e), format!("egress: {what} {ids}"));
        }
    }
}

//! JSON log subscriber (docs/specs/WB-003-tasks.md 2.16).
//!
//! A hand-written `tracing::Subscriber`: one line per event on stdout, the eight fixed keys
//! `ts level service version instance_id kind msg target` first, then the event fields. Spans are
//! ignored (M1 uses events only). Nothing here reads a request, a header or a secret: callers pass
//! only the fields they want logged.

#![cfg_attr(
    not(test),
    expect(dead_code, reason = "used by B-08 (serve) and B-09 (main)")
)]

use std::io::Write;
use std::panic::PanicHookInfo;

use serde_json::{Map, Value};
use time::OffsetDateTime;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};
use uuid::Uuid;

use crate::config::LogFormat;

/// Keys no event field may replace. `kind` and `message` are consumed (`kind`, `msg`) before this
/// check; the others are dropped when an event field carries the same name.
const FIXED_KEYS: [&str; 8] = [
    "ts",
    "level",
    "service",
    "version",
    "instance_id",
    "kind",
    "msg",
    "target",
];

type Sink = Box<dyn Fn(&[u8]) + Send + Sync>;

struct Logger {
    format: LogFormat,
    max: Level,
    service: &'static str,
    version: &'static str,
    instance_id: String,
    /// Gets one whole line (with its `\n`) per call.
    sink: Sink,
}

/// Installs the subscriber and the panic hook. Does nothing if a global subscriber exists already.
/// Global state: no unit test calls it; Q-03 `a_logs_metrics` reads the real output.
#[cfg_attr(test, expect(dead_code, reason = "used by B-09 (main); no unit test"))]
pub fn init(
    format: LogFormat,
    level: Level,
    service: &'static str,
    version: &'static str,
    instance_id: Uuid,
) {
    let logger = Logger {
        format,
        max: level,
        service,
        version,
        instance_id: instance_id.to_string(),
        sink: Box::new(|line| {
            // One `write_all` on the locked handle: lines of two threads never interleave.
            // A write error (closed stdout) cannot be reported anywhere better; drop it.
            let _ = std::io::stdout().lock().write_all(line);
        }),
    };
    if tracing::subscriber::set_global_default(logger).is_err() {
        return;
    }
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        tracing::error!(kind = "panic", location = %location, "{}", panic_text(info));
    }));
}

fn panic_text(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic with a non-text payload".to_owned()
    }
}

/// RFC 3339 UTC, millisecond precision, `Z` (docs/p0/09 section 6). `time`'s own RFC 3339 writer
/// prints nanoseconds, so the parts are written by hand.
fn format_ts(t: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    )
}

/// Event fields in a map; `message` comes from the format string of the event macro.
#[derive(Default)]
struct Fields(Map<String, Value>);

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0
            .insert(field.name().to_owned(), Value::String(format!("{value:?}")));
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0
            .insert(field.name().to_owned(), Value::String(value.to_owned()));
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.0.insert(field.name().to_owned(), value.into());
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.0.insert(field.name().to_owned(), value.into());
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.0.insert(field.name().to_owned(), value.into());
    }
    fn record_f64(&mut self, field: &Field, value: f64) {
        // NaN and infinity have no JSON number: keep them as text.
        let v = serde_json::Number::from_f64(value)
            .map_or_else(|| Value::String(value.to_string()), Value::Number);
        self.0.insert(field.name().to_owned(), v);
    }
    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.0
            .insert(field.name().to_owned(), Value::String(value.to_string()));
    }
}

fn text_of(v: Value) -> String {
    match v {
        Value::String(s) => s,
        other => other.to_string(),
    }
}

impl Logger {
    fn line(&self, event: &Event<'_>) -> String {
        let ts = format_ts(OffsetDateTime::now_utc());
        let mut fields = Fields::default();
        event.record(&mut fields);
        let mut map = fields.0;
        let msg = map.remove("message").map(text_of).unwrap_or_default();
        let kind = map.remove("kind").map_or_else(|| "log".to_owned(), text_of);
        // An event field never replaces one of the eight keys: the colliding field is dropped.
        map.retain(|k, _| !FIXED_KEYS.contains(&k.as_str()));
        let level = event.metadata().level().as_str().to_ascii_lowercase();
        let target = event.metadata().target();
        match self.format {
            LogFormat::Json => {
                // Built by hand so the fixed keys come first.
                let mut s = String::from("{");
                for (k, v) in [
                    ("ts", ts.as_str()),
                    ("level", level.as_str()),
                    ("service", self.service),
                    ("version", self.version),
                    ("instance_id", self.instance_id.as_str()),
                    ("kind", kind.as_str()),
                    ("msg", msg.as_str()),
                    ("target", target),
                ] {
                    if s.len() > 1 {
                        s.push(',');
                    }
                    push_pair(&mut s, k, &Value::String(v.to_owned()));
                }
                for (k, v) in &map {
                    s.push(',');
                    push_pair(&mut s, k, v);
                }
                s.push_str("}\n");
                s
            }
            LogFormat::Text => {
                let mut s = format!(
                    "{ts} {level:<5} {} {kind} {target}: {}",
                    self.service,
                    one_line(&msg)
                );
                for (k, v) in &map {
                    s.push(' ');
                    s.push_str(&one_line(k));
                    s.push('=');
                    s.push_str(&one_line(&text_of(v.clone())));
                }
                s.push('\n');
                s
            }
        }
    }
}

fn push_pair(s: &mut String, key: &str, value: &Value) {
    // Serialising a string key and a `Value` cannot fail.
    s.push_str(&Value::String(key.to_owned()).to_string());
    s.push(':');
    s.push_str(&value.to_string());
}

/// Text format: a value never starts a second line (no log forging through a newline).
fn one_line(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

impl Subscriber for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        // More verbose levels compare greater in `tracing`.
        metadata.is_event() && *metadata.level() <= self.max
    }

    // Spans are never enabled, so these are reached only by a span that bypasses `enabled`.
    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _span: &Id, _values: &Record<'_>) {}
    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
    fn enter(&self, _span: &Id) {}
    fn exit(&self, _span: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let line = self.line(event);
        (self.sink)(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use time::Month;

    use super::*;

    const ID: &str = "0198a000-0000-7000-8000-000000000001";

    fn capture(format: LogFormat, max: Level, f: impl FnOnce()) -> String {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let sink = buf.clone();
        let logger = Logger {
            format,
            max,
            service: "wb-server",
            version: "9.9.9",
            instance_id: ID.to_owned(),
            sink: Box::new(move |b| sink.lock().unwrap().extend_from_slice(b)),
        };
        tracing::subscriber::with_default(logger, f);
        let bytes = buf.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    fn json_lines(out: &str) -> Vec<Map<String, Value>> {
        out.lines()
            .map(|l| match serde_json::from_str(l).unwrap() {
                Value::Object(m) => m,
                other => panic!("not an object: {other}"),
            })
            .collect()
    }

    fn keys(m: &Map<String, Value>) -> Vec<&str> {
        let mut k: Vec<&str> = m.keys().map(String::as_str).collect();
        k.sort_unstable();
        k
    }

    #[test]
    fn a_line_has_the_eight_keys_plus_event_fields() {
        let out = capture(LogFormat::Json, Level::INFO, || {
            tracing::info!(user = 7u64, ok = true, name = "x", "hello {}", "world");
        });
        assert!(out.ends_with("}\n") && out.matches('\n').count() == 1);
        let lines = json_lines(&out);
        let m = &lines[0];
        assert_eq!(
            keys(m),
            [
                "instance_id",
                "kind",
                "level",
                "msg",
                "name",
                "ok",
                "service",
                "target",
                "ts",
                "user",
                "version"
            ]
        );
        assert_eq!(m["msg"], "hello world");
        assert_eq!(m["kind"], "log");
        assert_eq!(m["level"], "info");
        assert_eq!(m["service"], "wb-server");
        assert_eq!(m["version"], "9.9.9");
        assert_eq!(m["instance_id"], ID);
        assert_eq!(m["target"], module_path!());
        assert_eq!(m["user"], 7);
        assert_eq!(m["ok"], true);
        assert_eq!(m["name"], "x");
        // The fixed keys come first, in the documented order.
        assert!(out.starts_with("{\"ts\":\""));
        assert!(
            out.find("\"level\"").unwrap() < out.find("\"service\"").unwrap()
                && out.find("\"instance_id\"").unwrap() < out.find("\"msg\"").unwrap()
        );
    }

    #[test]
    fn ts_is_rfc3339_utc_with_milliseconds() {
        let out = capture(LogFormat::Json, Level::INFO, || tracing::info!("x"));
        let ts = json_lines(&out)[0]["ts"].as_str().unwrap().to_owned();
        let b = ts.as_bytes();
        assert_eq!(ts.len(), 24, "{ts}");
        assert_eq!(
            (b[4], b[7], b[10], b[13], b[16], b[19], b[23]),
            (b'-', b'-', b'T', b':', b':', b'.', b'Z')
        );
        assert!(
            ts.bytes()
                .enumerate()
                .all(|(i, c)| matches!(i, 4 | 7 | 10 | 13 | 16 | 19 | 23) || c.is_ascii_digit())
        );
    }

    #[test]
    fn format_ts_pads_and_truncates_to_milliseconds() {
        let t = time::Date::from_calendar_date(2026, Month::January, 2)
            .unwrap()
            .with_hms_nano(3, 4, 5, 6_789_999)
            .unwrap()
            .assume_utc();
        assert_eq!(format_ts(t), "2026-01-02T03:04:05.006Z");
    }

    #[test]
    fn kind_comes_from_the_event_field() {
        let out = capture(LogFormat::Json, Level::INFO, || {
            tracing::info!(kind = "access", status = 200u64, "request");
        });
        let m = &json_lines(&out)[0];
        assert_eq!(m["kind"], "access");
        assert_eq!(keys(m).iter().filter(|k| **k == "kind").count(), 1);
        assert_eq!(m["status"], 200);
    }

    #[test]
    fn an_event_field_never_replaces_a_fixed_key() {
        let out = capture(LogFormat::Json, Level::INFO, || {
            tracing::info!(
                ts = "forged",
                level = "forged",
                service = "forged",
                version = "forged",
                instance_id = "forged",
                msg = "forged",
                target = "forged",
                extra = 1u64,
                "real"
            );
        });
        let lines = json_lines(&out);
        let m = &lines[0];
        assert_eq!(
            keys(m),
            [
                "extra",
                "instance_id",
                "kind",
                "level",
                "msg",
                "service",
                "target",
                "ts",
                "version"
            ]
        );
        assert!(!out.contains("forged"));
        assert_eq!(m["msg"], "real");
        assert_eq!(m["level"], "info");
    }

    #[test]
    fn spans_before_and_around_an_event_do_not_break_the_line() {
        let out = capture(LogFormat::Json, Level::TRACE, || {
            let outer = tracing::info_span!("outer", a = 1);
            assert!(outer.is_none(), "spans are never enabled");
            let _g = outer.enter();
            let inner = tracing::debug_span!("inner");
            inner.in_scope(|| tracing::warn!("inside"));
            tracing::info!("after");
        });
        let lines = json_lines(&out);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["msg"], "inside");
        assert_eq!(lines[0]["level"], "warn");
        assert_eq!(lines[1]["msg"], "after");
        assert_eq!(keys(&lines[0]).len(), 8);
    }

    #[test]
    fn span_callbacks_tolerate_a_span_that_bypasses_enabled() {
        let logger = Logger {
            format: LogFormat::Json,
            max: Level::INFO,
            service: "s",
            version: "v",
            instance_id: String::new(),
            sink: Box::new(|_| {}),
        };
        let id = Id::from_u64(5);
        logger.record_follows_from(&id, &id);
        logger.enter(&id);
        logger.exit(&id);
    }

    #[test]
    fn level_filter_follows_the_configured_level() {
        for (max, expect) in [
            (Level::ERROR, vec!["error"]),
            (Level::WARN, vec!["error", "warn"]),
            (Level::INFO, vec!["error", "warn", "info"]),
            (Level::DEBUG, vec!["error", "warn", "info", "debug"]),
            (
                Level::TRACE,
                vec!["error", "warn", "info", "debug", "trace"],
            ),
        ] {
            let out = capture(LogFormat::Json, max, || {
                tracing::error!("e");
                tracing::warn!("w");
                tracing::info!("i");
                tracing::debug!("d");
                tracing::trace!("t");
            });
            let got: Vec<String> = json_lines(&out)
                .iter()
                .map(|m| m["level"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(got, expect, "{max}");
        }
    }

    #[test]
    fn a_message_with_a_newline_or_quote_stays_one_json_line() {
        let out = capture(LogFormat::Json, Level::INFO, || {
            tracing::info!(note = "a\nb\"c", "line1\nline2 \u{1b}[31m");
        });
        assert_eq!(out.matches('\n').count(), 1);
        let m = &json_lines(&out)[0];
        assert_eq!(m["msg"], "line1\nline2 \u{1b}[31m");
        assert_eq!(m["note"], "a\nb\"c");
    }

    #[test]
    fn text_format_is_one_line_per_event_and_escapes_control_characters() {
        let out = capture(LogFormat::Text, Level::INFO, || {
            tracing::info!(
                kind = "access",
                note = "a\nb",
                n = 3u64,
                "hi\r\nforged line"
            );
        });
        assert_eq!(out.matches('\n').count(), 1, "{out:?}");
        assert!(out.contains(" info  wb-server access "), "{out}");
        assert!(out.contains("hi\\r\\nforged line"), "{out}");
        assert!(out.contains("note=a\\nb") && out.contains("n=3"), "{out}");
    }

    #[test]
    fn float_and_error_fields_become_json_values() {
        let out = capture(LogFormat::Json, Level::INFO, || {
            let e = std::io::Error::other("boom");
            tracing::info!(
                f = 1.5f64,
                nan = f64::NAN,
                err = &e as &dyn std::error::Error,
                "x"
            );
        });
        let m = &json_lines(&out)[0];
        assert_eq!(m["f"], 1.5);
        assert_eq!(m["nan"], "NaN");
        assert_eq!(m["err"], "boom");
    }

    #[test]
    fn panic_text_reads_str_string_and_other_payloads() {
        // `PanicHookInfo` cannot be built by hand, so catch real panics through a scoped hook.
        // The hook is process-wide: keep the panics in one test and restore the old hook.
        let texts = Arc::new(Mutex::new(Vec::new()));
        let sink = texts.clone();
        let old = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            sink.lock().unwrap().push(panic_text(info));
        }));
        let _ = std::panic::catch_unwind(|| panic!("static text"));
        let _ = std::panic::catch_unwind(|| panic!("formatted {}", 7));
        let _ = std::panic::catch_unwind(|| std::panic::panic_any(5u8));
        std::panic::set_hook(old);
        let got = texts.lock().unwrap().clone();
        assert!(got.contains(&"static text".to_owned()), "{got:?}");
        assert!(got.contains(&"formatted 7".to_owned()), "{got:?}");
        assert!(
            got.contains(&"panic with a non-text payload".to_owned()),
            "{got:?}"
        );
    }
}

//! `wb-server break-glass` (WB-009 2.5, 2.6, 2.8; ADR-0028): owner role, one command per process,
//! no logging. The searched value stays in `Secret`: it goes into no SQL, argument, output or error.

use std::io::{BufRead, Write};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use serde_json::json;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_store::audit::NewAudit;

use crate::api::auth::password::Secret;

const COMMAND: &str = "break-glass";
const URL_VAR: &str = "WB_MIGRATION_DATABASE_URL";
const MIN_VALUE_CHARS: usize = 8;
const MAX_VALUE_BYTES: usize = 4096;
/// Rows of one page of the search.
const PAGE: i64 = 500;

/// Printed after a redaction (WB-009.md "What break-glass removes and what it cannot").
const NOT_CHANGED: &str = "Not changed by this command:\n\
    - policy snapshots, agent definitions, task inputs and outputs, other tables and other columns\n\
    - quarantine placeholders and evidence\n\
    - other parts of a secret that is split over several events\n\
    - files on the node: daemon spool, workers, artifacts, logs, transcripts\n\
    - exports and reports\n\
    - database backups and dumps: restoring one brings the secret back and drops the record above\n\
    - old row versions, WAL, replicas, disk and VM snapshots, server and Postgres logs\n\
    - anything a person, a browser or a model provider has read already\n";

/// Printed after every search, so that "nothing found" does not mislead.
const NOT_SEARCHED: &str = "Only `payload` of events and `details` of audit records were searched. \
    A secret split over several events is not found. Other tables, files, logs and backups were \
    not searched.";

/// The second line after every search.
const HOW_COMPARED: &str = "The value is compared exactly, with case and spaces. Found forms: \
    plain, JSON-escaped, URL-encoded, base64 without line breaks. Other encodings and cut texts \
    can be missed. Rows stored while the search ran can be missing: run it again. 0 found is no proof.";

/// Beginnings of well-known keys: the ticket and the name are stored for ever.
const KEY_MARKS: [&str; 3] = ["AKIA", "ghp_", "github_pat_"];
/// Refused only at the start of a word: `task-12` and `Fisk-Jones` hold it too.
const WORD_KEY_MARK: &str = "sk-";
/// A longer word in a name is taken for a pasted secret.
const MAX_NAME_WORD: usize = 40;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Redact {
        target: Target,
        reason: &'static str,
        ticket: String,
        operator: String,
    },
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Event { stream_id: Uuid, seq: i64 },
    Audit(Uuid),
}

/// The words after `break-glass`. `None` is a usage error (exit 2); nothing of it is echoed.
pub fn parse(words: &[&str]) -> Option<Command> {
    match words {
        ["search"] => Some(Command::Search),
        ["redact", flags @ ..] => redact_flags(flags),
        _ => None,
    }
}

/// Each option once, in any order, with exactly one target.
fn redact_flags(flags: &[&str]) -> Option<Command> {
    let (mut event, mut audit, mut reason, mut ticket, mut operator) =
        (None, None, None, None, None);
    let mut confirm = false;
    let mut it = flags.iter();
    while let Some(flag) = it.next() {
        let slot = match *flag {
            "--confirm" if !confirm => {
                confirm = true;
                continue;
            }
            "--event" => &mut event,
            "--audit" => &mut audit,
            "--reason" => &mut reason,
            "--ticket" => &mut ticket,
            "--operator" => &mut operator,
            _ => return None,
        };
        if slot.replace(*it.next()?).is_some() {
            return None;
        }
    }
    let target = match (event, audit) {
        (Some(event), None) => {
            let (stream_id, seq) = event.split_once(',')?;
            Target::Event {
                stream_id: Uuid::parse_str(stream_id).ok()?,
                seq: seq.parse().ok().filter(|seq| *seq >= 1)?,
            }
        }
        (None, Some(id)) => Target::Audit(Uuid::parse_str(id).ok()?),
        _ => return None,
    };
    let reason = reason?;
    let reason = wb_store::break_glass::REASONS
        .into_iter()
        .find(|r| *r == reason)?;
    let ticket = ticket.filter(|t| {
        (1..=32).contains(&t.len())
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._/#-".contains(c))
    })?;
    let operator = operator.filter(|o| {
        (1..=100).contains(&o.chars().count())
            && !o.trim().is_empty()
            && o.chars()
                .all(|c| c.is_alphanumeric() || " .-_@'".contains(c))
    })?;
    if [ticket, operator].iter().any(|v| {
        KEY_MARKS.iter().any(|mark| v.contains(mark))
            || v.match_indices(WORD_KEY_MARK)
                .any(|(at, _)| !v[..at].ends_with(char::is_alphanumeric))
    }) || operator
        .split_whitespace()
        .any(|word| word.chars().count() > MAX_NAME_WORD)
    {
        return None;
    }
    confirm.then(|| Command::Redact {
        target,
        reason,
        ticket: ticket.to_owned(),
        operator: operator.to_owned(),
    })
}

/// Exit 0 done (also "nothing found"), 1 refused or failed.
pub fn run(
    command: &Command,
    lookup: &dyn Fn(&str) -> Option<String>,
    terminal: bool,
    prompt: &mut dyn FnMut(&str) -> std::io::Result<String>,
    stdin: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let Some(url) = lookup(URL_VAR) else {
        return crate::fail(err, COMMAND, &format!("{URL_VAR}: is required"));
    };
    let done = match command {
        Command::Redact {
            target,
            reason,
            ticket,
            operator,
        } => crate::block_on(redact(&url, *target, reason, ticket, operator)).map(|report| {
            let report = report?;
            // The redaction is committed: if stdout is gone, the values go to stderr.
            out.write_all(report.as_bytes())
                .and_then(|()| out.flush())
                .map_err(|_| format!("committed, but stdout cannot be written:\n{report}"))
        }),
        Command::Search => match read_value(terminal, prompt, stdin) {
            Ok(value) => crate::block_on(search(&url, &value, out)),
            Err(reason) => return crate::fail(err, COMMAND, &reason),
        },
    };
    match done {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => crate::fail(err, COMMAND, &e),
        Err(e) => crate::fail(err, COMMAND, &format!("cannot start the runtime: {e}")),
    }
}

/// The owner connection, after the refusals of 2.5. The pool must live as long as the connection.
async fn open(url: &str) -> Result<(wb_store::Db, wb_store::db::Conn), String> {
    let db = wb_store::Db::connect_owner(url)
        .await
        .map_err(|e| format!("{URL_VAR}: {e}"))?;
    let conn = db.client().await.map_err(|e| e.to_string())?;
    match wb_store::break_glass::get_refusal(&conn).await {
        Ok(None) => Ok((db, conn)),
        Ok(Some(why)) => Err(why.to_owned()),
        Err(e) => Err(e.to_string()),
    }
}

/// The end of every error of `redact` before its commit.
fn unchanged(why: impl std::fmt::Display) -> String {
    format!("{why}\nnothing was changed")
}

/// One redaction in one transaction (2.8): rows first, the audit lock last. Returns what to print
/// after the commit.
async fn redact(
    url: &str,
    target: Target,
    reason: &str,
    ticket: &str,
    operator: &str,
) -> Result<String, String> {
    let text = |e: wb_store::StoreError| unchanged(e);
    let (_db, mut conn) = open(url).await.map_err(unchanged)?;
    let tx = wb_store::db::begin(&mut conn).await.map_err(text)?;
    let (redacted, target_type, target_id, shown) = match target {
        Target::Event { stream_id, seq } => (
            wb_store::break_glass::set_event_tombstone(&tx, stream_id, seq, reason).await,
            "platform_event",
            format!("{stream_id},{seq}"),
            format!("event {stream_id},{seq}"),
        ),
        Target::Audit(id) => (
            wb_store::break_glass::set_audit_tombstone(&tx, id, reason).await,
            "audit_record",
            id.to_string(),
            format!("audit {id}"),
        ),
    };
    let redacted = match redacted.map_err(text)? {
        Ok(redacted) => redacted,
        // Also the answer to a run whose commit was stored and whose answer was lost: the values to
        // keep outside the database are printed again.
        Err(why @ wb_store::break_glass::Refusal::AlreadyRedacted) => {
            let record = wb_store::break_glass::get_redaction_record(&tx, target_type, &target_id)
                .await
                .map_err(text)?;
            return Err(unchanged(match record {
                Some((chain_seq, hash)) => format!(
                    "{why}\nrecord of that redaction: chain_seq {chain_seq} hash {}",
                    hex(&hash)
                ),
                None => format!("{why}\nno data.break_glass record names this target"),
            }));
        }
        Err(why) => return Err(unchanged(why)),
    };
    let record = wb_store::audit::append(
        &tx,
        &NewAudit {
            organization_id: redacted.organization_id,
            actor_type: ActorType::System,
            actor_id: None,
            action: "data.break_glass",
            target_type,
            target_id: Some(target_id),
            outcome: AuditOutcome::Success,
            correlation_id: None,
            details: json!({
                "reason": reason,
                "ticket": ticket,
                "operator": operator,
                "newContentSha256": redacted.new_content_sha256,
            }),
            client_ip: None,
        },
    )
    .await
    .map_err(text)?;
    wb_store::db::commit(tx).await.map_err(|e| {
        format!(
            "{e}: the redaction may be stored; run the same command again, \
             \"redacted already\" means that it was\n\
             that run also prints the chain_seq and hash of the record"
        )
    })?;
    let hash = hex(&record.hash);
    Ok(format!(
        "redacted {shown}\n\
         audit record of it: chain_seq {} hash {hash}\n\
         Keep these two values outside the database.\n\
         Rotate the secret now: removing it here does not make it safe again.\n\
         {NOT_CHANGED}",
        record.chain_seq
    ))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lists the events and audit records that hold the value. Plain reads only; the value is compared
/// in this process.
async fn search(url: &str, value: &Secret, out: &mut dyn Write) -> Result<(), String> {
    const NO_OUTPUT: &str = "cannot write to stdout";
    let text = |e: wb_store::StoreError| e.to_string();
    let (_db, conn) = open(url).await?;
    let forms = forms(&value.0);
    let mut found = 0u64;
    let mut after = (Uuid::nil(), 0);
    loop {
        let page = wb_store::break_glass::list_event_page(&conn, after, PAGE)
            .await
            .map_err(text)?;
        let Some(last) = page.last() else { break };
        after = (last.0, last.1);
        for (stream_id, seq, json) in &page {
            if holds(json, &forms)? {
                found += 1;
                writeln!(out, "event {stream_id},{seq}").map_err(|_| NO_OUTPUT)?;
            }
        }
    }
    let mut after = 0;
    loop {
        let page = wb_store::break_glass::list_audit_page(&conn, after, PAGE)
            .await
            .map_err(text)?;
        let Some(last) = page.last() else { break };
        after = last.0;
        for (_, id, json) in &page {
            if holds(json, &forms)? {
                found += 1;
                writeln!(out, "audit {id}").map_err(|_| NO_OUTPUT)?;
            }
        }
    }
    writeln!(out, "{found} found. {NOT_SEARCHED}\n{HOW_COMPARED}")
        .and_then(|()| out.flush())
        .map_err(|_| NO_OUTPUT.to_owned())
}

/// One value: a prompt without echo, asked once, or one line of stdin as `admin create` reads it.
fn read_value(
    terminal: bool,
    prompt: &mut dyn FnMut(&str) -> std::io::Result<String>,
    stdin: &mut dyn BufRead,
) -> Result<Secret, &'static str> {
    const UNREADABLE: &str = "cannot read the value";
    let value = if terminal {
        prompt("Value to search for: ").map_err(|_| UNREADABLE)?
    } else {
        // Room for the longest value, `\r\n` and one byte that shows a longer line.
        let (line, _) =
            crate::read_line(stdin, MAX_VALUE_BYTES as u64 + 3).map_err(|_| UNREADABLE)?;
        String::from_utf8(line).map_err(|_| "the value is not valid UTF-8")?
    };
    if value.chars().count() < MIN_VALUE_CHARS || value.len() > MAX_VALUE_BYTES {
        return Err("the value needs at least 8 characters and at most 4096 bytes, on one line");
    }
    Ok(Secret(value))
}

/// The value and its encoded forms (2.8, 08 section 9); the plain value is first. `value` has at
/// least 8 bytes, so no form is empty.
fn forms(value: &str) -> Vec<Secret> {
    let bytes = value.as_bytes();
    let (mut upper, mut lower) = (String::new(), String::new());
    for &b in bytes {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            upper.push(b.into());
            lower.push(b.into());
        } else {
            upper.push_str(&format!("%{b:02X}"));
            lower.push_str(&format!("%{b:02x}"));
        }
    }
    // Inside a string that holds JSON, which may hold JSON again (`argumentsExcerpt`).
    let escape = |s: &str| {
        let quoted = serde_json::Value::from(s).to_string();
        quoted[1..quoted.len() - 1].to_owned()
    };
    let once = escape(value);
    let twice = escape(&once);
    let mut forms = vec![value.to_owned(), upper, lower, once, twice];
    // The part of the base64 text that does not depend on what stands around the value.
    for skip in 0..3 {
        let rest = &bytes[skip..];
        let whole = &rest[..rest.len() / 3 * 3];
        forms.push(STANDARD_NO_PAD.encode(whole));
        forms.push(URL_SAFE_NO_PAD.encode(whole));
    }
    // Each of them gives the value away, so each is a `Secret`.
    forms.into_iter().map(Secret).collect()
}

/// Whether a string or a key of this `jsonb::text` holds a form of the value, or a number holds
/// the plain value. The text is scanned, not parsed into a tree: a number keeps all its digits.
fn holds(json: &str, forms: &[Secret]) -> Result<bool, &'static str> {
    const UNREADABLE: &str = "a stored value cannot be read";
    let bytes = json.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let mut end = i + 1;
                while end < bytes.len() && bytes[end] != b'"' {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                let token = json.get(i..=end).ok_or(UNREADABLE)?;
                let string: String = serde_json::from_str(token).map_err(|_| UNREADABLE)?;
                if forms.iter().any(|f| string.contains(f.0.as_str())) {
                    return Ok(true);
                }
                i = end + 1;
            }
            b'-' | b'0'..=b'9' => {
                let number = bytes[i..]
                    .iter()
                    .take_while(|b| b"-+.eE0123456789".contains(b))
                    .count();
                if json[i..i + number].contains(forms[0].0.as_str()) {
                    return Ok(true);
                }
                i += number;
            }
            _ => i += 1,
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::node_gateway::testing::TestDb;

    /// Holds characters that the URL form and the JSON text write differently.
    const SECRET: &str = "s3cr3t/zz9 \"q\"+ü>?~~";
    const ID: &str = "0193a7f0-0000-7000-8000-000000000001";

    fn redact_words<'a>(target: &'a str, value: &'a str) -> [&'a str; 10] {
        [
            "redact",
            target,
            value,
            "--reason",
            "secret_leaked",
            "--ticket",
            "INC-7",
            "--operator",
            "Ada O'Neil",
            "--confirm",
        ]
    }

    #[test]
    fn redact_takes_each_option_once_with_one_target() {
        let target = format!("{ID},4");
        assert_eq!(
            parse(&redact_words("--event", &target)),
            Some(Command::Redact {
                target: Target::Event {
                    stream_id: Uuid::parse_str(ID).unwrap(),
                    seq: 4
                },
                reason: "secret_leaked",
                ticket: "INC-7".into(),
                operator: "Ada O'Neil".into(),
            })
        );
        let any_order = [
            "redact",
            "--confirm",
            "--operator",
            "Nguyễn A",
            "--ticket",
            "a._/#-9",
            "--reason",
            "secret_suspected",
            "--audit",
            ID,
        ];
        assert!(matches!(
            parse(&any_order),
            Some(Command::Redact {
                target: Target::Audit(_),
                reason: "secret_suspected",
                ..
            })
        ));
        assert_eq!(parse(&["search"]), Some(Command::Search));
    }

    #[test]
    fn sk_inside_a_word_is_no_key() {
        for (ticket, operator) in [("task-12", "Fisk-Jones"), ("desk-4", "Ada O'Neil")] {
            let mut words = redact_words("--audit", ID);
            (words[6], words[8]) = (ticket, operator);
            assert!(parse(&words).is_some(), "{ticket} {operator}");
        }
    }

    #[test]
    fn a_wrong_command_line_is_a_usage_error() {
        let good = redact_words("--audit", ID);
        assert!(parse(&good).is_some());
        // Each case is the good line with one change.
        let with = |at: usize, word: &'static str| {
            let mut words = good.to_vec();
            words[at] = word;
            words
        };
        let without = |from: usize, to: usize| {
            let mut words = good.to_vec();
            words.drain(from..to);
            words
        };
        let extra = |more: &[&'static str]| [good.as_slice(), more].concat();
        let long_ticket = "t".repeat(33);
        let long_name = "nnnn ".repeat(20) + "n";
        let mut cases: Vec<Vec<&str>> = vec![
            vec![],
            vec!["redact"],
            vec!["search", SECRET],
            vec!["delete"],
            without(9, 10),
            without(1, 3),
            without(3, 5),
            without(5, 7),
            without(7, 9),
            with(1, "--secret-ref"),
            with(1, "--artifact"),
            with(2, "not-a-uuid"),
            with(4, "personal_data"),
            with(6, ""),
            with(6, "two words"),
            with(6, "tïcket"),
            with(8, ""),
            with(8, "   "),
            with(8, "a;b"),
            with(8, "a\nb"),
            // Looks like a key.
            with(6, "sk-live-1"),
            with(6, "INC/AKIA1234"),
            with(6, "ghp_abc"),
            with(6, "github_pat_1"),
            with(8, "Ada sk-live-1"),
            with(6, "INC/sk-ant-1"),
            with(6, "#sk-1"),
            with(8, "Ada_sk-ant-1"),
            with(8, "AKIAABCDEFGH"),
            with(8, "ghp_abc"),
            with(8, "github_pat_1"),
            with(8, "Ada aaaaaaaaaabbbbbbbbbbccccccccccddddddddddx"),
            extra(&["--confirm"]),
            extra(&["--ticket", "T2"]),
            extra(&["--event", "0193a7f0-0000-7000-8000-000000000001,1"]),
            extra(&["--reason"]),
            extra(&["more"]),
        ];
        let mut long = good.to_vec();
        long[6] = &long_ticket;
        cases.push(long);
        // 101 characters in words that are short enough.
        let mut long = good.to_vec();
        long[8] = &long_name;
        cases.push(long);
        for target in [
            ID.to_owned(),
            format!("{ID},0"),
            format!("{ID},-1"),
            format!("{ID},x"),
            "x,1".to_owned(),
        ] {
            assert_eq!(parse(&redact_words("--event", &target)), None, "{target}");
        }
        for words in cases {
            assert_eq!(parse(&words), None, "{words:?}");
        }
        // The limits themselves are accepted.
        let (ticket, name) = (
            "t".repeat(32),
            format!("{} {} {}", "n".repeat(40), "m".repeat(40), "o".repeat(18)),
        );
        let mut limits = good.to_vec();
        (limits[6], limits[8]) = (&ticket, &name);
        assert!(parse(&limits).is_some());
    }

    #[test]
    fn a_string_a_key_or_a_number_that_holds_a_form_of_the_value_is_found() {
        let forms = forms(SECRET);
        let stored = |v: serde_json::Value| {
            // As Postgres writes `jsonb`: a space after `:` and `,`.
            serde_json::to_string_pretty(&v).unwrap()
        };
        let found = |v: serde_json::Value| holds(&stored(v), &forms).unwrap();
        assert!(found(json!({ "a": [1, { "b": format!("x {SECRET} y") }] })));
        assert!(found(json!({ SECRET: 1 })));
        assert!(found(
            json!({ "a": "s3cr3t%2Fzz9%20%22q%22%2B%C3%BC%3E%3F~~" })
        ));
        assert!(found(
            json!({ "a": "s3cr3t%2fzz9%20%22q%22%2b%c3%bc%3e%3f~~" })
        ));
        for prefix in ["", "a", "ab"] {
            let inside = format!("{prefix}{SECRET}tail");
            assert!(
                found(json!({ "a": STANDARD_NO_PAD.encode(&inside) })),
                "{prefix}"
            );
            assert!(
                found(json!({ "a": URL_SAFE_NO_PAD.encode(&inside) })),
                "{prefix}"
            );
        }
        assert!(!found(
            json!({ "a": "s3cr3t/zz9", "b": [null, true, 12, -1.5] })
        ));
        // A broken value: not the whole of it in one string.
        assert!(!found(json!({ "a": &SECRET[..10], "b": &SECRET[10..] })));
    }

    #[test]
    fn a_value_inside_json_that_a_string_holds_is_found() {
        for value in [SECRET, r"C:\keys\a1b2c3"] {
            let forms = forms(value);
            let once = json!({ "token": value }).to_string();
            let twice = json!({ "body": once }).to_string();
            for excerpt in [&once, &twice] {
                let stored = json!({ "argumentsExcerpt": excerpt }).to_string();
                assert!(holds(&stored, &forms).unwrap(), "{stored}");
            }
        }
    }

    #[test]
    fn a_secret_of_30_digits_stored_as_a_number_is_found() {
        let forms = forms("123456789012345678901234567890");
        assert!(holds(r#"{"n": 123456789012345678901234567890}"#, &forms).unwrap());
        assert!(holds(r#"[-1234567890123456789012345678901.5]"#, &forms).unwrap());
        assert!(!holds(r#"{"n": 123456789012345678901234567891}"#, &forms).unwrap());
        // Digits inside a string are a string; the scan goes on after it.
        assert!(
            holds(
                r#"{"a": "\"1", "n": 123456789012345678901234567890}"#,
                &forms
            )
            .unwrap()
        );
    }

    #[test]
    fn the_value_is_one_line_of_stdin_or_one_prompt_with_8_characters_to_4096_bytes() {
        let read = |bytes: &[u8]| {
            let mut input = bytes;
            read_value(false, &mut |_| panic!("no prompt"), &mut input).map(|s| s.0)
        };
        assert_eq!(read(b"12345678\r\nsecond line\n").unwrap(), "12345678");
        assert_eq!(read(b"  1234  ").unwrap(), "  1234  ");
        let most = "a".repeat(4096);
        assert_eq!(read(format!("{most}\r\n").as_bytes()).unwrap(), most);
        // 8 characters, not 8 bytes.
        for bad in [
            "".to_owned(),
            "1234567\n".to_owned(),
            "éééé\n".to_owned(),
            format!("{most}a\n"),
            "a".repeat(100_000),
        ] {
            let why = read(bad.as_bytes()).unwrap_err();
            assert!(why.contains("at least 8"), "{why}");
        }
        assert_eq!(
            read(b"\xff234567890\n").unwrap_err(),
            "the value is not valid UTF-8"
        );

        let mut asked = 0;
        let mut prompt = |_: &str| {
            asked += 1;
            Ok("12345678".to_owned())
        };
        let mut stdin: &[u8] = b"ignored\n";
        assert_eq!(
            read_value(true, &mut prompt, &mut stdin).unwrap().0,
            "12345678"
        );
        assert_eq!((asked, stdin), (1, &b"ignored\n"[..]));
    }

    /// The command as `main` runs it, on a thread that may start a runtime of its own.
    async fn cli(url: &str, words: &[&str], stdin: &str) -> (u8, String, String) {
        let command = parse(words).expect("a valid command line");
        let (url, stdin) = (url.to_owned(), stdin.to_owned());
        tokio::task::spawn_blocking(move || {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(
                &command,
                &|k| (k == URL_VAR).then(|| url.clone()),
                false,
                &mut |_| panic!("no prompt off a terminal"),
                &mut stdin.as_bytes(),
                &mut out,
                &mut err,
            );
            (
                code,
                String::from_utf8(out).unwrap(),
                String::from_utf8(err).unwrap(),
            )
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn without_the_url_or_with_a_short_value_nothing_connects() {
        let mut err = Vec::new();
        let code = run(
            &Command::Search,
            &|_| None,
            false,
            &mut |_| panic!("not reached"),
            &mut (&b"12345678\n"[..]),
            &mut Vec::new(),
            &mut err,
        );
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "wb-server break-glass: WB_MIGRATION_DATABASE_URL: is required\n"
        );
        // Port 1 refuses: a connect attempt would say so.
        let closed = "postgres://u:pw-zz9@127.0.0.1:1/d";
        let (code, out, err) = cli(closed, &["search"], "short77\n").await;
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert!(
            err.contains("at least 8") && !err.contains("short77"),
            "{err}"
        );
        let (code, _, err) = cli(closed, &["search"], "long enough\n").await;
        assert_eq!(code, 1);
        assert!(
            err.contains("WB_MIGRATION_DATABASE_URL: store unavailable"),
            "{err}"
        );
        assert!(
            !err.contains("zz9") && !err.contains("long enough"),
            "{err}"
        );
    }

    /// An organization and one stream of it, for rows of `platform_event`.
    async fn stream(db: &TestDb) -> (Uuid, Uuid) {
        let (org, _) = db.org_and_user("admin", false).await;
        let stream = Uuid::now_v7();
        db.run(&format!(
            "INSERT INTO event_stream (stream_id, kind, organization_id)
             VALUES ('{stream}', 'run', '{org}')"
        ))
        .await;
        (org, stream)
    }

    async fn event(db: &TestDb, org: Uuid, stream: Uuid, seq: i64, payload: &str) {
        db.sql()
            .await
            .execute(
                "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                     organization_id, source_type, source_id, correlation_id, occurred_at, payload)
                 VALUES ($1, $2, gen_random_uuid(), 'EXECUTION_STARTED', 1, $3, 'platform', 'cp',
                     gen_random_uuid(), now(), $4::text::jsonb)",
                &[&stream, &seq, &org, &payload],
            )
            .await
            .expect("event");
    }

    async fn record(db: &TestDb, org: Uuid, details: serde_json::Value) -> Uuid {
        let mut conn = db.sql().await;
        let tx = wb_store::db::begin(&mut conn).await.unwrap();
        let row = wb_store::audit::append(
            &tx,
            &NewAudit {
                organization_id: Some(org),
                actor_type: ActorType::System,
                actor_id: None,
                action: "test.action",
                target_type: "installation",
                target_id: None,
                outcome: AuditOutcome::Success,
                correlation_id: None,
                details,
                client_ip: Some("192.0.2.1".parse().unwrap()),
            },
        )
        .await
        .unwrap();
        wb_store::db::commit(tx).await.unwrap();
        row.id
    }

    async fn texts(db: &TestDb, sql: &str) -> Vec<String> {
        db.sql()
            .await
            .query(sql, &[])
            .await
            .expect(sql)
            .iter()
            .map(|r| r.get(0))
            .collect()
    }

    /// Every row of both tables.
    async fn everything(db: &TestDb) -> Vec<String> {
        texts(
            db,
            "SELECT to_jsonb(t)::text FROM platform_event t
             UNION ALL SELECT to_jsonb(t)::text FROM audit_record t ORDER BY 1",
        )
        .await
    }

    async fn audit_rows(db: &TestDb) -> Vec<wb_store::audit::AuditRow> {
        let conn = db.sql().await;
        wb_store::audit::list_audit(&conn, None, 100).await.unwrap()
    }

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_event_and_an_audit_record_are_redacted_once_and_recorded() {
        let db = TestDb::create().await;
        let (org, stream) = stream(&db).await;
        let payload = json!({ "note": SECRET }).to_string();
        event(&db, org, stream, 1, &payload).await;
        event(&db, org, stream, 2, &payload).await;
        let audit = record(&db, org, json!({ "msg": SECRET, "n": 1 })).await;
        let others = "SELECT (to_jsonb(t) - 'payload')::text FROM platform_event t ORDER BY seq";
        let events_before = texts(&db, others).await;

        let target = format!("{stream},1");
        let (code, out, err) = cli(&db.owner_url, &redact_words("--event", &target), "").await;
        assert_eq!((code, err.as_str()), (0, ""), "{out}");
        assert_eq!(texts(&db, others).await, events_before);
        let stored = texts(&db, "SELECT payload::text FROM platform_event ORDER BY seq").await;
        assert!(stored[1].contains("s3cr3t"), "the other event is untouched");
        let tombstone: serde_json::Value = serde_json::from_str(&stored[0]).unwrap();
        let at = tombstone["at"].as_str().unwrap().to_owned();
        assert_eq!(
            tombstone,
            json!({ "redacted_by_break_glass": true, "at": at, "reason": "secret_leaked" })
        );
        let new = audit_rows(&db).await.remove(0);
        assert_eq!(new.action, "data.break_glass");
        assert_eq!(new.organization_id, Some(org));
        assert_eq!((new.actor_type, new.actor_id), (ActorType::System, None));
        assert_eq!(new.target_type, "platform_event");
        assert_eq!(new.target_id, Some(target.clone()));
        assert_eq!(new.outcome, AuditOutcome::Success);
        assert_eq!(new.client_ip, None);
        let canonical =
            format!(r#"{{"at":"{at}","reason":"secret_leaked","redacted_by_break_glass":true}}"#);
        assert_eq!(
            new.details,
            json!({
                "reason": "secret_leaked",
                "ticket": "INC-7",
                "operator": "Ada O'Neil",
                "newContentSha256": sha(canonical.as_bytes()),
            })
        );
        let hash: String = new.hash.iter().map(|b| format!("{b:02x}")).collect();
        for part in [
            format!("redacted event {target}\n"),
            format!("chain_seq {} hash {hash}\n", new.chain_seq),
            "Keep these two values outside the database".into(),
            "Rotate the secret now".into(),
            "backups".into(),
        ] {
            assert!(out.contains(&part), "{part}: {out}");
        }
        assert!(!out.contains("s3cr3t"), "{out}");

        // Once only.
        let before = everything(&db).await;
        let (code, out, err) = cli(&db.owner_url, &redact_words("--event", &target), "").await;
        assert_eq!((code, out.as_str()), (1, ""));
        let first = audit_rows(&db).await.remove(0);
        assert_eq!(
            err,
            format!(
                "wb-server break-glass: the target is redacted already\n\
                 record of that redaction: chain_seq {} hash {}\nnothing was changed\n",
                first.chain_seq,
                hex(&first.hash)
            )
        );
        assert_eq!(everything(&db).await, before);

        // The audit record: every other column, `hash` and `prev_hash` stay.
        let id = audit.to_string();
        let others =
            format!("SELECT (to_jsonb(t) - 'details')::text FROM audit_record t WHERE id = '{id}'");
        let row_before = texts(&db, &others).await;
        let (code, out, err) = cli(&db.owner_url, &redact_words("--audit", &id), "").await;
        assert_eq!((code, err.as_str()), (0, ""), "{out}");
        assert_eq!(texts(&db, &others).await, row_before);
        let rows = audit_rows(&db).await;
        let redacted = rows.iter().find(|r| r.id == audit).unwrap();
        assert_eq!(redacted.details["redacted_by_break_glass"], json!(true));
        assert_eq!(rows[0].target_type, "audit_record");
        assert_eq!(rows[0].target_id, Some(id.clone()));
        assert_eq!(
            rows[0].details["newContentSha256"],
            json!(sha(&wb_store::audit::canonical_json(redacted)))
        );
        assert!(out.contains(&format!("redacted audit {id}\n")), "{out}");

        // With stdout gone after the commit, the values to keep go to stderr.
        let command = parse(&redact_words("--event", &format!("{stream},2"))).unwrap();
        let url = db.owner_url.clone();
        let (code, err) = tokio::task::spawn_blocking(move || {
            let mut err = Vec::new();
            let code = run(
                &command,
                &|_| Some(url.clone()),
                false,
                &mut |_| panic!("not reached"),
                &mut (&b""[..]),
                &mut (&mut [0u8; 0][..]),
                &mut err,
            );
            (code, String::from_utf8(err).unwrap())
        })
        .await
        .unwrap();
        assert_eq!(code, 1);
        assert!(
            err.contains("committed, but stdout cannot be written"),
            "{err}"
        );
        assert!(err.contains("chain_seq "), "{err}");
        db.drop_database().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_redaction_changes_nothing() {
        let db = TestDb::create().await;
        let (org, stream) = stream(&db).await;
        let payload = json!({ "note": SECRET }).to_string();
        event(&db, org, stream, 1, &payload).await;
        db.run(&format!(
            "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                 organization_id, source_type, source_id, correlation_id, occurred_at, payload,
                 disposition)
             VALUES ('{stream}', 2, gen_random_uuid(), 'EXECUTION_STARTED', 1, '{org}', 'daemon',
                 'n', gen_random_uuid(), now(), '{{}}', 'quarantined')"
        ))
        .await;
        let first = record(&db, org, json!({ "msg": SECRET })).await.to_string();
        let (code, ..) = cli(&db.owner_url, &redact_words("--audit", &first), "").await;
        assert_eq!(code, 0);
        let own = audit_rows(&db).await[0].id.to_string();
        // A tombstone that the owner wrote by hand: no record names it.
        event(&db, org, stream, 3, &payload).await;
        db.sql()
            .await
            .batch_execute(&format!(
                "BEGIN; SET LOCAL wb.break_glass = 'on';
                 UPDATE platform_event SET payload = '{{\"redacted_by_break_glass\": true,
                     \"at\": \"2026-12-24T10:00:00.000000Z\", \"reason\": \"secret_leaked\"}}'
                  WHERE stream_id = '{stream}' AND seq = 3;
                 COMMIT"
            ))
            .await
            .unwrap();
        let good = format!("{stream},1");
        let before = everything(&db).await;

        let refused = async |url: &str, words: &[&str], why: &str| {
            // The line on stdin is for `search`; `redact` reads none.
            let (code, out, err) = cli(url, words, "12345678\n").await;
            assert_eq!((code, out.as_str()), (1, ""), "{why}: {err}");
            assert!(err.contains(why), "{why}: {err}");
            // Every error of `redact` before its commit ends so; a failed commit does not.
            let commit = why.contains("may be stored") || why.contains("also prints");
            assert_eq!(
                err.ends_with("\nnothing was changed\n"),
                words[0] == "redact" && !commit,
                "{why}: {err}"
            );
            assert!(!err.contains("s3cr3t"), "{err}");
            assert_eq!(everything(&db).await, before, "{why}");
        };
        let owner = db.owner_url.as_str();
        let event_words = redact_words("--event", &good);
        refused(&db.app_url, &event_words, "does not own").await;
        let missing = format!("{stream},9");
        refused(owner, &redact_words("--event", &missing), "no such target").await;
        refused(owner, &redact_words("--audit", ID), "no such target").await;
        let placeholder = format!("{stream},2");
        refused(
            owner,
            &redact_words("--event", &placeholder),
            "quarantine placeholder",
        )
        .await;
        refused(
            owner,
            &redact_words("--audit", &own),
            "data.break_glass record cannot",
        )
        .await;
        refused(owner, &redact_words("--audit", &first), "redacted already").await;

        let by_hand = format!("{stream},3");
        refused(
            owner,
            &redact_words("--event", &by_hand),
            "no data.break_glass record names this target",
        )
        .await;

        // The audit write fails (9C-04): the target stays.
        db.run(
            "CREATE FUNCTION no_audit() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN RAISE EXCEPTION 'no'; END $$",
        )
        .await;
        db.run(
            "CREATE TRIGGER no_audit BEFORE INSERT ON audit_record
             FOR EACH ROW EXECUTE FUNCTION no_audit()",
        )
        .await;
        refused(owner, &event_words, "SQLSTATE P0001").await;
        db.run("DROP TRIGGER no_audit ON audit_record").await;

        // The commit fails: the operator is told that the outcome is for them to check.
        db.run(
            "CREATE FUNCTION late() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN RAISE EXCEPTION 'late'; END $$",
        )
        .await;
        db.run(
            "CREATE CONSTRAINT TRIGGER late AFTER INSERT ON audit_record
             DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION late()",
        )
        .await;
        refused(owner, &event_words, "the redaction may be stored").await;
        refused(owner, &event_words, "also prints the chain_seq and hash").await;
        db.run("DROP TRIGGER late ON audit_record").await;

        // A trigger that 0002 checked once is off now: neither command goes on.
        db.run("ALTER TABLE execution_policy_snapshot DISABLE TRIGGER execution_policy_snapshot_no_truncate")
            .await;
        refused(owner, &event_words, "missing, disabled or changed").await;
        refused(owner, &["search"], "missing, disabled or changed").await;
        db.run("ALTER TABLE execution_policy_snapshot ENABLE TRIGGER execution_policy_snapshot_no_truncate")
            .await;

        db.run("DELETE FROM schema_migration WHERE version >= 2")
            .await;
        refused(owner, &event_words, "schema is not the one of this binary").await;
        db.drop_database().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_search_lists_the_places_over_all_pages_and_changes_nothing() {
        let db = TestDb::create().await;
        let (org, stream) = stream(&db).await;
        // More than two pages of each table, the value in the last row of each.
        db.run(&format!(
            "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                 organization_id, source_type, source_id, correlation_id, occurred_at, payload)
             SELECT '{stream}', n, gen_random_uuid(), 'EXECUTION_STARTED', 1, '{org}', 'platform',
                 'cp', gen_random_uuid(), now(), '{{\"n\": 1}}' FROM generate_series(1, 1200) n"
        ))
        .await;
        db.run(
            "INSERT INTO audit_record (id, chain_seq, actor_type, action, target_type, outcome,
                 prev_hash, hash)
             SELECT gen_random_uuid(), n, 'system', 'test.action', 'test', 'success',
                 decode(repeat('00', 32), 'hex'), decode(repeat('11', 32), 'hex')
             FROM generate_series(1, 1200) n",
        )
        .await;
        let inside = json!({ "k": [format!("<{SECRET}>")] }).to_string();
        event(&db, org, stream, 1201, &inside).await;
        let encoded = json!({ "k": STANDARD_NO_PAD.encode(format!("x{SECRET}")) }).to_string();
        event(&db, org, stream, 1202, &encoded).await;
        let audit = record(&db, org, json!({ SECRET: null })).await;
        let before = everything(&db).await;

        let (code, out, err) = cli(&db.owner_url, &["search"], &format!("{SECRET}\n")).await;
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(
            out,
            format!(
                "event {stream},1201\nevent {stream},1202\naudit {audit}\n3 found. {NOT_SEARCHED}\n\
                 {HOW_COMPARED}\n"
            )
        );
        assert_eq!(everything(&db).await, before);

        let (code, out, _) = cli(&db.owner_url, &["search"], "not stored anywhere\n").await;
        assert_eq!(code, 0);
        assert_eq!(out, format!("0 found. {NOT_SEARCHED}\n{HOW_COMPARED}\n"));
        db.drop_database().await;
    }
}

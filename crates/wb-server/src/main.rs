//! `wb-server`: `serve`, `migrate`, `admin create`, `break-glass`, `openapi`, `--version`
//! (docs/specs/WB-003-tasks.md 2.4, WB-009-tasks.md 2.5).

mod agent_registry;
mod api;
mod break_glass;
mod config;
mod logging;
mod metrics;
mod node_gateway;
mod policy;
mod projects;

use std::ffi::OsString;
use std::future::Future;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::process::ExitCode;

use api::auth::handlers::admin_create;
use api::auth::password::{Hasher, Secret};
use api::{mounts, router, serve};
use config::{Config, log_settings};

const USAGE: &str = "usage: wb-server <command>\n\n  serve                                           start the HTTP server\n  migrate                                         apply the database migrations (owner role)\n  admin create --email <email> --display-name <name>\n                                                  create an installation admin; the password is read from stdin\n  break-glass redact (--event <stream>,<seq> | --audit <record id>) --reason <secret_leaked|secret_suspected> --ticket <ref> --operator <name> --confirm\n                                                  replace leaked content by a tombstone (owner role); ticket and name are stored for ever: never the secret\n                                                  (refused when they look like a key: a word that starts with sk-, AKIA, ghp_, github_pat_, a name word over 40 characters)\n  break-glass search                              list the events and audit records that hold a value, read from a prompt or stdin (owner role)\n  openapi                                         print the OpenAPI 3.1 document to stdout\n  --version                                       print the version\n";

/// Longest password line read from stdin. The password rule allows 1024 bytes, so a longer line is
/// refused whatever it holds; the limit only bounds the memory of a hostile stdin.
const MAX_PASSWORD_LINE_BYTES: u64 = 4096;

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Serve,
    Migrate,
    AdminCreate { email: String, display_name: String },
    BreakGlass(break_glass::Command),
    OpenApi,
    Version,
}

impl Command {
    /// The words of the command line, for messages.
    fn name(&self) -> &'static str {
        match self {
            Command::Serve => "serve",
            Command::Migrate => "migrate",
            Command::AdminCreate { .. } => "admin create",
            Command::BreakGlass(_) => "break-glass",
            Command::OpenApi => "openapi",
            Command::Version => "--version",
        }
    }
}

/// `None` is a usage error: no argument, an unknown one, or extra ones.
fn parse(args: &[OsString]) -> Option<Command> {
    let words: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    match words.as_slice() {
        ["serve"] => Some(Command::Serve),
        ["migrate"] => Some(Command::Migrate),
        ["openapi"] => Some(Command::OpenApi),
        ["--version"] => Some(Command::Version),
        ["admin", "create", flags @ ..] => admin_create_flags(flags),
        ["break-glass", rest @ ..] => break_glass::parse(rest).map(Command::BreakGlass),
        _ => None,
    }
}

/// `--email <email> --display-name <name>`, in either order, each once, both required.
fn admin_create_flags(flags: &[&str]) -> Option<Command> {
    let (mut email, mut display_name) = (None, None);
    let mut it = flags.iter();
    while let Some(flag) = it.next() {
        let slot = match *flag {
            "--email" => &mut email,
            "--display-name" => &mut display_name,
            _ => return None,
        };
        let value = it.next()?;
        if slot.replace((*value).to_owned()).is_some() {
            return None;
        }
    }
    Some(Command::AdminCreate {
        email: email?,
        display_name: display_name?,
    })
}

/// Exit code 0 on success, 1 for a runtime or configuration error, 2 for a usage error.
fn run(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let lookup = |k: &str| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
    let command = parse(args);
    // Logging is installed for the commands that talk to a database; `openapi` and `--version` print
    // one thing on stdout and nothing else.
    if let Some(c @ (Command::Serve | Command::Migrate | Command::AdminCreate { .. })) = &command
        && let Err(code) = init_logging(&lookup, c.name(), err)
    {
        return code;
    }
    match command {
        None => {
            let _ = err.write_all(USAGE.as_bytes());
            2
        }
        Some(Command::OpenApi) => match out.write_all(api::openapi::render().as_bytes()) {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Some(Command::Version) => match writeln!(out, "wb-server {}", env!("CARGO_PKG_VERSION")) {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Some(Command::Serve) => serve_command(&lookup, err),
        Some(Command::Migrate) => migrate_command(&lookup, err),
        // No logging for it: what it says goes to stdout and stderr (WB-009 2.5).
        Some(Command::BreakGlass(command)) => {
            let stdin = std::io::stdin();
            let terminal = stdin.is_terminal();
            let mut prompt = |text: &str| rpassword::prompt_password(text);
            break_glass::run(
                &command,
                &lookup,
                terminal,
                &mut prompt,
                &mut stdin.lock(),
                out,
                err,
            )
        }
        Some(Command::AdminCreate {
            email,
            display_name,
        }) => {
            let stdin = std::io::stdin();
            let terminal = stdin.is_terminal();
            let mut prompt = |text: &str| rpassword::prompt_password(text);
            admin_create_command(
                &lookup,
                &email,
                &display_name,
                terminal,
                &mut prompt,
                &mut stdin.lock(),
                err,
            )
        }
    }
}

/// Runs one future on a runtime of its own; `main` is not async so that `openapi`, `--version` and
/// usage start no runtime.
fn block_on<F: Future>(f: F) -> std::io::Result<F::Output> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(f))
}

/// The one way a command fails: the cause on stderr, and in the log when logging is installed.
/// `cause` never holds a secret (configuration, store and migrate errors print names and codes).
fn fail(err: &mut dyn Write, command: &'static str, cause: &dyn std::fmt::Display) -> u8 {
    tracing::error!(kind = "command_failed", command, error = %cause, "command failed");
    let _ = writeln!(err, "wb-server {command}: {cause}");
    1
}

/// Installs logging (`WB_LOG_FORMAT`, `WB_LOG_LEVEL`). Global state: only `run` calls it, never a
/// unit test of a command.
fn init_logging(
    lookup: &dyn Fn(&str) -> Option<String>,
    command: &'static str,
    err: &mut dyn Write,
) -> Result<(), u8> {
    let (format, level) = log_settings(lookup).map_err(|e| fail(err, command, &e))?;
    logging::init(
        format,
        level,
        "wb-server",
        env!("CARGO_PKG_VERSION"),
        uuid::Uuid::now_v7(),
    );
    Ok(())
}

fn serve_command(lookup: &dyn Fn(&str) -> Option<String>, err: &mut dyn Write) -> u8 {
    let mut config = match Config::from_env_for_serve(lookup) {
        Ok(c) => c,
        Err(e) => return fail(err, "serve", &e),
    };
    // 8A-01, 8A-33: the master key file is checked before anything binds. `serve::run` takes the key
    // out of `config` before any handler state exists and drops it once the CA is open.
    match config
        .node
        .as_mut()
        .expect("from_env_for_serve sets the node configuration")
        .load_master_key()
    {
        Ok(true) => tracing::warn!(
            kind = "master_key_file_mode",
            "WB_MASTER_KEY_FILE is readable by others; keep the directory that holds it closed to other users"
        ),
        Ok(false) => {}
        Err(e) => return fail(err, "serve", &e),
    }
    let mounts = mounts::all();
    // Default deny (CI-08) at start: a mounted route that is not a row of the route table, or a
    // row that is neither mounted nor planned, refuses the start before anything listens.
    let mounted: Vec<_> = mounts.iter().map(|m| (m.method, m.path)).collect();
    let problems = router::check_mounted(&mounted, &router::planned());
    if !problems.is_empty() {
        return fail(
            err,
            "serve",
            &format!("route table: {}", problems.join("; ")),
        );
    }
    match block_on(serve::run(config, mounts)) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => fail(err, "serve", &e),
        Err(e) => fail(err, "serve", &format!("cannot start the runtime: {e}")),
    }
}

fn migrate_command(lookup: &dyn Fn(&str) -> Option<String>, err: &mut dyn Write) -> u8 {
    let Some(url) = lookup("WB_MIGRATION_DATABASE_URL") else {
        return fail(err, "migrate", &"WB_MIGRATION_DATABASE_URL: is required");
    };
    match block_on(wb_store::migrate(&url)) {
        Ok(Ok(report)) => {
            tracing::info!(kind = "migrate", report = ?report, "migrations applied");
            0
        }
        Ok(Err(e)) => fail(err, "migrate", &e),
        Err(e) => fail(err, "migrate", &format!("cannot start the runtime: {e}")),
    }
}

/// The first line of `stdin` without its `\n` or `\r\n`, reading at most `limit` bytes; the flag
/// says whether a `\n` ended it. For the secrets of `admin create` and `break-glass search`.
fn read_line(stdin: &mut dyn BufRead, limit: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let mut line = Vec::new();
    stdin.take(limit).read_until(b'\n', &mut line)?;
    let ended = line.pop_if(|b| *b == b'\n').is_some();
    if ended {
        line.pop_if(|b| *b == b'\r');
    }
    Ok((line, ended))
}

/// How the password reaches `admin create` (T-5): on a terminal, a prompt without echo asked twice
/// (a mismatch is an error); otherwise one line of stdin with one trailing `\n` or `\r\n` removed
/// and nothing else trimmed. The password is never an argument. The reasons are fixed texts.
fn read_admin_password(
    terminal: bool,
    prompt: &mut dyn FnMut(&str) -> std::io::Result<String>,
    stdin: &mut dyn BufRead,
) -> Result<Secret, &'static str> {
    if terminal {
        let first = prompt("Password: ").map_err(|_| "cannot read the password")?;
        let second = prompt("Confirm password: ").map_err(|_| "cannot read the password")?;
        return if first == second {
            Ok(Secret(first))
        } else {
            Err("the two passwords do not match")
        };
    }
    let (line, ended) =
        read_line(stdin, MAX_PASSWORD_LINE_BYTES).map_err(|_| "cannot read the password")?;
    if line.is_empty() && !ended {
        return Err("no password on stdin");
    }
    if !ended && line.len() as u64 >= MAX_PASSWORD_LINE_BYTES {
        return Err("the password line is too long");
    }
    String::from_utf8(line)
        .map(Secret)
        .map_err(|_| "the password is not valid UTF-8")
}

/// `wb-server admin create`. The password is read before the database is touched, so a mismatch or
/// a missing password exits 1 with nothing written.
fn admin_create_command(
    lookup: &dyn Fn(&str) -> Option<String>,
    email: &str,
    display_name: &str,
    terminal: bool,
    prompt: &mut dyn FnMut(&str) -> std::io::Result<String>,
    stdin: &mut dyn BufRead,
    err: &mut dyn Write,
) -> u8 {
    const COMMAND: &str = "admin create";
    // `admin create` needs no public URL; a placeholder lets `Config::from_env` do the
    // rest of its checks (the database URL, and the refusal of `WB_MIGRATION_DATABASE_URL`). It
    // neither reads nor requires the node variables (WB-008 2.1).
    let with_public_url = |k: &str| match k {
        "WB_PUBLIC_URL" => Some("http://127.0.0.1".to_owned()),
        _ => lookup(k),
    };
    let config = match Config::from_env(&with_public_url) {
        Ok(c) => c,
        Err(e) => return fail(err, COMMAND, &e),
    };
    let password = match read_admin_password(terminal, prompt, stdin) {
        Ok(p) => p,
        Err(reason) => return fail(err, COMMAND, &reason),
    };
    let created = block_on(async {
        let db = wb_store::Db::connect(config.database_url.expose(), 1)
            .await
            .map_err(|e| format!("{}: {e}", config.database_url_var))?;
        admin_create(&db, &Hasher::new(), email, display_name, password)
            .await
            .map_err(|e| e.to_string())
    });
    match created {
        Ok(Ok(user)) => {
            tracing::info!(kind = "admin_created", user_id = %user.id, "installation admin created");
            0
        }
        Ok(Err(e)) => fail(err, COMMAND, &e),
        Err(e) => fail(err, COMMAND, &format!("cannot start the runtime: {e}")),
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Not `.lock()`: `serve` runs for the life of the process and its worker threads log to stdout,
    // so a lock held here would block every log line.
    let mut out = std::io::stdout();
    let code = run(&args, &mut out, &mut std::io::stderr());
    if out.flush().is_err() && code == 0 {
        return ExitCode::from(1);
    }
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(args: &[&str]) -> (u8, Vec<u8>, Vec<u8>) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&args, &mut out, &mut err);
        (code, out, err)
    }

    fn words(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn openapi_prints_the_document_and_exits_0() {
        let (code, out, err) = run_with(&["openapi"]);
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert_eq!(out, api::openapi::render().into_bytes());
    }

    #[test]
    fn version_prints_the_name_the_version_and_a_newline_and_exits_0() {
        let (code, out, err) = run_with(&["--version"]);
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("wb-server {}\n", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn no_argument_unknown_argument_and_extra_arguments_print_usage_and_exit_2() {
        for args in [
            &[][..],
            &["serve", "x"],
            &["migrate", "x"],
            &["OPENAPI"],
            &["openapi", "x"],
            &["--version", "x"],
            &["--help"],
            &["admin"],
            &["admin", "delete"],
            &["admin", "create"],
            &["break-glass"],
            &["break-glass", "search", "the value"],
            &["break-glass", "redact", "--secret-ref", "x"],
            &["admin", "create", "--email", "a@b.co"],
            &["admin", "create", "--display-name", "A"],
            &["admin", "create", "--email", "a@b.co", "--display-name"],
            &[
                "admin",
                "create",
                "--email",
                "a@b.co",
                "--display-name",
                "A",
                "x",
            ],
            &[
                "admin",
                "create",
                "--email",
                "a@b.co",
                "--email",
                "c@d.co",
                "--display-name",
                "A",
            ],
            &[
                "admin",
                "create",
                "--password",
                "x",
                "--email",
                "a@b.co",
                "--display-name",
                "A",
            ],
        ] {
            let (code, out, err) = run_with(args);
            assert_eq!(code, 2, "{args:?}");
            assert!(out.is_empty(), "{args:?}");
            assert!(
                String::from_utf8(err)
                    .unwrap()
                    .starts_with("usage: wb-server")
            );
        }
    }

    #[test]
    fn the_known_commands_parse() {
        assert_eq!(parse(&words(&["serve"])), Some(Command::Serve));
        assert_eq!(parse(&words(&["migrate"])), Some(Command::Migrate));
        assert_eq!(parse(&words(&["openapi"])), Some(Command::OpenApi));
        assert_eq!(parse(&words(&["--version"])), Some(Command::Version));
        assert_eq!(
            parse(&words(&["break-glass", "search"])),
            Some(Command::BreakGlass(break_glass::Command::Search))
        );
        let create = Some(Command::AdminCreate {
            email: "a@b.co".into(),
            display_name: "Ada Lovelace".into(),
        });
        for args in [
            [
                "admin",
                "create",
                "--email",
                "a@b.co",
                "--display-name",
                "Ada Lovelace",
            ],
            [
                "admin",
                "create",
                "--display-name",
                "Ada Lovelace",
                "--email",
                "a@b.co",
            ],
        ] {
            assert_eq!(parse(&words(&args)), create, "{args:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_argument_that_is_not_utf8_is_a_usage_error() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![0x73, 0xff]);
        assert_eq!(parse(&[bad]), None);
    }

    // ---- the password of `admin create` ----

    fn from_stdin(bytes: &[u8]) -> Result<String, &'static str> {
        let mut input = bytes;
        let mut no_prompt =
            |_: &str| -> std::io::Result<String> { panic!("no prompt off a terminal") };
        read_admin_password(false, &mut no_prompt, &mut input).map(|s| s.0)
    }

    /// Exactly one trailing `\n` or `\r\n` is removed; nothing else is trimmed (T-5).
    #[test]
    fn stdin_loses_one_trailing_newline_and_nothing_else() {
        assert_eq!(from_stdin(b"pw\n").unwrap(), "pw");
        assert_eq!(from_stdin(b"pw\r\n").unwrap(), "pw");
        assert_eq!(from_stdin(b"pw").unwrap(), "pw");
        assert_eq!(from_stdin(b"  pw  \n").unwrap(), "  pw  ");
        assert_eq!(from_stdin(b"pw\r\r\n").unwrap(), "pw\r");
        assert_eq!(from_stdin(b"pw\r").unwrap(), "pw\r");
        assert_eq!(from_stdin(b"a\tb c\n").unwrap(), "a\tb c");
        assert_eq!(from_stdin("pässwörd\n".as_bytes()).unwrap(), "pässwörd");
        assert_eq!(from_stdin(b"\n").unwrap(), "");
        // only the first line is the password
        assert_eq!(from_stdin(b"one\ntwo\n").unwrap(), "one");
        assert_eq!(from_stdin(b"one\n\n").unwrap(), "one");
    }

    #[test]
    fn stdin_without_a_line_a_long_line_or_invalid_utf8_is_refused() {
        assert_eq!(from_stdin(b""), Err("no password on stdin"));
        assert_eq!(
            from_stdin(&vec![b'a'; 5000]),
            Err("the password line is too long")
        );
        assert_eq!(
            from_stdin(b"\xff\xfe\n"),
            Err("the password is not valid UTF-8")
        );
    }

    #[test]
    fn a_terminal_prompts_twice_and_never_reads_stdin() {
        let mut asked = Vec::new();
        let mut prompt = |text: &str| -> std::io::Result<String> {
            asked.push(text.to_owned());
            Ok("correct horse battery".to_owned())
        };
        let mut stdin: &[u8] = b"ignored\n";
        let got = read_admin_password(true, &mut prompt, &mut stdin).unwrap();
        assert_eq!(got.0, "correct horse battery");
        assert_eq!(asked, ["Password: ", "Confirm password: "]);
        assert_eq!(stdin, b"ignored\n", "stdin is untouched");
    }

    #[test]
    fn a_mismatch_on_a_terminal_is_an_error() {
        let mut answers = ["correct horse battery", "correct horse batterY"].into_iter();
        let mut prompt =
            |_: &str| -> std::io::Result<String> { Ok(answers.next().unwrap().to_owned()) };
        let got = read_admin_password(true, &mut prompt, &mut (&b""[..]));
        assert_eq!(got.err(), Some("the two passwords do not match"));
    }

    /// A mismatch exits 1 with the reason on stderr, before the database is touched: the database
    /// URL in this environment points at a port where nothing listens, so a connect attempt would
    /// say so instead.
    #[test]
    fn a_mismatch_exits_1_and_nothing_connects() {
        let lookup = |k: &str| match k {
            "WB_DATABASE_URL" => Some("postgres://u:p@127.0.0.1:1/d".to_owned()),
            _ => None,
        };
        let mut answers = ["first password 1", "first password 2"].into_iter();
        let mut prompt =
            |_: &str| -> std::io::Result<String> { Ok(answers.next().unwrap().to_owned()) };
        let mut err = Vec::new();
        let code = admin_create_command(
            &lookup,
            "a@b.co",
            "A",
            true,
            &mut prompt,
            &mut (&b""[..]),
            &mut err,
        );
        assert_eq!(code, 1);
        let text = String::from_utf8(err).unwrap();
        assert!(text.contains("the two passwords do not match"), "{text}");
        assert!(!text.contains("WB_DATABASE_URL"), "{text}");
    }

    #[test]
    fn admin_create_refuses_the_owner_url_and_a_missing_database_url_naming_the_variable() {
        let mut no_prompt = |_: &str| -> std::io::Result<String> { panic!("not reached") };
        for (env, want) in [
            (
                vec![
                    ("WB_DATABASE_URL", "postgres://u:p@127.0.0.1:1/d"),
                    (
                        "WB_MIGRATION_DATABASE_URL",
                        "postgres://o:s3cr3t@127.0.0.1:1/d",
                    ),
                ],
                "WB_MIGRATION_DATABASE_URL",
            ),
            (vec![], "WB_DATABASE_URL"),
        ] {
            let lookup = |k: &str| {
                env.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            };
            let mut err = Vec::new();
            let code = admin_create_command(
                &lookup,
                "a@b.co",
                "A",
                false,
                &mut no_prompt,
                &mut (&b"correct horse battery\n"[..]),
                &mut err,
            );
            assert_eq!(code, 1);
            let text = String::from_utf8(err).unwrap();
            assert!(text.contains(want), "{text}");
            assert!(!text.contains("s3cr3t"), "{text}");
        }
    }

    /// 8A-37: `admin create` names the file variable too when its URL does not connect.
    #[test]
    fn admin_create_names_the_file_variable_when_its_url_does_not_connect() {
        let file = std::env::temp_dir().join(format!("wb-test-url-admin-{}", std::process::id()));
        std::fs::write(&file, "postgres://u:s3cr3t-pw@127.0.0.1:1/d").unwrap();
        let lookup = |k: &str| (k == "WB_DATABASE_URL_FILE").then(|| file.display().to_string());
        let mut err = Vec::new();
        let code = admin_create_command(
            &lookup,
            "a@b.co",
            "A",
            false,
            &mut |_: &str| -> std::io::Result<String> { panic!("not reached") },
            &mut (&b"correct horse battery\n"[..]),
            &mut err,
        );
        std::fs::remove_file(&file).unwrap();
        assert_eq!(code, 1);
        let text = String::from_utf8(err).unwrap();
        assert!(
            text.starts_with("wb-server admin create: WB_DATABASE_URL_FILE: "),
            "{text}"
        );
        assert!(
            !text.contains("s3cr3t") && !text.contains("wb-test-url"),
            "{text}"
        );
    }

    #[test]
    fn serve_and_migrate_without_their_variables_exit_1_naming_them() {
        let none = |_: &str| None::<String>;
        let mut err = Vec::new();
        assert_eq!(migrate_command(&none, &mut err), 1);
        assert!(
            String::from_utf8(err)
                .unwrap()
                .contains("WB_MIGRATION_DATABASE_URL")
        );

        let owner_set = |k: &str| match k {
            "WB_DATABASE_URL" => Some("postgres://u:p@127.0.0.1:1/d".to_owned()),
            "WB_PUBLIC_URL" => Some("http://127.0.0.1:3000".to_owned()),
            "WB_MIGRATION_DATABASE_URL" => Some("postgres://o:s3cr3t@127.0.0.1:1/d".to_owned()),
            _ => None,
        };
        let mut err = Vec::new();
        assert_eq!(serve_command(&owner_set, &mut err), 1);
        let text = String::from_utf8(err).unwrap();
        assert!(text.contains("WB_MIGRATION_DATABASE_URL"), "{text}");
        assert!(!text.contains("s3cr3t"), "{text}");
    }
    // ---- the node channel variables (WB-008 2.1, 8A-01, 8A-33) ----

    const KEY_HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    /// A key file of the given mode under the temp dir, removed on drop.
    struct KeyFile(std::path::PathBuf);

    impl KeyFile {
        fn new(tag: &str, content: &str, mode: u32) -> KeyFile {
            use std::os::unix::fs::PermissionsExt;
            let path =
                std::env::temp_dir().join(format!("wb-main-test-{}-{tag}", std::process::id()));
            std::fs::write(&path, content).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            KeyFile(path)
        }
    }

    impl Drop for KeyFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// `serve` with every variable but the ones the caller overrides. The database URL points at a
    /// port where nothing listens: a start that got past the checks would say so, and the tests
    /// below never see that text.
    fn serve_exit(overrides: &[(&str, Option<String>)]) -> (u8, String) {
        let lookup = |k: &str| {
            if let Some((_, v)) = overrides.iter().find(|(n, _)| *n == k) {
                return v.clone();
            }
            match k {
                "WB_DATABASE_URL" => Some("postgres://u:p@127.0.0.1:1/d".to_owned()),
                "WB_PUBLIC_URL" => Some("http://127.0.0.1:3000".to_owned()),
                "WB_NODE_GATEWAY_URL" => Some("https://127.0.0.1:8443".to_owned()),
                _ => None,
            }
        };
        let mut err = Vec::new();
        let code = serve_command(&lookup, &mut err);
        (code, String::from_utf8(err).unwrap())
    }

    #[test]
    fn serve_without_the_gateway_url_or_the_key_file_exits_1_naming_the_variable() {
        let some = |v: &str| Some(v.to_owned());
        let (code, text) = serve_exit(&[("WB_NODE_GATEWAY_URL", None)]);
        assert_eq!(code, 1);
        assert!(text.contains("WB_NODE_GATEWAY_URL: is required"), "{text}");

        let (code, text) = serve_exit(&[("WB_NODE_GATEWAY_URL", some("http://leak-zz9.example"))]);
        assert_eq!(code, 1);
        assert!(text.contains("WB_NODE_GATEWAY_URL"), "{text}");
        assert!(!text.contains("zz9"), "{text}");

        let (code, text) = serve_exit(&[]);
        assert_eq!(code, 1);
        assert!(text.contains("WB_MASTER_KEY_FILE: is required"), "{text}");

        let (code, text) = serve_exit(&[("WB_MASTER_KEY_FILE", some("/no/such/key-zz9"))]);
        assert_eq!(code, 1);
        assert!(text.contains("WB_MASTER_KEY_FILE"), "{text}");
        assert!(!text.contains("zz9"), "{text}");
    }

    /// 8A-01 and 8A-33: an unusable key file stops `serve` before the database is touched (the
    /// database URL here points at a closed port, and no text below mentions it).
    #[test]
    fn serve_refuses_an_unusable_or_writable_key_file_before_anything_else() {
        let cases = [
            ("short", KEY_HEX[..63].to_owned(), 0o600),
            ("upper", KEY_HEX.to_uppercase(), 0o600),
            ("group-writable", KEY_HEX.to_owned(), 0o660),
            ("other-writable", KEY_HEX.to_owned(), 0o602),
        ];
        for (tag, content, mode) in cases {
            let file = KeyFile::new(tag, &content, mode);
            let (code, text) = serve_exit(&[(
                "WB_MASTER_KEY_FILE",
                Some(file.0.to_string_lossy().into_owned()),
            )]);
            assert_eq!(code, 1, "{tag}");
            assert!(text.contains("WB_MASTER_KEY_FILE"), "{tag}: {text}");
            assert!(
                !text.contains(KEY_HEX) && !text.contains(&content),
                "{tag}: {text}"
            );
            assert!(
                !text.contains("wb-main-test"),
                "{tag}: the path is not printed: {text}"
            );
            assert!(
                !text.contains("127.0.0.1:1"),
                "{tag}: stopped before the database: {text}"
            );
        }
    }

    /// A usable file (also one readable by others) gets past the key check and on to the database,
    /// whose closed port is then the error: the key check is not what stopped it.
    #[test]
    fn serve_accepts_a_usable_key_file_and_goes_on_to_the_database() {
        for (tag, mode) in [("ok-600", 0o600), ("ok-644", 0o644)] {
            let file = KeyFile::new(tag, KEY_HEX, mode);
            let (code, text) = serve_exit(&[(
                "WB_MASTER_KEY_FILE",
                Some(file.0.to_string_lossy().into_owned()),
            )]);
            assert_eq!(code, 1, "{tag}");
            assert!(!text.contains("WB_MASTER_KEY_FILE"), "{tag}: {text}");
            assert!(!text.contains("WB_NODE_GATEWAY_URL"), "{tag}: {text}");
        }
    }

    /// Serve-only: `admin create` neither reads nor requires the node variables.
    #[test]
    fn admin_create_ignores_the_node_variables_even_when_they_are_bad() {
        let lookup = |k: &str| match k {
            "WB_DATABASE_URL" => Some("postgres://u:p@127.0.0.1:1/d".to_owned()),
            "WB_HEARTBEAT_MS" | "WB_NODE_GATEWAY_URL" | "WB_MASTER_KEY_FILE" | "WB_GRPC_ADDR" => {
                Some("bad value".to_owned())
            }
            _ => None,
        };
        let mut no_prompt = |_: &str| -> std::io::Result<String> { panic!("not a terminal") };
        let mut err = Vec::new();
        // Empty stdin: the command stops at the password, which comes after the configuration.
        let code = admin_create_command(
            &lookup,
            "a@b.co",
            "A",
            false,
            &mut no_prompt,
            &mut (&b""[..]),
            &mut err,
        );
        assert_eq!(code, 1);
        let text = String::from_utf8(err).unwrap();
        assert!(text.contains("no password on stdin"), "{text}");
        for var in [
            "WB_HEARTBEAT_MS",
            "WB_NODE_GATEWAY_URL",
            "WB_MASTER_KEY_FILE",
            "WB_GRPC_ADDR",
        ] {
            assert!(!text.contains(var), "{var}: {text}");
        }
    }
}

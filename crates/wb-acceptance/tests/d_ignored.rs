//! Files that git ignores stay out of the workspace (task I-02 of
//! `docs/specs/WB-010-tasks-ignored-files.md`): I-2, I-4, I-5, I-7 and I-9 against the real
//! `wb-daemon` of a `failpoints` build. It skips the isolation, so the copy step is the daemon's own,
//! on Linux and on macOS. The judge is the git of this machine (2.45 or newer). The control plane is
//! the fake one of `n_common`: no database.
//!
//! The test nodes stand below `target/`, which this repository ignores. So every source here is a
//! repository of its own, or stands in the temporary folder of the system.
//!
//! ```text
//! cargo build -p wb-server -p wb-daemon --features failpoints --target-dir target/wb-acceptance
//! cargo build -p wb-worker -p wb-fake-agent --target-dir target/wb-acceptance
//! cargo test -p wb-acceptance --test d_ignored
//! ```

mod a_common;
mod b_common;
mod n_common;
#[path = "support/node.rs"]
mod node;
mod support;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use node::*;
use support::feed::*;
use support::sandbox::Stops;
use support::scan::{Seeds, scan_bytes, scan_dir};

// ---- git, the judge ----

/// git with the environment of the daemon: its home, and the system file that the daemon reads.
fn git_output(home: &Path, at: &Path, args: &[&str], input: Option<&[u8]>) -> Output {
    use std::io::Write as _;
    let mut child = Command::new("git")
        .args(args)
        .current_dir(at)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_SYSTEM", "/etc/gitconfig")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("NOT RUN: git cannot be started: {e}"));
    let mut pipe = child.stdin.take().expect("piped");
    let input = input.unwrap_or_default().to_vec();
    let writer = std::thread::spawn(move || pipe.write_all(&input));
    let out = child.wait_with_output().expect("git");
    let _ = writer.join();
    out
}

fn git(home: &Path, at: &Path, args: &[&str]) -> Vec<u8> {
    let out = git_output(home, at, args, None);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?} at {at:?}: {err}");
    out.stdout
}

fn git_version(home: &Path) -> (u32, u32, String) {
    let text = String::from_utf8_lossy(&git(home, home, &["version"])).into_owned();
    let mut numbers = text
        .split_whitespace()
        .nth(2)
        .unwrap_or_default()
        .split('.')
        .map(|n| n.parse().unwrap_or(0));
    let (major, minor) = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    (major, minor, text.trim().to_owned())
}

/// `git init`, with upper and lower case counted as on Linux.
fn git_repo(home: &Path, at: &Path) {
    std::fs::create_dir_all(at).expect("mkdir");
    git(home, at, &["init", "-q", "-b", "main"]);
    append(
        &at.join(".git/config"),
        b"[core]\n\tignorecase = false\n\tprecomposeunicode = false\n",
    );
}

/// The least that is a repository for the daemon (rule 3), made by hand: no `info/exclude`, whose
/// bytes would count against the limits.
fn bare_minimum(at: &Path) {
    for folder in [".git/objects", ".git/refs"] {
        std::fs::create_dir_all(at.join(folder)).expect("mkdir");
    }
    std::fs::write(at.join(".git/HEAD"), "ref: refs/heads/main\n").expect("HEAD");
}

fn append(path: &Path, bytes: &[u8]) {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    file.write_all(bytes).expect("write");
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

fn split0(bytes: &[u8]) -> BTreeSet<Vec<u8>> {
    let parts = bytes.split(|b| *b == 0).filter(|p| !p.is_empty());
    parts.map(<[u8]>::to_vec).collect()
}

/// A folder outside every repository, removed also when the test fails.
struct Apart(PathBuf);

impl Apart {
    fn new(what: &str) -> Apart {
        let tmp = std::env::temp_dir()
            .canonicalize()
            .expect("the temporary folder");
        let path = tmp.join(format!("wb-{what}-{}", id()));
        std::fs::create_dir(&path).expect("mkdir");
        Apart(path)
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- what is in a folder ----

/// Path from the top, as bytes, and `d`, `f`, `l` or `?`. No `.git` of any kind, and nothing below.
type Tree = BTreeMap<Vec<u8>, char>;

fn tree_of(top: &Path) -> Tree {
    let mut found = Tree::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let listed = std::fs::read_dir(top.join(&folder));
        for entry in listed.unwrap_or_else(|e| panic!("{}: {e}", top.join(&folder).display())) {
            let entry = entry.expect("an entry");
            if entry.file_name() == ".git" {
                continue;
            }
            let place = folder.join(entry.file_name());
            let kind = entry.file_type().expect("a type");
            let letter = if kind.is_symlink() {
                'l'
            } else if kind.is_dir() {
                folders.push(place.clone());
                'd'
            } else if kind.is_file() {
                'f'
            } else {
                '?'
            };
            found.insert(place.as_os_str().as_bytes().to_vec(), letter);
        }
    }
    found
}

fn files(tree: &Tree) -> BTreeSet<Vec<u8>> {
    let all = tree.iter().filter(|(_, kind)| **kind != 'd');
    all.map(|(path, _)| path.clone()).collect()
}

/// Every difference between the copy of `source` and what git says, one line each. `nested`: the
/// folders of nested repositories, where git has to be asked again.
fn differences(home: &Path, source: &Path, copy: &Tree, nested: &[String]) -> Vec<String> {
    let mut ignored = BTreeSet::new();
    for at in std::iter::once("").chain(nested.iter().map(String::as_str)) {
        let args = ["ls-files", "-z", "-o", "-i", "--exclude-standard"];
        for path in split0(&git(home, &source.join(at), &args)) {
            // A nested repository is listed as a folder.
            if path.ends_with(b"/") {
                continue;
            }
            let mut full = at.as_bytes().to_vec();
            if !full.is_empty() {
                full.push(b'/');
            }
            full.extend(path);
            ignored.insert(full);
        }
    }
    let in_source = tree_of(source);
    let (all, copied) = (files(&in_source), files(copy));
    let shown = |what: &str, path: &[u8]| format!("{what}: {}", path.escape_ascii());
    let mut found = Vec::new();
    for path in ignored.intersection(&copied) {
        found.push(shown("LEAK (git ignores it, it is copied)", path));
    }
    for path in all.difference(&ignored).filter(|p| !copied.contains(*p)) {
        found.push(shown(
            "lost (git does not ignore it, it is not copied)",
            path,
        ));
    }
    for path in copied.difference(&all) {
        found.push(shown("in the copy and not in the source", path));
    }
    // An ignored folder leaves no trace, also an empty one.
    for (path, kind) in copy {
        if in_source.get(path) != Some(kind) {
            found.push(shown("another kind in the copy", path));
        }
    }
    for at in std::iter::once("").chain(nested.iter().map(String::as_str)) {
        let prefix = if at.is_empty() {
            String::new()
        } else {
            format!("{at}/")
        };
        let inside = |p: &[u8]| {
            p.starts_with(prefix.as_bytes())
                && (!at.is_empty()
                    || !nested
                        .iter()
                        .any(|n| p.starts_with(format!("{n}/").as_bytes())))
        };
        let mut folders = Vec::new();
        for (path, _) in copy.iter().filter(|(p, k)| **k == 'd' && inside(p)) {
            folders.extend_from_slice(&path[prefix.len()..]);
            folders.push(0);
        }
        if folders.is_empty() {
            continue;
        }
        let out = git_output(
            home,
            &source.join(at),
            &["check-ignore", "-z", "--stdin"],
            Some(&folders),
        );
        // 1: none of them is ignored.
        assert!(
            matches!(out.status.code(), Some(0 | 1)),
            "check-ignore: {out:?}"
        );
        for path in split0(&out.stdout) {
            found.push(format!(
                "an ignored folder is in the copy: {prefix}{}",
                path.escape_ascii()
            ));
        }
    }
    found
}

// ---- the node ----

/// A node whose daemon skips the isolation, with a grant for the whole file system (written by the
/// test, `grant` would refuse it): the sources are wherever a case needs them.
struct Bench {
    node: Node,
    stops: Option<Stops>,
}

impl Bench {
    /// `stops`: the daemon waits before the workspace is deleted, so that the copy can be looked at.
    async fn new(stops: bool, vars: &[(&str, &str)]) -> Bench {
        let agent = beside_the_daemon("wb-fake-agent");
        beside_the_daemon("wb-worker");
        let mut node = Node::enrolled("max_workers = 4\n", &agent, "repo", Some("/")).await;
        let stops = stops.then(|| Stops::new(&node.root()));
        let mut all = vars.to_vec();
        if let Some(stops) = &stops {
            all.push(stops.var());
        }
        node.start(&all);
        Bench { node, stops }
    }

    fn home(&self) -> PathBuf {
        self.node.root().join("home")
    }

    /// A folder of the node for a source.
    fn folder(&self, name: &str) -> PathBuf {
        let path = self
            .node
            .root()
            .canonicalize()
            .expect("the root")
            .join(name);
        std::fs::create_dir_all(&path).expect("mkdir");
        path
    }

    fn command(&self, source: &Path) -> Dispatch {
        let mut d = self.node.command(dump());
        d.repo = source.to_owned();
        d
    }

    fn log(&self) -> String {
        let run = self.node.run.as_ref().expect("a daemon");
        String::from_utf8_lossy(&std::fs::read(run.log_path()).expect("the log")).into_owned()
    }

    /// One execution of `source` that completes; `look` gets the folder of the attempt while it
    /// still stands. Gives what the daemon wrote for it.
    async fn looked_at(&mut self, source: &Path, look: impl Fn(&Path)) -> Ended {
        let d = self.command(source);
        let stops = self.stops.as_ref().expect("a daemon with stops");
        rearm(&mut self.node, stops).await;
        self.node.dispatch(&d);
        let attempt = self.node.workspace(&d);
        let seen = RefCell::new(false);
        let (_, ended) = through_stops(&mut self.node, &d, stops, |_| {
            if !*seen.borrow() && attempt.join("repo").is_dir() {
                look(&attempt);
                *seen.borrow_mut() = true;
            }
        })
        .await;
        assert_eq!(ended.failure(), None, "{source:?}: {}", self.log_end());
        assert!(*seen.borrow(), "the copy of {source:?} was not seen");
        ended
    }

    async fn copy_of(&mut self, source: &Path) -> Tree {
        let found = RefCell::new(Tree::new());
        self.looked_at(source, |attempt| {
            *found.borrow_mut() = tree_of(&attempt.join("repo"))
        })
        .await;
        found.into_inner()
    }

    fn log_end(&self) -> String {
        let run = self.node.run.as_ref().expect("a daemon");
        log_tail(run.log_path())
    }

    /// The execution of `source` ends before a worker is started. Gives what the daemon logged for
    /// it.
    async fn refused(&mut self, source: &Path, what: &str) -> String {
        let before = self.log().len();
        let d = self.command(source);
        self.node.dispatch(&d);
        let ended = self.node.closed(&d).await;
        let said = self.log()[before..].to_owned();
        assert_eq!(
            ended.failure(),
            Some(("worker.spawn_failed", "workspace", false)),
            "{what}: {said}"
        );
        assert!(ended.started.is_none(), "{what}: a worker was started");
        said
    }

    async fn completes(&mut self, source: &Path, what: &str) {
        let d = self.command(source);
        self.node.dispatch(&d);
        let ended = self.node.closed(&d).await;
        assert_eq!(ended.failure(), None, "{what}: {}", self.log_end());
    }
}

// ---- the patterns of I-2 ----

const SEED: u64 = 0x0001_0A2D_6974;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn percent(&mut self, p: usize) -> bool {
        self.below(100) < p
    }
    fn weighted(&mut self, of: &[(&'static str, usize)]) -> &'static str {
        let mut at = self.below(of.iter().map(|(_, w)| w).sum());
        for (text, weight) in of {
            if at < *weight {
                return text;
            }
            at -= weight;
        }
        unreachable!("within the sum")
    }
}

const NAME: &[(&str, usize)] = &[
    ("a", 8),
    ("b", 5),
    (".", 1),
    ("-", 1),
    ("1", 1),
    ("[", 1),
    ("]", 1),
    ("!", 1),
    ("^", 1),
    (":", 1),
    ("\\", 1),
    ("$", 1),
    ("#", 1),
    (" ", 1),
    ("\t", 1),
    ("\r", 1),
    ("{", 1),
    ("}", 1),
    (",", 1),
    ("*", 1),
    ("?", 1),
];

const TOKEN: &[(&str, usize)] = &[
    ("a", 14),
    ("b", 8),
    ("/", 10),
    ("*", 9),
    ("**", 4),
    ("**/", 2),
    ("/**/", 3),
    ("/**", 2),
    ("?", 3),
    ("[", 4),
    ("]", 4),
    ("!", 1),
    ("^", 1),
    ("-", 1),
    (":", 1),
    ("\\", 4),
    ("$", 1),
    ("#", 1),
    (" ", 1),
    ("\t", 1),
    ("\r", 1),
    ("{", 1),
    ("}", 1),
    (",", 1),
    (".", 1),
    ("1", 1),
    ("SET", 9),
    ("[:digit:]", 1),
    ("[:", 1),
    (":]", 1),
    ("[[:alpha:]]", 1),
    ("[[:space:]]", 1),
];

const MEMBER: &[(&str, usize)] = &[
    ("a", 3),
    ("b", 2),
    ("-", 10),
    ("]", 1),
    ("[", 1),
    ("\\]", 6),
    ("\\-", 6),
    ("\\\\", 3),
    ("\\a", 6),
    ("!", 1),
    ("^", 1),
    (":", 1),
    ("$", 1),
    ("1", 1),
    (".", 1),
    (" ", 1),
    ("*", 1),
    ("?", 1),
    ("/", 1),
    ("a-b", 2),
    ("[:digit:]", 7),
    ("[:alpha:]", 4),
    ("[:punct:]", 2),
    ("[:space:]", 2),
    ("[:", 1),
    (":]", 1),
    ("#", 1),
    ("\t", 1),
];

fn set(r: &mut Rng, out: &mut String) {
    out.push('[');
    out.push_str(["", "", "!", "^"][r.below(4)]);
    for _ in 0..1 + r.below(7) {
        out.push_str(r.weighted(MEMBER));
    }
    out.push(']');
}

fn pattern(r: &mut Rng) -> String {
    let mut out = String::new();
    // A set almost by itself: in a long line a wrong reading of a set does not show.
    if r.percent(20) {
        out.push_str(["", "", "", "a", "!"][r.below(5)]);
        set(r, &mut out);
        out.push_str(["", "", "", "]", "a", "*"][r.below(6)]);
        return out;
    }
    for _ in 0..[1, 2, 2, 3, 3, 4, 4, 5, 6, 8][r.below(10)] {
        match r.weighted(TOKEN) {
            "SET" => set(r, &mut out),
            token => out.push_str(token),
        }
    }
    if r.percent(6) {
        out.insert_str(0, "**/");
    }
    if r.percent(10) {
        out.insert(0, '!');
    }
    if r.percent(8) {
        out.push('/');
    }
    if r.percent(5) {
        out.push_str([" ", "\t", "\r", "\\"][r.below(4)]);
    }
    out
}

/// The guards that end an attempt, written from section 3 alone: `None` for a line that the daemon
/// has to take.
fn refused_by(line: &[u8]) -> Option<&'static str> {
    if line.contains(&0) {
        return Some("G6");
    }
    if line.starts_with(b"#") {
        return None;
    }
    let find = |from: usize, what: &[u8]| {
        let rest = &line[from..];
        rest.windows(what.len())
            .position(|w| w == what)
            .map(|i| from + i)
    };
    // G9: the first wildcard of the pattern is a `**` after an ordinary character, before `/`,
    // `\/` or the end, in a pattern with a slash that is not a trailing one. The end is that
    // without a CR and the spaces behind it.
    let body = line.strip_prefix(b"!").unwrap_or(line);
    let body = body.strip_suffix(b"\r").unwrap_or(body);
    let end = body.iter().rposition(|b| *b != b' ').map_or(0, |i| i + 1);
    let body = &body[..end];
    let slashed = body.strip_suffix(b"/").unwrap_or(body).contains(&b'/');
    let body = body.strip_prefix(b"/").unwrap_or(body);
    if let Some(at) = body.iter().position(|b| b"*?[\\".contains(b)) {
        let run = body[at..].iter().take_while(|b| **b == b'*').count();
        let after = &body[at + run..];
        let crosses = after.is_empty() || after.starts_with(b"/") || after.starts_with(b"\\/");
        if slashed && run >= 2 && at > 0 && body[at - 1] != b'/' && crosses {
            return Some("G9");
        }
    }
    if find(0, b"-[:").is_some() {
        return Some("G8");
    }
    let mut at = 0;
    while let Some(open) = find(at, b"[:") {
        // The next `]` has to close a `:]`, whose `:` is not that of the `[:`.
        match find(open + 2, b"]") {
            Some(close) if close >= open + 3 && line[close - 1] == b':' => {}
            _ => return Some("G4"),
        }
        at = open + 2;
    }
    let stars = line
        .split(|b| *b != b'*')
        .filter(|run| !run.is_empty())
        .count();
    (stars > 12).then_some("G5")
}

fn name(r: &mut Rng) -> String {
    (0..1 + r.below(3)).map(|_| r.weighted(NAME)).collect()
}

/// A path that has a fair chance to match the pattern.
fn instance(r: &mut Rng, pattern: &str) -> String {
    let p: Vec<char> = pattern.trim_start_matches('!').chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < p.len() {
        match p[i] {
            '*' => {
                let mut j = i;
                while j < p.len() && p[j] == '*' {
                    j += 1;
                }
                if j - i > 1 {
                    let parts: Vec<String> =
                        (0..[0, 1, 1, 2][r.below(4)]).map(|_| name(r)).collect();
                    out.push_str(&parts.join("/"));
                } else {
                    match r.below(5) {
                        0 => {}
                        1 => out.push('a'),
                        2 => out.push('b'),
                        3 => out.push_str("ab"),
                        _ => out.push_str(&name(r)),
                    }
                }
                i = j - 1;
            }
            '?' => out.push_str(r.weighted(NAME)),
            '[' if p.get(i + 2..).is_some_and(|rest| rest.contains(&']')) => {
                let close = i + 2 + p[i + 2..].iter().position(|c| *c == ']').expect("seen");
                let body = &p[i + 1..close];
                match r.below(9) {
                    // A character of the set as git reads it: up to the first `]`.
                    0..=3 => out.push(body[r.below(body.len())]),
                    4 => out.push_str(r.weighted(NAME)),
                    5 => out.push('1'),
                    6 => out.push(']'),
                    7 => out.push('-'),
                    _ => out.push(':'),
                }
                i = close;
                while p.get(i + 1) == Some(&']') && r.percent(50) {
                    i += 1;
                }
            }
            '\\' if i + 1 < p.len() && r.percent(85) => {
                out.push(p[i + 1]);
                i += 1;
            }
            c => out.push(c),
        }
        i += 1;
    }
    if r.percent(12) {
        out.push_str(["]", "]]", ":digit:]"][r.below(3)]);
    }
    if r.percent(15) && !out.is_empty() {
        let mut chars: Vec<char> = out.chars().collect();
        let k = r.below(chars.len());
        let with = ["", "a", "/", " ", "/b/"][r.below(5)];
        chars.splice(k..=k, with.chars());
        out = chars.into_iter().collect();
    }
    out
}

/// A file at `path` below `top`, if the path is one that a case may have and nothing is in the way.
fn add(top: &Path, path: &[u8]) {
    let parts: Vec<&[u8]> = path
        .split(|b| *b == b'/')
        .filter(|p| !p.is_empty())
        .collect();
    let reserved: [&[u8]; 4] = [b".", b"..", b".git", b".gitignore"];
    if parts.is_empty() || parts.iter().any(|p| reserved.contains(p) || p.len() > 40) {
        return;
    }
    let mut at = top.to_path_buf();
    for part in &parts {
        at.push(OsStr::from_bytes(part));
    }
    if std::fs::create_dir_all(at.parent().expect("a folder")).is_ok() {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(at);
    }
}

/// The files of one case: instances of each pattern, some deeper, and some names by chance.
fn populate(r: &mut Rng, top: &Path, lines: &[String]) {
    for line in lines {
        // More for a short line with a set: the readings of a set differ in a few names only.
        let short_set = line.len() < 24 && line.contains('[');
        for _ in 0..if short_set { 10 } else { 3 } {
            let x = instance(r, line);
            add(top, x.as_bytes());
            if r.percent(25) {
                add(top, format!("{}/{x}", name(r)).as_bytes());
            }
            if r.percent(20) {
                add(top, format!("{x}/{}", name(r)).as_bytes());
            }
        }
    }
    for _ in 0..2 {
        let parts: Vec<String> = (0..[1, 1, 2, 3][r.below(4)]).map(|_| name(r)).collect();
        add(top, parts.join("/").as_bytes());
    }
}

/// One to three lines that the daemon has to take; the others are counted.
fn lines_of_a_case(r: &mut Rng, left_out: &mut BTreeMap<&'static str, usize>) -> Vec<String> {
    let mut wanted = 1;
    if r.percent(25) {
        wanted += 1 + r.below(2);
    }
    let mut lines: Vec<String> = Vec::new();
    while lines.len() < wanted {
        let line = match lines.first() {
            None => pattern(r),
            Some(first) => {
                let base = first.trim_start_matches('!').to_owned();
                let mut short = base.clone();
                short.pop();
                match r.below(6) {
                    0 => format!("!{}", pattern(r)),
                    1 => format!("!{short}"),
                    2 => format!("!{base}*"),
                    3 => pattern(r),
                    4 => "!*/".to_owned(),
                    _ => "*".to_owned(),
                }
            }
        };
        match refused_by(line.as_bytes()) {
            Some(guard) => *left_out.entry(guard).or_default() += 1,
            None => lines.push(line),
        }
    }
    lines
}

/// The lines as an ignore file: mostly `\n`, some with `\r\n`, some without a line end at the end.
fn ignore_file(r: &mut Rng, lines: &[String]) -> Vec<u8> {
    let between = ["\n", "\r\n"][r.below(2)];
    let end = ["\n", "\n", "\n", "\n", "\n", "\n", "\n", "\n", "\r\n", ""][r.below(10)];
    format!("{}{end}", lines.join(between)).into_bytes()
}

fn report(seed: u64, found: &[String], rules: &BTreeMap<String, String>) {
    for line in found {
        let case = line.split(": ").last().unwrap_or_default();
        let case = case.split('/').next().unwrap_or_default();
        let rules = rules.get(case).map_or("", String::as_str);
        eprintln!("seed {seed:#x}: {line}   rules of {case}: {rules}");
    }
}

/// One line that the daemon has to take per example of section 3, and one that it does not.
#[test]
fn the_guard_of_the_generator_is_that_of_section_3() {
    for (line, guard) in [
        ("[[:]", Some("G4")),
        ("[[:a]", Some("G4")),
        ("x[:", Some("G4")),
        ("[\\a-[:digit:]]", Some("G8")),
        ("[\\a-b-[:digit:]]", Some("G8")),
        ("*a*a*a*a*a*a*a*a*a*a*a*a*", Some("G5")),
        ("**a**a**a**a**a**a**a**a**a**a**a**", None),
        ("a\0b", Some("G6")),
        ("[[:digit:]]", None),
        ("#[[:a]", None),
        ("u[ab", None),
        ("{a,b}", None),
        ("a**/b", Some("G9")),
        ("!a**/b", Some("G9")),
        ("x/a**/b", Some("G9")),
        ("x/a**/", Some("G9")),
        ("a***/b", Some("G9")),
        ("a**\\/b", Some("G9")),
        ("x/a**", Some("G9")),
        ("/a**", Some("G9")),
        ("/a** ", Some("G9")),
        ("/a**\r", Some("G9")),
        ("a**", None),
        ("a**/", None),
        ("cmake-build-**/", None),
        ("a**b", None),
        ("x/a**b", None),
        ("**/b", None),
        ("!**/b", None),
        ("a/**/b", None),
        ("a/**", None),
        ("a*/b", None),
        ("a*/**/b", None),
        // Another wildcard comes first.
        ("?**/b", None),
        ("*a**/b", None),
        ("a\\**/b", None),
    ] {
        assert_eq!(refused_by(line.as_bytes()), guard, "{line:?}");
    }
}

// ---- I-2 ----

/// The rows "same" of section 3, each form by itself: the lines of one `.gitignore` and the files
/// of its folder.
fn forms() -> Vec<(&'static str, Vec<u8>, Vec<&'static str>)> {
    let case = |label, rules: &str, files: &[&'static str]| {
        (label, rules.as_bytes().to_vec(), files.to_vec())
    };
    vec![
        case("braces", "{a,b}\n", &["{a,b}", "a", "b"]),
        case("dollar", "$a\n", &["$a", "a"]),
        case("tab_end", "a\t\n", &["a\t", "a"]),
        case("digit", "f[[:digit:]]\n", &["f1", "fa", "f[", "f:"]),
        case(
            "alpha_space",
            "[[:alpha:]][[:space:]]x\n",
            &["a x", "1 x", "a.x"],
        ),
        case(
            "escaped_in_set",
            "x[\\]]\ny[\\a-c]\nz[\\-a]\n",
            &["x]", "x\\", "yb", "y-", "z-", "za", "zb"],
        ),
        case("unclosed", "u[ab\nkept\n", &["u[ab", "ua", "ub", "kept"]),
        case(
            "stars",
            "**/p\nq/**\nr/**/s\nc**d\n",
            &["p", "m/p", "q/x", "q/y/z", "r/s", "r/m/n/s", "cxd", "c/d"],
        ),
        case(
            "slashes",
            "/top\nmid/x\ndir/\n",
            &[
                "top",
                "deep/top",
                "mid/x",
                "deep/mid/x",
                "dir/in",
                "deep/dir/in",
                "file/dir",
            ],
        ),
        case(
            "negation",
            "*\n!keep\n!sub/\n!sub/too\n",
            &["keep", "gone", "sub/too", "sub/gone"],
        ),
        case(
            "hash_bang",
            "\\#h\n\\!i\n#j\n",
            &["#h", "!i", "#j", "h", "i"],
        ),
        case("spaces", "sp   \nesc\\ \n", &["sp", "sp   ", "esc ", "esc"]),
        case(
            "crlf",
            "c\r\n!d\r\nd*\r\n!de\r\n",
            &["c", "c\r", "d", "de", "df"],
        ),
        case("g1_cr_at_end", ".env\r", &[".env", ".env\r", "kept"]),
        case(
            "g1_no_end",
            "kept_not\nlast",
            &["last", "kept_not", "lastx"],
        ),
        case("g2_mark", "\u{feff}.env\n", &[".env", "\u{feff}.env"]),
        case(
            "g2_two_marks",
            "\u{feff}\u{feff}bb\n",
            &["bb", "\u{feff}bb"],
        ),
        case("g2_utf7_mark", "+/v8x\n", &["+/v8x", "x", "+/x"]),
        case("g3_tab", "\t\n", &["\t", "t"]),
        case("g3_negated_tab", "*\n!\t\n", &["\t", "t"]),
        case("g3_cr", "\r\r\n", &["\r", "r"]),
        case("case_counts", "UPPER\n", &["upper"]),
    ]
}

#[tokio::test]
async fn t10i02_the_copy_leaves_out_exactly_what_git_ignores() {
    let mut bench = Bench::new(true, &[]).await;
    let home = bench.home();
    let (_, _, version) = git_version(&home);
    let system = git_output(
        &home,
        &home,
        &["config", "--system", "--list", "--show-origin"],
        None,
    );
    fact(format_args!(
        "seed {SEED:#x}; {version}; system configuration of git: {} bytes",
        system.stdout.len()
    ));
    let mut r = Rng(SEED);
    let mut found = Vec::new();

    // 10,000 patterns, one level, in batches that stay far below the limits of one copy.
    let mut left_out = BTreeMap::new();
    let (mut patterns, mut cases, mut compared, mut ignored) = (0, 0, 0, 0);
    let mut deep = 0;
    while patterns < 10_000 {
        let source = bench.folder(&format!("gen{cases}"));
        git_repo(&home, &source);
        let mut rules = BTreeMap::new();
        let mut in_batch = 0;
        while in_batch < 2_000 && patterns < 10_000 {
            let lines = lines_of_a_case(&mut r, &mut left_out);
            deep += lines
                .iter()
                .filter(|l| l.trim_start_matches('!').starts_with("**/") || l.contains("/**/"))
                .count();
            let case = format!("c{cases:05}");
            let folder = source.join(&case);
            std::fs::create_dir(&folder).expect("mkdir");
            populate(&mut r, &folder, &lines);
            let text = ignore_file(&mut r, &lines);
            write(&folder.join(".gitignore"), &text);
            rules.insert(case, text.escape_ascii().to_string());
            in_batch += lines.len();
            patterns += lines.len();
            cases += 1;
        }
        let copy = bench.copy_of(&source).await;
        compared += files(&tree_of(&source)).len();
        ignored += files(&tree_of(&source)).len() - files(&copy).len();
        let here = differences(&home, &source, &copy, &[]);
        report(SEED, &here, &rules);
        found.extend(here);
    }
    fact(format_args!(
        "{patterns} patterns in {cases} folders, {compared} files and links, {ignored} left out; \
         {deep} with `**/` at the start or after `/`; \
         lines left out by the guard of the test, for each guard: {left_out:?}"
    ));
    assert!(deep > 300, "too few lines with `**/`: {deep}");
    assert!(
        ignored > compared / 20,
        "the generator hardly ignores anything"
    );

    // Several levels at once: the user's file, `info/exclude` and three `.gitignore` files.
    let source = bench.folder("levels");
    git_repo(&home, &source);
    let (mut of_user, mut of_info, mut rules) = (String::new(), String::new(), BTreeMap::new());
    let mut spread = 0;
    let mut left_out = BTreeMap::new();
    for n in 0..300 {
        let case = format!("s{n:03}");
        let folder = source.join(&case);
        std::fs::create_dir(&folder).expect("mkdir");
        let base = lines_of_a_case(&mut r, &mut left_out)[0].clone();
        let bare = base.trim_start_matches('!').to_owned();
        let mut said = String::new();
        for level in 0..5 {
            if !r.percent(65) {
                continue;
            }
            let mut line = match r.below(4) {
                0 => bare.clone(),
                1 => format!("!{bare}"),
                2 => base.clone(),
                _ => pattern(&mut r),
            };
            // A line of a file of the whole repository is bound to the folder of the case.
            if level < 2 {
                let negated = if line.starts_with('!') { "!" } else { "" };
                let rest = line.trim_start_matches('!').to_owned();
                let within = rest.trim_end_matches([' ', '\t', '\r', '/']).contains('/');
                line = match within {
                    true => format!("{negated}{case}/{}", rest.trim_start_matches('/')),
                    false => format!("{negated}{case}/**/{rest}"),
                };
            }
            if refused_by(line.as_bytes()).is_some() {
                continue;
            }
            spread += 1;
            said.push_str(&format!("level {level}: {:?}; ", line));
            let line = format!("{line}\n");
            match level {
                0 => of_user.push_str(&line),
                1 => of_info.push_str(&line),
                2 => write(&folder.join(".gitignore"), line.as_bytes()),
                3 => write(&folder.join("a/.gitignore"), line.as_bytes()),
                _ => write(&folder.join("a/b/.gitignore"), line.as_bytes()),
            }
        }
        // The folders first: a name by chance must not take their place.
        std::fs::create_dir_all(folder.join("a/b")).expect("mkdir");
        for below in ["", "a", "a/b"] {
            populate(&mut r, &folder.join(below), std::slice::from_ref(&base));
        }
        rules.insert(case, said);
    }
    write(&home.join(".config/git/ignore"), of_user.as_bytes());
    write(&source.join(".git/info/exclude"), of_info.as_bytes());

    // Each form of section 3 by itself.
    for (label, text, names) in forms() {
        let folder = source.join(label);
        write(&folder.join(".gitignore"), &text);
        for one in names {
            add(&folder, one.as_bytes());
        }
        rules.insert(label.to_owned(), text.escape_ascii().to_string());
    }
    // Links are judged by their own name; an ignore file that is a link or a folder has no rules.
    let links = source.join("links");
    write(&links.join(".gitignore"), b".env\nd/\nto_folder\n");
    write(&links.join("plain"), b"x\n");
    write(&links.join("real/in"), b"x\n");
    symlink("plain", links.join(".env")).expect("symlink");
    symlink("real", links.join("d")).expect("symlink");
    symlink("real", links.join("to_folder")).expect("symlink");
    write(&source.join("linked_file/rules"), b".env\n");
    write(&source.join("linked_file/.env"), b"x\n");
    symlink("rules", source.join("linked_file/.gitignore")).expect("symlink");
    write(&source.join("folder_file/.gitignore/.env"), b"x\n");
    write(&source.join("folder_file/.env"), b"x\n");
    // A tracked file that no rule matches is copied, also `.env`.
    write(&source.join("tracked/.env"), b"x\n");
    git(&home, &source, &["add", "-f", "tracked/.env"]);
    // Nested repositories: each judges by itself, and no outer rule matches inside them.
    let mut nested = Vec::new();
    for n in 0..6 {
        let case = format!("n{n}");
        let at = source.join(&case).join("sub");
        git_repo(&home, &at);
        let lines = lines_of_a_case(&mut r, &mut left_out);
        populate(&mut r, &at, &lines);
        let text = ignore_file(&mut r, &lines);
        write(&at.join(".gitignore"), &text);
        rules.insert(case.clone(), text.escape_ascii().to_string());
        nested.push(format!("{case}/sub"));
    }
    // Names and patterns that are not UTF-8. A file system may refuse such a name.
    let raw = source.join("raw");
    std::fs::create_dir(&raw).expect("mkdir");
    if std::fs::write(raw.join(OsStr::from_bytes(b"probe\xff")), "").is_ok() {
        write(&raw.join(".gitignore"), b"a\xff\n[\xfe]x\nc?d\n*\x80\n");
        for one in [
            b"a\xff".as_slice(),
            b"a\xfe",
            b"\xfex",
            b"\xffx",
            b"c\xffd",
            b"z\x80",
            b"z\x81",
        ] {
            add(&raw, one);
        }
        fact(format_args!("names that are not UTF-8: compared"));
    } else {
        fact(format_args!(
            "NOT RUN: names that are not UTF-8, this file system refuses them"
        ));
    }

    let copy = bench.copy_of(&source).await;
    let here = differences(&home, &source, &copy, &nested);
    report(SEED, &here, &rules);
    found.extend(here);
    assert!(
        copy.contains_key(b"tracked/.env".as_slice()),
        "a tracked file"
    );
    fact(format_args!(
        "{spread} patterns spread over five levels, {} forms",
        forms().len()
    ));
    assert!(
        found.is_empty(),
        "seed {SEED:#x}: {} differences from {version}, printed above; the first: {:#?}",
        found.len(),
        &found[..found.len().min(10)]
    );
    drop(bench);
    the_users_file_is_found_as_git_finds_it().await;
    the_rows_that_differ_from_git().await;
}

/// The user's file by each way of section 4: one execution each, compared with git.
async fn the_users_file_is_found_as_git_finds_it() {
    let mut bench = Bench::new(true, &[]).await;
    let home = bench.home();
    let source = bench.folder("source");
    git_repo(&home, &source);
    for name in ["by_default", "by_home", "by_xdg", "quoted", "kept"] {
        write(&source.join(name), b"x\n");
    }
    for (file, rule) in [
        (".config/git/ignore", "by_default\n"),
        ("u_home", "by_home\n"),
        ("u_xdg", "by_xdg\n"),
        ("u quoted", "quoted\n"),
    ] {
        write(&home.join(file), rule.as_bytes());
    }
    let xdg = home.join(".config/git/config");
    let own = home.join(".gitconfig");
    let absolute = format!(
        "[core]\n\texcludesFile = \"{}\"\n",
        home.join("u quoted").display()
    );
    // A line that continues is part of its key; a comment with a backslash does not continue.
    let continued =
        "[core]\n\ta = x \\\n\texcludesFile = ~/nowhere\n# c \\\n\texcludesFile = ~/u_home\n";
    let cases: [(&str, &str, &str, &str); 6] = [
        ("continued lines", "", continued, "by_home"),
        ("by_default", "", "", "by_default"),
        (
            "~/.gitconfig",
            "",
            "[core]\n\texcludesFile = ~/u_home\n",
            "by_home",
        ),
        (
            "the XDG file",
            "[core]\n\texcludesFile = ~/u_xdg\n",
            "",
            "by_xdg",
        ),
        (
            "both, the last wins",
            "[core]\n\texcludesFile = ~/u_xdg\n",
            "[core]\n\texcludesFile = ~/u_home\n",
            "by_home",
        ),
        ("a quoted absolute path", "", &absolute, "quoted"),
    ];
    for (what, in_xdg, in_home, gone) in cases {
        write(&xdg, in_xdg.as_bytes());
        write(&own, in_home.as_bytes());
        let copy = bench.copy_of(&source).await;
        let here = differences(&home, &source, &copy, &[]);
        assert_eq!(here, Vec::<String>::new(), "{what}");
        assert!(
            !copy.contains_key(gone.as_bytes()),
            "{what}: {gone} is copied"
        );
        assert!(copy.contains_key(b"kept".as_slice()), "{what}");
    }
    // Links are followed: the files are the owner's.
    write(
        &home.join("real_config"),
        b"[core]\n\texcludesFile = ~/linked_rules\n",
    );
    symlink("u_home", home.join("linked_rules")).expect("symlink");
    std::fs::remove_file(&own).expect("remove");
    symlink("real_config", &own).expect("symlink");
    write(&xdg, b"");
    let copy = bench.copy_of(&source).await;
    assert_eq!(
        differences(&home, &source, &copy, &[]),
        Vec::<String>::new(),
        "links"
    );
    assert!(!copy.contains_key(b"by_home".as_slice()), "links");

    // `$XDG_CONFIG_HOME` in the place of `~/.config`.
    let folder = Apart::new("xdg");
    write(&folder.0.join("git/ignore"), b"by_xdg_home\n");
    let var = folder.0.to_str().expect("UTF-8");
    let mut bench = Bench::new(true, &[("XDG_CONFIG_HOME", var)]).await;
    let home = bench.home();
    write(&home.join(".config/git/ignore"), b"by_default\n");
    let source = bench.folder("source");
    bare_minimum(&source);
    for name in ["by_default", "by_xdg_home", "by_xdg_config"] {
        write(&source.join(name), b"x\n");
    }
    let copy = bench.copy_of(&source).await;
    let want: [&[u8]; 2] = [b"by_default", b"by_xdg_config"];
    assert_eq!(copy.keys().map(Vec::as_slice).collect::<Vec<_>>(), want);
    write(&home.join("rules"), b"by_xdg_config\n");
    write(
        &folder.0.join("git/config"),
        b"[core]\n\texcludesFile = ~/rules\n",
    );
    let copy = bench.copy_of(&source).await;
    let want: [&[u8]; 2] = [b"by_default", b"by_xdg_home"];
    assert_eq!(copy.keys().map(Vec::as_slice).collect::<Vec<_>>(), want);
    fact(format_args!(
        "NOT RUN: core.excludesFile of /etc/gitconfig, only root can write it (unit test, I-6)"
    ));
}

/// The rows of section 4 that differ from git, checked for what they say.
async fn the_rows_that_differ_from_git() {
    let mut bench = Bench::new(true, &[]).await;
    let home = bench.home();
    let names = |copy: &Tree| {
        let all = copy.keys().map(|p| p.escape_ascii().to_string());
        all.collect::<Vec<_>>()
    };
    let lines_with = |said: &str, word: &str| {
        let all = said.lines().map(str::to_lowercase);
        all.filter(|line| line.contains(word)).count()
    };

    // Stricter: a tracked file that a rule matches is left out. Copies more: a `.gitignore` that
    // is in the index and not on the disk is not seen.
    let source = bench.folder("tracked");
    git_repo(&home, &source);
    write(&source.join(".gitignore"), b"kept.log\n");
    write(&source.join("kept.log"), b"x\n");
    write(&source.join("sub/.gitignore"), b"later\n");
    write(&source.join("sub/later"), b"x\n");
    git(&home, &source, &["add", "-f", "kept.log", "sub/.gitignore"]);
    std::fs::remove_file(source.join("sub/.gitignore")).expect("remove");
    let copy = bench.copy_of(&source).await;
    assert_eq!(names(&copy), [".gitignore", "sub", "sub/later"]);

    // Copies more: `.git` as a file is the top of a repository, and its `info/exclude` is not
    // read. (`.git` as a link ends the attempt: `t10i04`.)
    let elsewhere = bench.folder("elsewhere");
    bare_minimum(&elsewhere);
    write(&elsewhere.join(".git/info/exclude"), b"by_exclude\n");
    let source = bench.folder("pointed");
    let to = format!("gitdir: {}\n", elsewhere.join(".git").display());
    write(&source.join(".git"), to.as_bytes());
    write(&source.join(".gitignore"), b"by_ignore\n");
    for name in ["by_exclude", "by_ignore"] {
        write(&source.join(name), b"x\n");
    }
    let before = bench.log().len();
    let copy = bench.copy_of(&source).await;
    let kept = names(&copy);
    assert!(kept.contains(&"by_exclude".to_owned()), "{kept:?}");
    assert!(!kept.contains(&"by_ignore".to_owned()), "{kept:?}");
    let said = &bench.log()[before..];
    assert_eq!(lines_with(said, "info/exclude"), 1, "{said}");

    // Copies more: what `.git/config` says about rules is not followed, one line per word.
    let source = bench.folder("words");
    bare_minimum(&source);
    write(
        &source.join(".git/config"),
        b"[include]\n\tpath = x\n[core]\n\texcludesFile = rules\n\tignoreCase = true\n\
          \tsparseCheckout = true\n[extensions]\n\tworktreeConfig = true\n",
    );
    write(&source.join("rules"), b"up\n");
    write(&source.join(".gitignore"), b"UP\n");
    write(&source.join("up"), b"x\n");
    let before = bench.log().len();
    let copy = bench.copy_of(&source).await;
    assert_eq!(names(&copy), [".gitignore", "rules", "up"]);
    let said = &bench.log()[before..];
    for word in [
        "include",
        "excludesfile",
        "ignorecase",
        "sparsecheckout",
        "worktree",
    ] {
        assert_eq!(lines_with(said, word), 1, "{word}: {said}");
    }
}

// ---- I-4 ----

const MARK: &str = "WBVALUE7f3a";

fn mkfifo(path: &Path) {
    let out = Command::new("mkfifo").arg(path).output().expect("mkfifo");
    assert!(out.status.success(), "mkfifo: {out:?}");
}

/// A source of one repository below `bench`, made by `make`.
fn source_of(bench: &Bench, name: &str, make: impl FnOnce(&Path)) -> PathBuf {
    let at = bench.folder(name);
    bare_minimum(&at);
    write(&at.join("a.txt"), b"a\n");
    make(&at);
    at
}

#[tokio::test]
async fn t10i04_what_is_not_understood_and_each_passed_limit_end_the_attempt() {
    let mut bench = Bench::new(false, &[]).await;
    let home = bench.home();
    let clean = source_of(&bench, "clean", |_| {});
    bench.completes(&clean, "control").await;

    // (the case, the lines of its `.gitignore`)
    let many_stars = "*a".repeat(13);
    let escaped_star = format!("{}\\*", "*a".repeat(12));
    for (n, (what, line)) in [
        ("G4 [[:]", "x[[:]y"),
        ("G4 [[:a]", "[[:a]"),
        ("G8 first", "[\\a-[:digit:]]"),
        ("G8 second", "[\\a-b-[:digit:]]"),
        ("G5, 13 groups", many_stars.as_str()),
        ("G5, `\\*` is a group", escaped_star.as_str()),
        ("G6 NUL", "a\0b"),
        ("G9", "a**/b"),
        ("G9 below a folder", "x/a**/b"),
        ("G9 negated", "!a**/b"),
        ("G9 before an escaped slash", "a**\\/b"),
        ("G9 at the end", "x/a**"),
        ("G9 at the end, a space behind", "/a** "),
        // git below 2.52 ignores `ab/c` here, a newer one does not.
        ("G9 with a later `!`", "/a**\n!/ab/"),
    ]
    .into_iter()
    .enumerate()
    {
        let source = source_of(&bench, &format!("line{n}"), |at| {
            write(
                &at.join("sub/.gitignore"),
                format!("{line}\n{MARK}\n").as_bytes(),
            );
        });
        let said = bench.refused(&source, what).await;
        assert!(
            said.contains(".gitignore"),
            "{what}: the file is not named: {said}"
        );
        assert!(
            !said.contains(MARK),
            "{what}: a value of the file is logged"
        );
    }
    let source = source_of(&bench, "info", |at| {
        write(&at.join(".git/info/exclude"), b"[[:a]\n");
    });
    let said = bench.refused(&source, "G4 in info/exclude").await;
    assert!(said.contains("exclude"), "{said}");
    write(&home.join(".config/git/ignore"), b"[[:a]\n");
    let said = bench.refused(&clean, "G4 in the user's file").await;
    assert!(said.contains("ignore"), "{said}");
    write(&home.join(".config/git/ignore"), b"a**/b\n");
    bench.refused(&clean, "G9 in the user's file").await;
    std::fs::remove_file(home.join(".config/git/ignore")).expect("remove");
    bench.completes(&clean, "after the user's file").await;
    let source = source_of(&bench, "g9_controls", |at| {
        write(
            &at.join(".gitignore"),
            b"a**\na**/\ncmake-build-**/\na**b\nx/a**b\n**/b\na/**/b\na/**\na*/b\na*/**/b\n",
        );
    });
    bench
        .completes(&source, "control: the neighbours of G9")
        .await;

    // A name with a line break is escaped.
    let source = source_of(&bench, "broken_name", |at| {
        write(&at.join("first\nsecond/.gitignore"), b"[[:a]\n");
    });
    let said = bench.refused(&source, "a name with a line break").await;
    assert!(said.contains("first") && said.contains("second"), "{said}");
    assert!(
        !said.contains("first\nsecond"),
        "the line break is not escaped: {said}"
    );

    // What is never opened, and what cannot be read.
    let source = source_of(&bench, "fifo", |at| mkfifo(&at.join(".gitignore")));
    bench.refused(&source, "a FIFO as .gitignore").await;
    let source = source_of(&bench, "socket", |at| {
        // The path of a socket is short on macOS: bound through a short link to the folder. (A
        // rename from the temporary folder would fail across file systems.)
        let short = std::env::temp_dir().join(format!("wb-i4-{}", std::process::id()));
        let _ = std::fs::remove_file(&short);
        symlink(at, &short).expect("symlink");
        let bound = UnixListener::bind(short.join(".gitignore"));
        std::fs::remove_file(&short).expect("remove");
        bound.expect("a socket");
    });
    bench.refused(&source, "a socket as .gitignore").await;
    let source = source_of(&bench, "linked_info", |at| {
        write(&at.join("rules"), b"a\n");
        std::fs::create_dir_all(at.join(".git/info")).expect("mkdir");
        symlink("../../rules", at.join(".git/info/exclude")).expect("symlink");
    });
    bench.refused(&source, "info/exclude is a link").await;
    let source = source_of(&bench, "unreadable", |at| {
        write(&at.join(".gitignore"), b"a\n");
        let none = std::fs::Permissions::from_mode(0o000);
        std::fs::set_permissions(at.join(".gitignore"), none).expect("chmod");
    });
    if std::fs::read(source.join(".gitignore")).is_err() {
        let what = "a .gitignore without read permission";
        let said = bench.refused(&source, what).await;
        assert!(said.contains(".gitignore"), "{what}: {said}");
    } else {
        fact(format_args!(
            "NOT RUN: an unreadable file, this user reads every file"
        ));
    }
    fact(format_args!(
        "NOT RUN: a device as .gitignore, only root can make one"
    ));
    // A `.git` that is neither a repository nor none of it (rule 3).
    let source = source_of(&bench, "between", |at| {
        write(&at.join("sub/.git/HEAD"), b"ref: refs/heads/main\n");
    });
    bench.refused(&source, "a .git with a HEAD only").await;
    let source = source_of(&bench, "head_link", |at| {
        std::fs::rename(at.join(".git/HEAD"), at.join(".git/real")).expect("rename");
        symlink("real", at.join(".git/HEAD")).expect("symlink");
    });
    bench.refused(&source, "a .git whose HEAD is a link").await;

    // The configuration of the user.
    for (what, text) in [
        ("a relative path", "[core]\n\texcludesFile = ignore\n"),
        (
            "another user's home",
            "[core]\n\texcludesFile = ~other/ignore\n",
        ),
        ("a variable", "[core]\n\texcludesFile = $HOME/ignore\n"),
        ("a header that is not understood", "[core\n\tx = 1\n"),
        (
            "a key on the header line",
            "[core] excludesFile = /nowhere\n",
        ),
    ] {
        write(&home.join(".gitconfig"), text.as_bytes());
        let said = bench.refused(&clean, what).await;
        assert!(
            said.contains("gitconfig"),
            "{what}: the file is not named: {said}"
        );
    }
    write(
        &home.join(".gitconfig"),
        b"[core]\n\texcludesFile = \"~/nowhere\"\n",
    );
    bench
        .completes(&clean, "control: a file that is not there")
        .await;
    std::fs::remove_file(home.join(".gitconfig")).expect("remove");

    // Each limit at its value and one past it. Comment lines of 1,024 bytes with their line end.
    let comment = format!("#{}\n", "c".repeat(1022));
    let full = comment.repeat(256);
    assert_eq!(full.len(), 256 * 1024);
    let at_limit: [(&str, String); 5] = [
        (
            "12 groups of side-by-side stars",
            format!("{}\n", "**a".repeat(12)),
        ),
        ("256 KiB a file", full.clone()),
        ("10,000 lines a file", "a1\n".repeat(10_000)),
        ("1 KiB a line", format!("{}\n", "b".repeat(1024))),
        ("12 groups of stars", format!("{}\n", "*a".repeat(12))),
    ];
    let past: [(&str, String); 3] = [
        ("256 KiB and a byte", format!("{full}\n")),
        ("10,001 lines", "a1\n".repeat(10_001)),
        (
            "a line of 1 KiB and a byte",
            format!("{}\n", "b".repeat(1025)),
        ),
    ];
    for (n, (what, text)) in at_limit.iter().enumerate() {
        let source = source_of(&bench, &format!("at{n}"), |at| {
            write(&at.join(".gitignore"), text.as_bytes());
        });
        bench.completes(&source, what).await;
    }
    for (n, (what, text)) in past.iter().enumerate() {
        let source = source_of(&bench, &format!("past{n}"), |at| {
            write(&at.join(".gitignore"), text.as_bytes());
        });
        bench.refused(&source, what).await;
    }
    // The user's ignore file has the limits of every ignore file. A configuration file has those of
    // size and lines, and none for a line.
    let comments = |lines: usize| "#\n".repeat(lines);
    let long = |bytes: usize| format!("#{}\n", "c".repeat(bytes - 1));
    for file in [".gitconfig", ".config/git/ignore"] {
        for (what, text) in [
            ("256 KiB", full.clone()),
            ("10,000 lines", comments(10_000)),
            ("a line of 1 KiB", long(1024)),
        ] {
            write(&home.join(file), text.as_bytes());
            bench.completes(&clean, &format!("{file}: {what}")).await;
        }
        for (what, text) in [
            ("256 KiB and a byte", format!("{full}\n")),
            ("10,001 lines", comments(10_001)),
        ] {
            write(&home.join(file), text.as_bytes());
            bench.refused(&clean, &format!("{file}: {what}")).await;
        }
        write(&home.join(file), long(1025).as_bytes());
        let what = format!("{file}: a line of 1 KiB and a byte");
        if file == ".gitconfig" {
            bench.completes(&clean, &what).await;
        } else {
            bench.refused(&clean, &what).await;
        }
        std::fs::remove_file(home.join(file)).expect("remove");
    }
    // Of one copy: 4 MiB and 100,000 lines of rules in total.
    for (name, each, folders, more) in [
        ("bytes", full.clone(), 16, "\n".to_owned()),
        ("lines", "a1\n".repeat(10_000), 10, "a1\n".to_owned()),
    ] {
        let source = source_of(&bench, &format!("total_{name}"), |at| {
            for n in 0..folders {
                write(&at.join(format!("f{n:02}/.gitignore")), each.as_bytes());
            }
        });
        bench
            .completes(&source, &format!("the total of {name}, at the limit"))
            .await;
        write(&source.join("one_more/.gitignore"), more.as_bytes());
        bench
            .refused(&source, &format!("the total of {name}, past the limit"))
            .await;
    }
    // 100 levels.
    let source = source_of(&bench, "levels", |at| {
        let mut deep = at.to_path_buf();
        for _ in 0..99 {
            deep.push("d");
            write(&deep.join(".gitignore"), b"x\n");
        }
    });
    bench.completes(&source, "100 levels").await;
    let deepest = source.join(["d"; 99].join("/"));
    write(&deepest.join("d/d/.gitignore"), b"x\n");
    bench.refused(&source, "101 levels").await;

    // What is no source at all: a `.git` folder, a bare repository, and what lies in one.
    let holder = source_of(&bench, "holder", |at| {
        std::fs::create_dir(at.join("refs")).expect("mkdir");
        write(&at.join("refs/f"), b"x\n");
    });
    let bare = bench.folder("bare");
    git(&home, &bare, &["init", "-q", "--bare", "-b", "main"]);
    let in_git = "the source is a .git folder or lies in one";
    let is_bare = "the source is a bare repository or lies in one";
    for (what, source, why) in [
        ("a .git folder", holder.join(".git"), in_git),
        (
            "a folder in a .git folder",
            holder.join(".git/objects"),
            in_git,
        ),
        ("a folder named .Git", bench.folder("cased/.Git"), in_git),
        ("a bare repository", bare.clone(), is_bare),
        ("a folder in a bare repository", bare.join("refs"), is_bare),
    ] {
        let said = bench.refused(&source, what).await;
        assert!(said.contains(why), "{what}: {said}");
    }
    // A bare source counts also when one of the three is a link.
    for linked in ["HEAD", "objects", "refs"] {
        let source = bench.folder(&format!("bare_{linked}"));
        git(&home, &source, &["init", "-q", "--bare", "-b", "main"]);
        std::fs::rename(source.join(linked), source.join("real")).expect("rename");
        symlink("real", source.join(linked)).expect("symlink");
        let what = format!("a bare repository whose {linked} is a link");
        let said = bench.refused(&source, &what).await;
        assert!(said.contains(is_bare), "{what}: {said}");
    }
    bench
        .completes(&holder, "control: an ordinary folder `refs`")
        .await;
    let worktree = bare.join("worktree");
    write(&worktree.join(".git"), b"gitdir: ..\n");
    write(&worktree.join("a.txt"), b"a\n");
    bench
        .completes(&worktree, "control: a worktree inside a bare repository")
        .await;

    // Both a `.git` and the three names: at the source, above it, and `logs` of it as the source.
    let both = bench.folder("both");
    git_repo(&home, &both);
    write(&both.join("HEAD"), b"ref: refs/heads/main\n");
    for name in ["objects", "refs", "logs", "below"] {
        std::fs::create_dir(both.join(name)).expect("mkdir");
    }
    for source in [both.clone(), both.join("logs"), both.join("below")] {
        let what = format!("a .git beside the three names: {source:?}");
        let said = bench.refused(&source, &what).await;
        assert!(said.contains(is_bare), "{what}: {said}");
    }

    // `.git` as a link, to a repository and to nothing, at the source and above it.
    let pointed = source_of(&bench, "pointed_at", |_| {});
    for (name, to) in [
        ("to_repo", pointed.join(".git")),
        ("to_nothing", pointed.join("none")),
    ] {
        let at = bench.folder(name);
        symlink(&to, at.join(".git")).expect("symlink");
        write(&at.join("below/a.txt"), b"a\n");
        for source in [at.clone(), at.join("below")] {
            let what = format!(".git is a link: {name}, {source:?}");
            let said = bench.refused(&source, &what).await;
            assert!(said.contains(".git is a link"), "{what}: {said}");
        }
    }

    // 30 reasons for a log line: 20 are written, then the number of the rest.
    let many = source_of(&bench, "many", |at| {
        for n in 0..30 {
            write(&at.join(format!("r{n:02}/.git")), b"gitdir: ../none\n");
        }
    });
    let before = bench.log().len();
    let d = bench.command(&many);
    bench.node.dispatch(&d);
    let ended = bench.node.closed(&d).await;
    assert_eq!(ended.failure(), None, "{}", bench.log_end());
    let said = bench.log()[before..].to_owned();
    let about: Vec<&str> = said
        .lines()
        .filter(|l| l.contains("info/exclude"))
        .collect();
    assert_eq!(about.len(), 20, "{said}");
    let execution = d.execution.to_string();
    assert!(about.iter().all(|l| l.contains(&execution)), "{said}");
    assert!(
        said.lines().any(|l| l.contains(&execution)
            && !l.contains("info/exclude")
            && l.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .any(|word| word == "10")),
        "no line with the number of the rest: {said}"
    );

    bench.completes(&clean, "the next execution").await;
    drop(bench);
    what_runs_and_is_looked_at_in_the_copy().await;
}

/// The cases of I-4 that run: a configuration with a long line or past a limit, and a `.git` link
/// in a folder inside the source.
async fn what_runs_and_is_looked_at_in_the_copy() {
    let mut bench = Bench::new(true, &[]).await;
    let home = bench.home();
    let long = format!("[http]\n\textraHeader = {}\n", "c".repeat(1024));
    // git works in the copy after a long line; past a limit of the file it refuses.
    for (name, text, carried) in [
        ("long_line", long.clone(), true),
        (
            "big_file",
            format!("#{}\n", "c".repeat(1022)).repeat(257),
            false,
        ),
        ("many_lines", "#\n".repeat(10_001), false),
    ] {
        let source = bench.folder(name);
        git_repo(&home, &source);
        a_commit(&home, &source);
        append(&source.join(".git/config"), text.as_bytes());
        if carried {
            write(&home.join(".gitconfig"), long.as_bytes());
        }
        let other = bench.folder("other");
        let kept = kept_copy(&mut bench, &source).await;
        let out = git_output(&other, &kept.0.join("repo"), &["status"], None);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.success(),
            carried,
            "{name}: git in the copy: {err}"
        );
        assert!(
            carried || err.contains("notcopiedbywbdaemon"),
            "{name}: {err}"
        );
        let _ = std::fs::remove_file(home.join(".gitconfig"));
    }

    // A link to a repository and to nothing, in a folder inside the source: it runs, and an outer
    // rule still holds there.
    let pointed = source_of(&bench, "pointed_inside", |_| {});
    for (name, to) in [
        ("to_repo", pointed.join(".git")),
        ("to_nothing", pointed.join("none")),
    ] {
        let around = source_of(&bench, &format!("around_{name}"), |outer| {
            write(&outer.join(".gitignore"), b"outer_rule\n");
            write(&outer.join("in/outer_rule"), b"x\n");
            write(&outer.join("in/kept"), b"x\n");
            symlink(&to, outer.join("in/.git")).expect("symlink");
        });
        let copy = bench.copy_of(&around).await;
        assert!(copy.contains_key(b"in/kept".as_slice()), "{name}");
        assert!(!copy.contains_key(b"in/outer_rule".as_slice()), "{name}");
    }
}

// ---- I-5 ----

/// The most memory of the daemon, in KiB, seen while `until` waited.
async fn peak_until<T>(
    bench: &mut Bench,
    what: &str,
    mut until: impl FnMut(&Path) -> Option<T>,
) -> (T, u64) {
    let pid = bench
        .node
        .run
        .as_ref()
        .and_then(|r| r.pid())
        .expect("a daemon");
    let mut peak = 0;
    let found = bench
        .node
        .until(what, Duration::from_secs(180), |data| {
            let out = Command::new("ps")
                .args(["-o", "rss=", "-p", &pid.to_string()])
                .output()
                .expect("ps");
            let now: u64 = String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse()
                .unwrap_or(0);
            peak = peak.max(now);
            until(data)
        })
        .await;
    assert!(peak > 0, "`ps` gave no memory");
    (found, peak)
}

fn closed_line(data: &Path, d: &Dispatch) -> Option<Ended> {
    let closed = commands_log(data)
        .iter()
        .any(|l| l["state"] == "closed" && l["commandId"] == d.command_id.as_str());
    closed.then(|| Ended::read(data, &d.execution))
}

/// `folders` folders of `each` names, and with `rules` a `.gitignore` of 10,000 slow lines in each.
fn slow_source(bench: &Bench, name: &str, folders: usize, each: usize, rules: bool) -> PathBuf {
    // 12 groups of stars that the names of `a` almost match.
    let text = format!("{}*b\n", "*a".repeat(11)).repeat(10_000);
    source_of(bench, name, |at| {
        for n in 0..folders {
            let folder = at.join(format!("f{n:02}"));
            std::fs::create_dir(&folder).expect("mkdir");
            for k in 0..each {
                write(&folder.join(format!("{}{k:05}", "a".repeat(200))), b"");
            }
            if rules {
                write(&folder.join(".gitignore"), text.as_bytes());
            }
        }
    })
}

/// The memory of one copy of `source`, which completes.
async fn peak_of_a_copy(source: &Path) -> u64 {
    // A daemon of its own: what an earlier attempt freed is not given back.
    let mut bench = Bench::new(false, &[]).await;
    let d = bench.command(source);
    bench.node.dispatch(&d);
    let (ended, peak) = peak_until(&mut bench, "the line `closed`", |data| {
        closed_line(data, &d)
    })
    .await;
    assert_eq!(ended.failure(), None, "{source:?}: {}", bench.log_end());
    peak
}

#[tokio::test]
async fn t10i05_slow_rules_stay_within_time_and_memory_and_a_stop_ends_them() {
    let mut bench = Bench::new(false, &[]).await;
    let slow = slow_source(&bench, "slow", 1, 10_000, true);
    let without = slow_source(&bench, "without", 1, 10_000, false);
    let total = slow_source(&bench, "total", 10, 10, true);
    let total_without = slow_source(&bench, "total_without", 10, 10, false);
    let plain = source_of(&bench, "plain", |_| {});

    // The limits in total: 100,000 lines of rules, few names. The copy completes.
    for (with, bare) in [(&total, &total_without)] {
        let (more, less) = (peak_of_a_copy(with).await, peak_of_a_copy(bare).await);
        fact(format_args!(
            "rules at the total limit: {more} KiB, without rules {less} KiB"
        ));
        assert!(more <= less + 64 * 1024, "{more} KiB against {less} KiB");
    }

    // One file at its limits against 10,000 long names: more than 60 s of matching. A second
    // attempt runs meanwhile.
    let bare = peak_of_a_copy(&without).await;
    let d = bench.command(&slow);
    let begun = Instant::now();
    bench.node.dispatch(&d);
    let workspace = bench.node.workspace(&d).join("repo");
    bench
        .node
        .until("the copy of the slow source", SOON, |_| {
            workspace.is_dir().then_some(())
        })
        .await;
    bench.completes(&plain, "a second attempt meanwhile").await;
    assert!(
        closed_line(&bench.node.data(), &d).is_none(),
        "the slow attempt ended before the second one: it was not slow"
    );
    let (ended, peak) = peak_until(&mut bench, "the line `closed`", |data| {
        closed_line(data, &d)
    })
    .await;
    let took = begun.elapsed();
    fact(format_args!(
        "slow rules: ended after {took:?}; {peak} KiB, without rules {bare} KiB"
    ));
    assert_eq!(
        ended.failure(),
        Some(("worker.spawn_failed", "workspace", false)),
        "{}",
        bench.log_end()
    );
    // 60 s of rules; the rest is the copy and a slow machine.
    assert!(
        took >= Duration::from_secs(55),
        "ended before the 60 s of rules: {took:?}"
    );
    assert!(took <= Duration::from_secs(150), "{took:?}");
    assert!(peak <= bare + 64 * 1024, "{peak} KiB against {bare} KiB");
    bench.completes(&plain, "the next execution").await;

    // A stop while the rules are matched.
    let d = bench.command(&slow);
    bench.node.dispatch(&d);
    let workspace = bench.node.workspace(&d).join("repo");
    bench
        .node
        .until("the copy of the slow source", SOON, |_| {
            workspace.is_dir().then_some(())
        })
        .await;
    let pid = bench
        .node
        .run
        .as_ref()
        .and_then(|r| r.pid())
        .expect("a daemon");
    // Processor time of the daemon, in whole seconds: matching has begun when it has grown by 3.
    let used = || {
        let out = Command::new("ps")
            .args(["-o", "time=", "-p", &pid.to_string()])
            .output()
            .expect("ps");
        let text = String::from_utf8_lossy(&out.stdout)
            .trim()
            .replace('-', ":");
        let whole = text.split('.').next().unwrap_or_default();
        whole.split(':').fold(0u64, |all, part| {
            all * 60 + part.parse::<u64>().unwrap_or(0)
        })
    };
    let at_start = used();
    bench
        .node
        .until("three seconds of processor time", SOON, |_| {
            (used() >= at_start + 3).then_some(())
        })
        .await;
    assert!(
        closed_line(&bench.node.data(), &d).is_none(),
        "it ended before the stop"
    );
    let out = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .output()
        .expect("kill");
    assert!(out.status.success(), "{out:?}");
    let asked = Instant::now();
    bench.node.gone().await;
    let stopped = asked.elapsed();
    fact(format_args!(
        "a stop during the matching ended the daemon after {stopped:?}"
    ));
    assert!(stopped <= Duration::from_secs(2), "{stopped:?}");
}

// ---- I-7 ----

#[tokio::test]
async fn t10i07_the_rules_above_the_source_and_their_order_hold() {
    let mut bench = Bench::new(true, &[]).await;
    let home = bench.home();

    // Source two folders below the top of its repository. Of the top, `.git/config` is read for
    // the words that are not followed.
    let outer = bench.folder("outer");
    let top = outer.join("top");
    git_repo(&home, &top);
    // Never opened: nothing above the repository counts, and a FIFO would end the attempt.
    mkfifo(&outer.join(".gitignore"));
    write(&top.join(".gitignore"), b"from_top\n/mid/src/anchored\n");
    write(&top.join(".git/info/exclude"), b"from_exclude\n");
    write(&top.join("mid/.gitignore"), b"from_mid\n");
    // An empty `.git` on the way is passed.
    std::fs::create_dir(top.join("mid/.git")).expect("mkdir");
    let source = top.join("mid/src");
    for name in [
        "from_top",
        "from_mid",
        "from_exclude",
        "from_src",
        "anchored",
        "deeper/anchored",
        "kept",
    ] {
        write(&source.join(name), b"x\n");
    }
    write(&source.join(".gitignore"), b"from_src\n");
    append(&top.join(".git/config"), b"[include]\n\tpath = nowhere\n");
    let before = bench.log().len();
    let copy = bench.copy_of(&source).await;
    let said = bench.log()[before..].to_lowercase();
    let about_include = said.lines().filter(|l| l.contains("include")).count();
    assert_eq!(about_include, 1, "{said}");
    assert_eq!(
        differences(&home, &source, &copy, &[]),
        Vec::<String>::new()
    );
    let want: [&[u8]; 4] = [b".gitignore", b"deeper", b"deeper/anchored", b"kept"];
    assert_eq!(copy.keys().map(Vec::as_slice).collect::<Vec<_>>(), want);

    // The bare test opens nothing: an unreadable `HEAD` in an ordinary folder on the way does no
    // harm. In a `.git` folder on the way it ends the attempt.
    let unreadable = |path: &Path| {
        let _ = std::fs::remove_file(path);
        write(path, b"ref: refs/heads/main\n");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        std::fs::read(path).is_err()
    };
    if unreadable(&top.join("mid/HEAD")) {
        bench.copy_of(&source).await;
        std::fs::remove_file(top.join("mid/HEAD")).expect("remove");
        // With `objects` and `refs` it is a repository, so only the `HEAD` is at fault.
        bare_minimum(&top.join("mid"));
        // Control: the same repository with a `HEAD` that can be read.
        bench.copy_of(&source).await;
        unreadable(&top.join("mid/.git/HEAD"));
        bench
            .refused(&source, "an unreadable .git/HEAD on the way")
            .await;
        std::fs::remove_dir_all(top.join("mid/.git")).expect("remove");
        std::fs::create_dir(top.join("mid/.git")).expect("mkdir");
    } else {
        fact(format_args!(
            "NOT RUN: an unreadable HEAD, this user reads every file"
        ));
    }

    // The source, or a folder on the way, is ignored itself.
    for line in ["mid/\n", "src\n"] {
        write(&top.join(".gitignore"), line.as_bytes());
        let said = bench.refused(&source, line).await;
        assert!(
            said.contains("the source lies in a folder that git ignores"),
            "{line:?}: {said}"
        );
    }

    // No repository up to the root: nothing above counts. Outside this checkout.
    let apart = Apart::new("i7");
    write(&apart.0.join(".gitignore"), b"kept\nplain\n");
    write(&apart.0.join("plain/.gitignore"), b"gone\n");
    write(&apart.0.join("plain/kept"), b"x\n");
    write(&apart.0.join("plain/gone"), b"x\n");
    let copy = bench.copy_of(&apart.0.join("plain")).await;
    let want: [&[u8]; 2] = [b".gitignore", b"kept"];
    assert_eq!(copy.keys().map(Vec::as_slice).collect::<Vec<_>>(), want);

    // The order: the user's file, `info/exclude`, the top and a nested `.gitignore`, each with no
    // line, "ignored" or "negated" for one file. The nearest that has a line decides.
    let source = bench.folder("order");
    git_repo(&home, &source);
    let mut levels = [const { String::new() }; 4];
    let mut kept = BTreeSet::new();
    for case in 0..81u32 {
        let file = format!("f{case:02}");
        let mut decided = None;
        for (level, text) in levels.iter_mut().enumerate() {
            let says = case / 3u32.pow(u32::try_from(level).expect("small")) % 3;
            match says {
                1 => text.push_str(&format!("{file}\n")),
                2 => text.push_str(&format!("!{file}\n")),
                _ => continue,
            }
            decided = Some(says);
        }
        write(&source.join("sub").join(&file), b"x\n");
        if decided != Some(1) {
            kept.insert(format!("sub/{file}").into_bytes());
        }
    }
    write(&home.join(".config/git/ignore"), levels[0].as_bytes());
    write(&source.join(".git/info/exclude"), levels[1].as_bytes());
    write(&source.join(".gitignore"), levels[2].as_bytes());
    write(&source.join("sub/.gitignore"), levels[3].as_bytes());
    let copy = bench.copy_of(&source).await;
    assert_eq!(
        differences(&home, &source, &copy, &[]),
        Vec::<String>::new()
    );
    let mut got = files(&copy);
    got.retain(|p| !p.ends_with(b".gitignore"));
    assert_eq!(got, kept, "the order of rule 1");
    std::fs::remove_file(home.join(".config/git/ignore")).expect("remove");

    // A nested repository: its own `info/exclude` holds in it, and an outer rule holds in it
    // although an inner one negates it (rule 2; git does not know the outer rules there).
    let source = bench.folder("nested");
    git_repo(&home, &source);
    write(&source.join(".gitignore"), b"outer_rule\n");
    let inner = source.join("inner");
    git_repo(&home, &inner);
    write(&inner.join(".gitignore"), b"!outer_rule\n");
    write(&inner.join(".git/info/exclude"), b"inner_exclude\n");
    for name in ["outer_rule", "inner_exclude", "kept"] {
        write(&inner.join(name), b"x\n");
    }
    write(&source.join("inner_exclude"), b"x\n");
    let copy = bench.copy_of(&source).await;
    let want: [&[u8]; 5] = [
        b".gitignore",
        b"inner",
        b"inner/.gitignore",
        b"inner/kept",
        b"inner_exclude",
    ];
    assert_eq!(copy.keys().map(Vec::as_slice).collect::<Vec<_>>(), want);
}

// ---- I-9 ----

/// Every entry below `top`, also below `.git`, with the bytes of each file.
fn everything(top: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all = tree(top);
    all.sort();
    all.into_iter()
        .map(|path| {
            let inside = path
                .strip_prefix(top)
                .unwrap_or(&path)
                .display()
                .to_string();
            let meta = std::fs::symlink_metadata(&path).expect("an entry");
            let bytes = if meta.is_file() {
                std::fs::read(&path).expect("a file")
            } else {
                Vec::new()
            };
            (inside, bytes)
        })
        .collect()
}

fn holds(all: &[u8], token: &str) -> bool {
    all.windows(token.len()).any(|w| w == token.as_bytes())
}

/// No token below `top`: as bytes, in the objects of each repository as git unpacks them, and in
/// what `git reflog` shows. `repos`: the folders that have a `.git` there.
fn no_token(home: &Path, top: &Path, repos: &[&str], tokens: &[String]) {
    for (path, bytes) in everything(top) {
        for token in tokens {
            assert!(!holds(&bytes, token), "a token in {path}");
        }
    }
    for repo in repos {
        let at = top.join(repo);
        for args in [
            &["cat-file", "--batch-all-objects", "--batch"][..],
            &["reflog", "show", "--all"],
        ] {
            let out = git_output(home, &at, args, None);
            for token in tokens {
                assert!(
                    !holds(&out.stdout, token),
                    "a token in `git {args:?}` of {repo:?}"
                );
            }
        }
    }
}

/// Everything below each `.git` of the copy is on the list of section 5.
fn only_the_list(git_dir: &Path) {
    for entry in std::fs::read_dir(git_dir).expect("a .git") {
        let name = entry.expect("an entry").file_name();
        let name = name.to_str().expect("UTF-8");
        let listed = [
            "HEAD",
            "index",
            "packed-refs",
            "shallow",
            "objects",
            "refs",
            "config",
        ];
        if name == "modules" {
            for below in tree(&git_dir.join(name)) {
                // Folders on the way to a repository; each repository is on the list itself.
                if below.join("HEAD").is_file() && below.join("objects").is_dir() {
                    only_the_list(&below);
                }
            }
            continue;
        }
        assert!(
            listed.contains(&name) || name.starts_with("sharedindex."),
            "{} is not on the list: {name}",
            git_dir.display()
        );
    }
    assert!(
        !git_dir.join("objects/info").exists(),
        "{}: objects/info",
        git_dir.display()
    );
}

/// The places where a token of a repository can lie (section 5).
fn plant(home: &Path, repo: &Path, tokens: &mut Vec<String>) {
    let mut token = |place: &str| {
        let token = format!("fake-token-{place}-{}", id());
        tokens.push(token.clone());
        token
    };
    let url = format!("https://user:{}@example.invalid/r.git", token("url"));
    git(home, repo, &["config", "remote.origin.url", &url]);
    let header = format!("AUTHORIZATION: bearer {}", token("header"));
    git(home, repo, &["config", "http.extraHeader", &header]);
    let message = format!("pull https://user:{}@example.invalid/r", token("log"));
    git(
        home,
        repo,
        &["update-ref", "-m", &message, "refs/heads/pulled", "HEAD"],
    );
    git(home, repo, &["config", "extensions.worktreeConfig", "true"]);
    let command = token("worktree");
    git(
        home,
        repo,
        &["config", "--worktree", "core.sshCommand", &command],
    );
    let dir = repo.join(".git");
    // A submodule has a file as `.git`.
    let dir = match std::fs::read_to_string(&dir) {
        Ok(text) => repo.join(text.trim().trim_start_matches("gitdir: ")),
        Err(_) => dir,
    };
    for (file, place) in [
        ("worktrees/w/config.worktree", "other-worktree"),
        ("hooks/pre-push", "hook"),
        ("info/attributes", "info"),
        ("objects/info/http-alternates", "alternates"),
        ("FETCH_HEAD", "fetch"),
        ("description", "description"),
    ] {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().expect("in .git")).expect("mkdir");
        append(&path, token(place).as_bytes());
    }
}

fn a_commit(home: &Path, repo: &Path) {
    write(&repo.join("f.txt"), b"one\n");
    git(home, repo, &["add", "f.txt"]);
    git(home, repo, &["commit", "-q", "-m", "one"]);
}

/// One execution of `source`; a copy of the folder of the attempt, outside any repository.
async fn kept_copy(bench: &mut Bench, source: &Path) -> Apart {
    let kept = Apart::new("i9");
    bench
        .looked_at(source, |attempt| {
            let out = Command::new("cp")
                .arg("-a")
                .arg(attempt.join("."))
                .arg(&kept.0)
                .output()
                .expect("cp");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "cp: {err}");
        })
        .await;
    kept
}

/// `status` and `commit` work in the copy.
fn works(home: &Path, repo: &Path) {
    git(home, repo, &["status", "--porcelain"]);
    git(
        home,
        repo,
        &["commit", "-q", "--allow-empty", "-m", "in the copy"],
    );
}

#[tokio::test]
async fn t10i09_no_setting_remote_or_log_of_git_reaches_the_copy() {
    let mut bench = Bench::new(true, &[]).await;
    let home = bench.home();
    let (major, minor, version) = git_version(&home);
    assert!(
        (major, minor) >= (2, 45),
        "NOT RUN: reftable needs git 2.45, this is {version}"
    );
    let other = bench.folder("other");

    // Outer, nested, submodule and a SHA-256 repository.
    let lib = bench.folder("lib");
    git_repo(&home, &lib);
    a_commit(&home, &lib);
    let source = bench.folder("source");
    git_repo(&home, &source);
    a_commit(&home, &source);
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q"];
    git(
        &home,
        &source,
        &[&add[..], &[lib.to_str().expect("UTF-8"), "sub"]].concat(),
    );
    git(&home, &source, &["commit", "-q", "-m", "sub"]);
    let nested = source.join("nested");
    git_repo(&home, &nested);
    a_commit(&home, &nested);
    let sha = source.join("sha");
    std::fs::create_dir(&sha).expect("mkdir");
    git(
        &home,
        &sha,
        &["init", "-q", "-b", "main", "--object-format=sha256"],
    );
    a_commit(&home, &sha);
    let mut tokens = Vec::new();
    for repo in [&source, &nested, &source.join("sub"), &sha] {
        plant(&home, repo, &mut tokens);
    }
    // Control: the same search finds them in the source.
    let in_source = everything(&source);
    for token in &tokens {
        assert!(
            in_source.iter().any(|(_, bytes)| holds(bytes, token)),
            "control: {token}"
        );
    }
    drop(in_source);

    let kept = kept_copy(&mut bench, &source).await;
    let copy = kept.0.join("repo");
    no_token(&other, &kept.0, &[], &tokens);
    no_token(&other, &copy, &["", "nested", "sub", "sha"], &tokens);
    for git_dir in [".git", "nested/.git", "sha/.git"] {
        only_the_list(&copy.join(git_dir));
    }
    for repo in ["", "nested", "sub", "sha"] {
        works(&other, &copy.join(repo));
    }
    // The `.bare` layout: a folder with `HEAD`, `objects` and `refs` gets the closed list like
    // `.git`, whatever its name. A second one, deeper and under another name.
    let source = bench.folder("layout");
    let bare_repos = [".bare", "deep/mirror"];
    let mut tokens = Vec::new();
    for at in bare_repos {
        let from = lib.to_str().expect("UTF-8");
        let clone = ["clone", "-q", "--bare", "--no-hardlinks", from, at];
        git(&home, &source, &clone);
        let repo = source.join(at);
        let url = format!("fake-token-bare-url-{}", id());
        let header = format!("fake-token-bare-header-{}", id());
        let log = format!("fake-token-bare-log-{}", id());
        let value = format!("https://user:{url}@example.invalid/r.git");
        git(&home, &repo, &["config", "remote.origin.url", &value]);
        let value = format!("AUTHORIZATION: bearer {header}");
        git(&home, &repo, &["config", "http.extraHeader", &value]);
        git(&home, &repo, &["config", "core.logAllRefUpdates", "true"]);
        let message = format!("pull https://user:{log}@example.invalid/r");
        let update = ["update-ref", "-m", &message, "refs/heads/pulled", "HEAD"];
        git(&home, &repo, &update);
        // Control: the same search finds each in the source, in `config` or in `logs`.
        for (place, token) in [("config", &url), ("config", &header), ("logs", &log)] {
            let path = repo.join(place);
            let found = match path.is_dir() {
                true => everything(&path).iter().any(|(_, b)| holds(b, token)),
                false => holds(&std::fs::read(&path).expect("config"), token),
            };
            assert!(found, "control: no token in {at}/{place}");
        }
        let worktree = format!("fake-token-bare-worktree-{}", id());
        git(
            &home,
            &repo,
            &["config", "extensions.worktreeConfig", "true"],
        );
        let set = ["config", "--worktree", "core.sshCommand", &worktree];
        git(&home, &repo, &set);
        let text = std::fs::read(repo.join("config.worktree")).expect("config.worktree");
        assert!(holds(&text, &worktree), "control: {at}/config.worktree");
        tokens.extend([url, header, log, worktree]);
    }
    write(&source.join(".git"), b"gitdir: ./.bare\n");
    let kept = kept_copy(&mut bench, &source).await;
    let copy = kept.0.join("repo");
    no_token(&other, &kept.0, &[], &tokens);
    no_token(&other, &copy, &bare_repos, &tokens);
    for at in bare_repos {
        only_the_list(&copy.join(at));
    }
    // `git log` works: at the top through the `.git` file, and in the other one.
    for at in ["", ".bare", "deep/mirror"] {
        let log = git(&other, &copy.join(at), &["log", "--oneline"]);
        assert!(!log.is_empty(), "git log in {at:?}");
    }
    let status = git_output(&other, &copy.join(".bare"), &["status"], None);
    assert!(!status.status.success(), "git status in .bare works");

    // A bare folder that is none for git: only what the daemon writes.
    let source = bench.folder("odd_bare");
    bare_minimum(&source);
    let odd = ["head_link", "no_ref", "wrong_kind"];
    let mut tokens = Vec::new();
    for at in odd {
        let repo = source.join(at);
        git(&home, &source, &["init", "-q", "--bare", "-b", "main", at]);
        let token = format!("fake-token-odd-{at}-{}", id());
        let value = format!("https://user:{token}@example.invalid/r.git");
        git(&home, &repo, &["config", "remote.origin.url", &value]);
        write(&repo.join("logs/HEAD"), token.as_bytes());
        tokens.push(token);
        match at {
            "head_link" => {
                std::fs::rename(repo.join("HEAD"), repo.join("real")).expect("rename");
                symlink("real", repo.join("HEAD")).expect("symlink");
            }
            "no_ref" => write(&repo.join("HEAD"), b"not a ref\n"),
            _ => {
                std::fs::remove_dir_all(repo.join("refs")).expect("remove");
                write(&repo.join("refs"), b"x\n");
            }
        }
    }
    let kept = kept_copy(&mut bench, &source).await;
    let copy = kept.0.join("repo");
    no_token(&other, &kept.0, &[], &tokens);
    for at in odd {
        let inside: Vec<String> = everything(&copy.join(at))
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        assert_eq!(inside, ["HEAD", "config", "objects", "refs"], "{at}");
    }

    // A repository that we cannot carry: `reftable`, at the top and nested.
    for below in ["", "nested"] {
        let source = bench.folder(&format!("reftable{below}"));
        if !below.is_empty() {
            git_repo(&home, &source);
            a_commit(&home, &source);
        }
        let table = source.join(below);
        std::fs::create_dir_all(&table).expect("mkdir");
        git(
            &home,
            &table,
            &["init", "-q", "-b", "main", "--ref-format=reftable"],
        );
        a_commit(&home, &table);
        let token = format!("fake-token-reftable-{}", id());
        let message = format!("pull https://user:{token}@example.invalid/r");
        git(
            &home,
            &table,
            &["update-ref", "-m", &message, "refs/heads/pulled", "HEAD"],
        );
        // Control: the token is there, compressed, so git has to read it.
        let seen = git(&home, &table, &["reflog", "show", "--all"]);
        assert!(
            holds(&seen, &token),
            "control: the token is not in the reflog"
        );

        let kept = kept_copy(&mut bench, &source).await;
        let copy = kept.0.join("repo");
        let tokens = [token];
        no_token(&other, &kept.0, &[], &tokens);
        let dir = copy.join(below).join(".git");
        let inside: Vec<String> = everything(&dir).into_iter().map(|(path, _)| path).collect();
        assert_eq!(
            inside,
            ["HEAD", "config", "objects", "refs"],
            "only what the daemon wrote"
        );
        let head = std::fs::read_to_string(dir.join("HEAD")).expect("HEAD");
        assert_eq!(head, "ref: refs/heads/.invalid\n");
        assert!(
            copy.join(below).join("f.txt").is_file(),
            "the working files are copied"
        );
        let outer_state = || {
            let read = |name| std::fs::read(copy.join(".git").join(name)).expect("the outer .git");
            (!below.is_empty()).then(|| (read("index"), read("HEAD")))
        };
        let before = outer_state();
        for args in [
            &["status"][..],
            &["log"],
            &["commit", "-q", "--allow-empty", "-m", "x"],
        ] {
            let out = git_output(&other, &copy.join(below), args, None);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success(), "git {args:?} works: {err}");
            assert!(err.contains("notcopiedbywbdaemon"), "git {args:?}: {err}");
        }
        assert_eq!(outer_state(), before, "the outer repository changed");
    }
}

// ---- WB-012 part E: what the daemon says about the entries that it left out ----

/// What git itself says it ignores in `source`: the paths, an ignored folder as one.
fn ignored_by_git(home: &Path, source: &Path) -> BTreeSet<Vec<u8>> {
    let args = [
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
    ];
    split0(&git(home, source, &[&args[..], &["--directory"]].concat()))
}

/// The entries that are left out are not in the copy of this attempt.
fn not_in_the_copy(attempt: &Path, left_out: &BTreeSet<Vec<u8>>) {
    for path in left_out {
        let at = attempt.join("repo").join(OsStr::from_bytes(path));
        assert!(
            at.symlink_metadata().is_err(),
            "left out, and in the copy: {}",
            path.escape_ascii()
        );
    }
}

/// 12E-12: the `WORKER_STARTED` that the daemon wrote holds the number of entries that the copy left
/// out, an ignored folder as one. Per case: nothing ignored (0 is a report), files at several
/// depths, a folder with a nested folder, both. N is written here, and git is asked too, so that
/// the number is not tuned to the daemon. The event is read from the spool of the daemon.
#[tokio::test]
async fn t12e12_the_started_event_holds_the_number_of_entries_that_the_copy_left_out() {
    let mut bench = Bench::new(true, &[]).await;
    let home = bench.home();
    let build = ["build/a", "build/b", "build/deep/c", "build/deep/deeper/d"];
    let logs = ["x.log", "src/y.log", "src/deep/z.log"];
    // A folder whose files are all ignored is no ignored folder to git: each has a file that stays.
    let kept = ["a.txt", "src/b.txt", "src/deep/c.txt"];
    let cases: [(&str, &str, Vec<&str>, usize); 5] = [
        ("nothing", "*.log\nbuild/\n", vec!["a.txt", "src/b.txt"], 0),
        ("files", "*.log\n", [&kept[..], &logs].concat(), 3),
        ("folder", "build/\n", [&kept[..], &build].concat(), 1),
        (
            "both",
            "*.log\nbuild/\n",
            [&kept[..], &logs[..2], &build].concat(),
            3,
        ),
        // A file that a negation brings back is in the copy and is not counted.
        (
            "negated",
            "*.log\n!keep.log\n",
            vec!["a.txt", "keep.log", "x.log"],
            1,
        ),
    ];
    for (name, rules, files, want) in cases {
        let source = bench.folder(name);
        git_repo(&home, &source);
        write(&source.join(".gitignore"), rules.as_bytes());
        for file in &files {
            write(&source.join(file), format!("{name} {file}\n").as_bytes());
        }
        let left_out = ignored_by_git(&home, &source);
        assert_eq!(left_out.len(), want, "{name}: git says {left_out:?}");
        let ended = bench
            .looked_at(&source, |attempt| not_in_the_copy(attempt, &left_out))
            .await;
        let started = ended.started.expect("WORKER_STARTED");
        assert_eq!(started.ignored_entries, Some(want as u64), "{name}");
    }
}

/// 12E-13, the part that the daemon can show: a file that the copy leaves out, whose name looks
/// like a key and whose content holds a mark, leaves neither the name nor the mark in the raw spool
/// or in the log of the node. The audit record is not read here: the daemon sends no name, so a test
/// of it would prove nothing; 12E-13 stays partial until 11C-16.
///
/// Three entries: a name that a pattern ignores, a name that `.gitignore` holds word for word, and
/// a folder with a key in it. Controls, so that a search that is broken cannot pass: the same search
/// finds the mark in the source and the name in a listing of it, and finds the id of this very
/// execution (which the daemon writes everywhere) in the spool and in the log; and a mark that is
/// put into a copy of the spool and into a copy of the log is found there.
#[tokio::test]
async fn t12e13_no_name_or_mark_of_a_left_out_key_is_in_the_spool_or_the_log() {
    let mut bench = Bench::new(true, &[]).await;
    let home = bench.home();
    let source = bench.folder("e13");
    git_repo(&home, &source);
    let by_pattern = format!("id_rsa-{}.pem", random12());
    let by_name = format!("deploy-key-{}", random12());
    let folder = format!("keys-{}", random12());
    let inner = format!("key-{}", random12());
    let key_in_folder = format!("{folder}/{inner}");
    write(
        &source.join(".gitignore"),
        format!("*.pem\n{by_name}\n{folder}/\n").as_bytes(),
    );
    let seeds = Seeds::new();
    let marks: Vec<(String, String)> = [&by_pattern, &by_name, &key_in_folder]
        .map(|file| (file.clone(), format!("MARK-{}", random12())))
        .to_vec();
    for (file, mark) in &marks {
        write(&source.join(file), format!("{mark}\n").as_bytes());
        seeds.add(&format!("the mark of {}", &file[..6]), mark);
    }
    seeds.add("the name of the key that a pattern ignores", &by_pattern);
    seeds.add("the name of the key that .gitignore holds", &by_name);
    seeds.add("the name of the folder with a key", &folder);
    seeds.add("the base name of the key in the folder", &inner);
    write(&source.join("a.txt"), b"kept\n");
    let left_out = ignored_by_git(&home, &source);
    assert_eq!(left_out.len(), 3, "git says {left_out:?}");

    // Control 1: the search finds the marks in the source, and a name in a listing of it.
    let in_source = scan_dir(&source.join(&folder), &seeds).expect("the source");
    assert_eq!(in_source.len(), 1, "{in_source:?}");
    let listing = ignored_by_git(&home, &source);
    let listing: Vec<u8> = listing.into_iter().flatten().collect();
    assert!(!scan_bytes("a listing", &listing, &seeds).is_empty());
    for (file, _) in &marks {
        let bytes = std::fs::read(source.join(file)).expect("the key");
        assert!(!scan_bytes(file, &bytes, &seeds).is_empty(), "{file}");
    }

    let ended = bench
        .looked_at(&source, |attempt| not_in_the_copy(attempt, &left_out))
        .await;
    assert_eq!(
        ended
            .started
            .as_ref()
            .expect("WORKER_STARTED")
            .ignored_entries,
        Some(3)
    );

    let data = bench.node.data();
    let log_file = bench
        .node
        .run
        .as_ref()
        .expect("a daemon")
        .log_path()
        .to_owned();
    let log = std::fs::read(log_file).expect("the log");
    let spool = data.join("spool");
    assert!(!bench.node.d.spool_files().is_empty(), "no spool");
    assert!(!log.is_empty(), "no log");
    let found = scan_dir(&spool, &seeds).expect("the spool");
    assert_eq!(found, [], "the spool");
    let found = scan_bytes("the log", &log, &seeds);
    assert_eq!(found, [], "the log");

    // Control 2: the id of this execution is in both.
    let execution = Seeds::new();
    execution.add("the id of the execution", &ended_id(&ended));
    assert!(!scan_dir(&spool, &execution).expect("the spool").is_empty());
    assert!(!scan_bytes("the log", &log, &execution).is_empty());

    // Control 3: what is put into a copy of the spool and of the log is found there.
    let planted = Apart::new("e13");
    let copy = planted.0.join("spool");
    let out = Command::new("cp")
        .arg("-a")
        .arg(&spool)
        .arg(&copy)
        .output()
        .expect("cp");
    assert!(out.status.success(), "cp");
    let (segment, _) = bench
        .node
        .d
        .spool_files()
        .into_iter()
        .find(|(name, _)| name.ends_with(".seg"))
        .expect("a segment");
    let every: Vec<u8> = marks
        .iter()
        .flat_map(|(file, mark)| format!("\n{file} {mark}\n").into_bytes())
        .chain(format!("\n{folder}\n").into_bytes())
        .collect();
    append(&copy.join(segment), &every);
    let in_spool = scan_dir(&copy, &seeds).expect("the copy");
    let in_log = scan_bytes("the log", &[&log[..], &every].concat(), &seeds);
    for found in [in_spool, in_log] {
        let labels: BTreeSet<_> = found.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels.len(), 7, "{found:?}");
    }
}

/// 12 random hex digits of an id. The seeds of the search are shorter than 24 bytes, so that no
/// seed is also searched by its first 16 bytes: those are the same for two ids made in one moment,
/// and they are at the start of every id that the daemon writes.
fn random12() -> String {
    id().replace('-', "")[20..].to_owned()
}

fn ended_id(ended: &Ended) -> String {
    let event = ended.daemon.first().expect("an event of the daemon");
    event.execution_id.clone().expect("an execution id")
}

//! Static serving of the web build (docs/specs/WB-005-tasks.md 2.3, ADR-0024).
//!
//! `WebRoot::load` reads `index.html` and `assets/*` into memory once, at start. After that the
//! router fallback answers from memory: no file path is ever built from a request, so there is no
//! path traversal surface and no disk read per request. The surface is outside the route table (C5):
//! it is the router fallback only.

use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, header};
use axum::response::{IntoResponse, Response};

use crate::api::error::ApiError;
use crate::api::state::AppState;

/// Byte-equal to `docs/p0/08` section 11 (a unit test compares it with the document).
const CSP: &str = "default-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'";
const CACHE_HASHED: &str = "public, max-age=31536000, immutable";
const CACHE_NONE: &str = "no-cache";
const HTML: &str = "text/html; charset=utf-8";

/// Hard limits of the load (2.3): `index.html`, the sum of the assets, the number of assets.
const INDEX_MAX_BYTES: u64 = 1 << 20;
const ASSETS_MAX_BYTES: u64 = 64 << 20;
const ASSETS_MAX_FILES: usize = 2000;
const NAME_MAX_CHARS: usize = 200;

/// One file of the build, held in memory.
#[cfg_attr(test, derive(Debug))]
pub struct Asset {
    body: Bytes,
    content_type: &'static str,
    immutable: bool,
}

/// The build: `index.html` and the flat `assets/` directory.
#[cfg_attr(test, derive(Debug))]
pub struct WebRoot {
    index: Asset,
    assets: BTreeMap<String, Asset>,
}

/// Content type by extension (lower case). `None`: the extension is not served (`map` included).
fn content_type(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => return None,
    })
}

/// `^[A-Za-z0-9][A-Za-z0-9_.-]{0,199}$` and no `..`.
fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= NAME_MAX_CHARS
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
        && !name.contains("..")
}

fn is_hash_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// The hashed-name rule of 2.3 (Vite 8 writes `<name>-<8 chars of [A-Za-z0-9_-]>.<ext>`, and the
/// hash may hold `-` or `_`). Split at the first `.`; the extension is non-empty and `[A-Za-z0-9.]`;
/// the stem has at least 10 characters, its last 8 are hash characters and the one before them is `-`.
/// Known ceiling: an unhashed `my-long-filename.js` matches and would get `immutable`.
fn is_hashed(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else {
        return false;
    };
    if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') {
        return false;
    }
    let s = stem.as_bytes();
    s.len() >= 10 && s[s.len() - 9] == b'-' && s[s.len() - 8..].iter().copied().all(is_hash_byte)
}

/// Steps 3 and 4 of the decision on the raw path: `/api` and `/api/...` are the API's.
fn is_api_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

/// The asset name of `/assets/<name>` from the raw path (never decoded), when it has the allowed
/// shape. `%2e%2e`, `..%2f` and `/` inside the name never match.
fn asset_name(path: &str) -> Option<&str> {
    path.strip_prefix("/assets/").filter(|n| valid_name(n))
}

fn refuse(why: &str) -> String {
    format!("WB_WEB_DIR: {why}")
}

impl WebRoot {
    /// Reads `index.html` and `assets/*` once. Every refusal text starts with `WB_WEB_DIR: ` and
    /// holds a fixed reason (a file name at most), never an OS error or the directory path.
    /// Symlinks are never followed inside the build (`symlink_metadata`).
    pub fn load(dir: &Path) -> Result<WebRoot, String> {
        // The directory itself is the operator's choice: a link to it is fine (`/var` on macOS).
        if !fs::metadata(dir).is_ok_and(|m| m.is_dir()) {
            return Err(refuse("the directory does not exist"));
        }
        let index_path = dir.join("index.html");
        let meta = fs::symlink_metadata(&index_path)
            .ok()
            .filter(|m| m.is_file())
            .ok_or_else(|| refuse("index.html is missing or is not a regular file"))?;
        if meta.len() > INDEX_MAX_BYTES {
            return Err(refuse("index.html is over 1 MiB"));
        }
        let index = read_checked(&index_path, &meta, INDEX_MAX_BYTES).map_err(|f| match f {
            ReadFailure::Over => refuse("index.html is over 1 MiB"),
            ReadFailure::Changed => refuse("index.html changed while it was read"),
            ReadFailure::HardLinked => refuse("index.html has more than one hard link"),
            ReadFailure::Unreadable => refuse("index.html cannot be read"),
        })?;

        let mut assets = BTreeMap::new();
        let mut budget = ASSETS_MAX_BYTES;
        for (name, ext, path, meta) in list_assets(&dir.join("assets"))? {
            let body = read_checked(&path, &meta, budget).map_err(|f| match f {
                ReadFailure::Over => refuse("assets together are over 64 MiB"),
                ReadFailure::Changed => refuse(&format!("asset {name} changed while it was read")),
                ReadFailure::HardLinked => {
                    refuse(&format!("asset {name} has more than one hard link"))
                }
                ReadFailure::Unreadable => refuse(&format!("asset {name} cannot be read")),
            })?;
            budget -= body.len() as u64;
            let immutable = is_hashed(&name);
            let content_type = content_type(&ext).expect("checked by list_assets");
            assets.insert(
                name,
                Asset {
                    body: Bytes::from(body),
                    content_type,
                    immutable,
                },
            );
        }
        Ok(WebRoot {
            index: Asset {
                body: Bytes::from(index),
                content_type: HTML,
                immutable: false,
            },
            assets,
        })
    }
}

/// Why one file could not be loaded.
#[derive(Debug, PartialEq, Eq)]
enum ReadFailure {
    /// More bytes than the budget allows.
    Over,
    /// The open file is not the regular file `symlink_metadata` saw.
    Changed,
    /// The open file has a second hard link: that name could lead outside the build.
    HardLinked,
    Unreadable,
}

/// The file behind an open handle is the regular file that `symlink_metadata` listed: same device
/// and inode (so a path swapped for a symlink or another file after the check does not pass).
fn same_regular_file(listed: &Metadata, opened: &Metadata) -> bool {
    listed.is_file()
        && opened.is_file()
        && listed.dev() == opened.dev()
        && listed.ino() == opened.ino()
}

/// Opens `path` once, checks the open handle against `listed` and reads at most `budget` bytes
/// through it. `File::open` follows a symlink, but the dev/ino match refuses it; the read is capped,
/// so a file that grew after the check cannot fill the memory.
// ponytail: no O_NOFOLLOW (libc is not a dependency of wb-server); a swap to a FIFO between check
// and open would block the start. The build directory is the operator's, not an attacker's.
fn read_checked(path: &Path, listed: &Metadata, budget: u64) -> Result<Vec<u8>, ReadFailure> {
    let file = File::open(path).map_err(|_| ReadFailure::Unreadable)?;
    let opened = file.metadata().map_err(|_| ReadFailure::Unreadable)?;
    if !same_regular_file(listed, &opened) {
        return Err(ReadFailure::Changed);
    }
    if opened.nlink() > 1 {
        return Err(ReadFailure::HardLinked);
    }
    let mut body = Vec::new();
    file.take(budget.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|_| ReadFailure::Unreadable)?;
    if body.len() as u64 > budget {
        return Err(ReadFailure::Over);
    }
    Ok(body)
}

type Listed = (String, String, PathBuf, Metadata);

/// The validated files of `assets/` as `(name, lower-case extension, path, metadata)`. Absent
/// directory: none. Nothing is read here: every size and name refusal comes before the first byte is
/// loaded, and the metadata is what `read_checked` compares the open file with.
fn list_assets(dir: &Path) -> Result<Vec<Listed>, String> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(refuse("assets cannot be read")),
    };
    if !meta.is_dir() {
        return Err(refuse("assets is a symlink or not a directory"));
    }
    let mut out = Vec::new();
    let mut total: u64 = 0;
    for entry in fs::read_dir(dir).map_err(|_| refuse("assets cannot be read"))? {
        let entry = entry.map_err(|_| refuse("assets cannot be read"))?;
        if out.len() >= ASSETS_MAX_FILES {
            return Err(refuse("assets holds more than 2000 files"));
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| refuse("an asset name is not valid UTF-8"))?;
        if !valid_name(&name) {
            return Err(refuse(&format!("asset name {name:?} is not allowed")));
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| refuse("assets cannot be read"))?;
        if !meta.is_file() {
            return Err(refuse(&format!(
                "asset {name} is a symlink, a directory or not a regular file"
            )));
        }
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .filter(|e| content_type(e).is_some())
            .ok_or_else(|| refuse(&format!("asset {name} has an extension that is not served")))?;
        total = total.saturating_add(meta.len());
        if total > ASSETS_MAX_BYTES {
            return Err(refuse("assets together are over 64 MiB"));
        }
        out.push((name, ext, path, meta));
    }
    Ok(out)
}

/// What the fallback does for one request (2.3, steps 1 to 5).
enum Answer<'a> {
    NotFound,
    Static(&'a Asset),
}

fn decide<'a>(web: Option<&'a WebRoot>, method: &Method, path: &str) -> Answer<'a> {
    let Some(web) = web else {
        return Answer::NotFound;
    };
    if method != Method::GET && method != Method::HEAD {
        return Answer::NotFound;
    }
    if is_api_path(path) {
        return Answer::NotFound;
    }
    if path.starts_with("/assets/") {
        return match asset_name(path).and_then(|n| web.assets.get(n)) {
            Some(a) => Answer::Static(a),
            None => Answer::NotFound,
        };
    }
    Answer::Static(&web.index)
}

/// A static answer: the body and the headers of 2.3. API answers and JSON 404s get none of these.
fn respond(asset: &Asset) -> Response {
    let cache = if asset.immutable {
        CACHE_HASHED
    } else {
        CACHE_NONE
    };
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(asset.content_type),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(CSP),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
        ],
        asset.body.clone(),
    )
        .into_response()
}

/// The router fallback. HEAD answers as GET; hyper drops the body. The session layer is a
/// `route_layer` and does not run here; layers 1 to 5 (request id, access log, `Host`, `Origin`,
/// body limit) wrap it.
pub async fn fallback(State(state): State<AppState>, req: Request) -> Response {
    match decide(state.web.as_deref(), req.method(), req.uri().path()) {
        Answer::Static(asset) => respond(asset),
        Answer::NotFound => ApiError::not_found().into_response(),
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::path::{Path, PathBuf};

    /// A fresh directory under the temp directory, removed on drop.
    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new() -> TempDir {
            let dir = std::env::temp_dir().join(format!("wb-web-test-{}", uuid::Uuid::now_v7()));
            std::fs::create_dir(&dir).unwrap();
            TempDir(dir)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }

        pub fn write(&self, rel: &str, bytes: &[u8]) {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub const INDEX: &[u8] = b"<!doctype html><title>wb-index-marker</title>";

    /// `index.html`, `assets/app-AbCd1234.js` (hashed) and `assets/readme.txt` (not hashed).
    pub fn build() -> TempDir {
        let t = TempDir::new();
        t.write("index.html", INDEX);
        t.write("assets/app-AbCd1234.js", b"console.log(1)");
        t.write("assets/readme.txt", b"hello");
        t
    }

    pub fn root() -> (super::WebRoot, TempDir) {
        let t = build();
        (super::WebRoot::load(t.path()).expect("load"), t)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{INDEX, TempDir, build, root};
    use super::*;

    // ---- hashed-name rule (2.3, 8 rows) ----

    #[test]
    fn the_hashed_name_rule_table() {
        for (name, hashed) in [
            ("index-AbCd1234.js", true),
            ("index-Ab_d-234.css", true),
            ("inter-latin-wght-normal-B-_oQOMI.woff2", true),
            ("inter-latin-ext-wght-normal-x9Y-_a0B.woff2", true),
            ("inter-ofl.txt", false),
            ("app.js", false),
            ("index-AbCd123.js", false),
            ("index-AbCd1234", false),
        ] {
            assert_eq!(is_hashed(name), hashed, "{name}");
        }
    }

    #[test]
    fn the_hashed_name_rule_edges() {
        // exactly 10 characters in the stem is the shortest
        assert!(is_hashed("a-12345678.js"));
        assert!(!is_hashed("-12345678.js"), "stem of 9 characters");
        // extension: empty, or a character outside [A-Za-z0-9.]
        assert!(!is_hashed("index-AbCd1234."));
        assert!(!is_hashed("index-AbCd1234.j-s"));
        // a second dot belongs to the extension: the split is at the first one
        assert!(is_hashed("index-AbCd1234.min.js"));
        assert!(
            !is_hashed("index.min-AbCd1234.js"),
            "first dot ends the stem"
        );
        // a character outside the hash set inside the last 8
        assert!(!is_hashed("index-AbCd12+4.js"));
        // the known ceiling, kept visible
        assert!(is_hashed("my-long-filename.js"));
    }

    // ---- names, paths, content types ----

    #[test]
    fn the_name_pattern() {
        let (long_ok, long_bad) = ("a".repeat(200), "a".repeat(201));
        for ok in ["a", "app-AbCd1234.js", "A_b.c-d", long_ok.as_str()] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in [
            "",
            ".hidden",
            "-a",
            "_a",
            "a..b",
            "a/b",
            "a\\b",
            "a%2e",
            "a b",
            "é.js",
            "a\0b",
            long_bad.as_str(),
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn path_normalisation_reads_the_raw_path_and_never_decodes() {
        assert_eq!(
            asset_name("/assets/app-AbCd1234.js"),
            Some("app-AbCd1234.js")
        );
        for bad in [
            "/assets/",
            "/assets/..",
            "/assets/../../Cargo.toml",
            "/assets/%2e%2e/%2e%2e/Cargo.toml",
            "/assets/..%2f..%2fCargo.toml",
            "/assets/sub/app.js",
            "/assets//app.js",
            "/assets",
            "/Assets/app.js",
            "/x/assets/app.js",
        ] {
            assert_eq!(asset_name(bad), None, "{bad}");
        }
        for api in ["/api", "/api/", "/api/v1/users", "/api/anything/else"] {
            assert!(is_api_path(api), "{api}");
        }
        for other in [
            "/",
            "/apis",
            "/api2/x",
            "/API/v1",
            "/x/api/y",
            "/organizations",
        ] {
            assert!(!is_api_path(other), "{other}");
        }
    }

    #[test]
    fn the_content_type_table() {
        for (ext, ct) in [
            ("js", "text/javascript; charset=utf-8"),
            ("css", "text/css; charset=utf-8"),
            ("woff2", "font/woff2"),
            ("woff", "font/woff"),
            ("svg", "image/svg+xml"),
            ("png", "image/png"),
            ("ico", "image/x-icon"),
            ("txt", "text/plain; charset=utf-8"),
        ] {
            assert_eq!(content_type(ext), Some(ct), "{ext}");
        }
        for ext in ["map", "html", "json", "gz", "", "JS", "exe"] {
            assert_eq!(content_type(ext), None, "{ext}");
        }
    }

    #[test]
    fn the_csp_equals_the_document_byte_for_byte() {
        let doc = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/p0/08-security-sandbox.md"
        ))
        .expect("docs/p0/08");
        assert!(
            doc.contains(&format!("`Content-Security-Policy: {CSP}`")),
            "CSP differs from docs/p0/08 section 11"
        );
        assert!(!CSP.contains("unsafe-"));
    }

    // ---- decision table (2.3) ----

    #[test]
    fn the_decision_table() {
        let (web, _t) = root();
        let nf = |a: Answer<'_>| matches!(a, Answer::NotFound);
        let is =
            |a: Answer<'_>, want: &Asset| matches!(a, Answer::Static(x) if std::ptr::eq(x, want));
        let some = Some(&web);

        // 1: no web root
        assert!(nf(decide(None, &Method::GET, "/")));
        // 2: only GET and HEAD
        for m in [
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::PATCH,
            Method::OPTIONS,
        ] {
            assert!(nf(decide(some, &m, "/")), "{m}");
            assert!(nf(decide(some, &m, "/assets/app-AbCd1234.js")), "{m}");
        }
        // 3: the API prefix, including planned routes
        for p in ["/api", "/api/", "/api/v1/nodes", "/api/v1/does-not-exist"] {
            for m in [Method::GET, Method::HEAD] {
                assert!(nf(decide(some, &m, p)), "{m} {p}");
            }
        }
        // 4: assets
        for m in [Method::GET, Method::HEAD] {
            let js = &web.assets["app-AbCd1234.js"];
            assert!(is(decide(some, &m, "/assets/app-AbCd1234.js"), js));
            assert!(is(
                decide(some, &m, "/assets/readme.txt"),
                &web.assets["readme.txt"]
            ));
            for p in [
                "/assets/missing.js",
                "/assets/",
                "/assets/../../Cargo.toml",
                "/assets/%2e%2e/%2e%2e/Cargo.toml",
                "/assets/..%2f..%2fCargo.toml",
                "/assets/index.html",
            ] {
                assert!(nf(decide(some, &m, p)), "{m} {p}");
            }
        }
        // 5: everything else is index.html
        for p in [
            "/",
            "/login",
            "/organizations/0190a5b2-4f6e-7c3a-8d11-2b9f0e6a5c77",
            "/assets",
            "/apis",
            "//x",
            "/index.html",
        ] {
            assert!(is(decide(some, &Method::GET, p), &web.index), "{p}");
        }
        assert!(is(decide(some, &Method::HEAD, "/"), &web.index));
    }

    #[test]
    fn a_static_answer_has_the_headers_of_2_3_and_nothing_else_is_added() {
        let (web, _t) = root();
        let h = |a: &Asset| {
            let res = respond(a);
            assert_eq!(res.status(), 200);
            res.headers().clone()
        };
        let get = |hs: &axum::http::HeaderMap, n: &str| hs[n].to_str().unwrap().to_owned();

        let index = h(&web.index);
        assert_eq!(get(&index, "content-type"), "text/html; charset=utf-8");
        assert_eq!(get(&index, "content-security-policy"), CSP);
        assert_eq!(get(&index, "x-content-type-options"), "nosniff");
        assert_eq!(get(&index, "referrer-policy"), "no-referrer");
        assert_eq!(get(&index, "cache-control"), "no-cache");

        let hashed = h(&web.assets["app-AbCd1234.js"]);
        assert_eq!(
            get(&hashed, "content-type"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            get(&hashed, "cache-control"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(get(&hashed, "content-security-policy"), CSP);

        let plain = h(&web.assets["readme.txt"]);
        assert_eq!(get(&plain, "content-type"), "text/plain; charset=utf-8");
        assert_eq!(get(&plain, "cache-control"), "no-cache");
    }

    // ---- load ----

    #[test]
    fn load_reads_index_and_assets_with_types_and_cache_flags() {
        let (web, _t) = root();
        assert_eq!(&web.index.body[..], INDEX);
        assert_eq!(web.index.content_type, HTML);
        assert!(!web.index.immutable);
        assert_eq!(web.assets.len(), 2);
        assert!(web.assets["app-AbCd1234.js"].immutable);
        assert!(!web.assets["readme.txt"].immutable);
        assert_eq!(&web.assets["readme.txt"].body[..], b"hello");
    }

    #[test]
    fn load_without_an_assets_directory_serves_index_only() {
        let t = TempDir::new();
        t.write("index.html", INDEX);
        let web = WebRoot::load(t.path()).unwrap();
        assert!(web.assets.is_empty());
    }

    fn refusal(t: &TempDir) -> String {
        match WebRoot::load(t.path()) {
            Err(e) => {
                assert!(e.starts_with("WB_WEB_DIR: "), "{e}");
                assert!(!e.contains(t.path().to_str().unwrap()), "no path in {e}");
                e
            }
            Ok(_) => panic!("the load was not refused"),
        }
    }

    #[test]
    fn load_refuses_a_missing_directory_and_a_file_in_its_place() {
        let t = TempDir::new();
        let missing = t.path().join("nope");
        assert!(
            WebRoot::load(&missing)
                .unwrap_err()
                .starts_with("WB_WEB_DIR: ")
        );
        t.write("file", b"x");
        assert!(WebRoot::load(&t.path().join("file")).is_err());
    }

    #[test]
    fn load_refuses_a_missing_or_irregular_index() {
        let t = TempDir::new();
        assert!(refusal(&t).contains("index.html"));
        std::fs::create_dir(t.path().join("index.html")).unwrap();
        assert!(refusal(&t).contains("index.html"));
    }

    #[test]
    fn load_refuses_a_big_index_and_takes_one_of_exactly_1_mib() {
        let t = TempDir::new();
        t.write("index.html", &vec![b'a'; (1 << 20) + 1]);
        assert!(refusal(&t).contains("over 1 MiB"));
        t.write("index.html", &vec![b'a'; 1 << 20]);
        assert!(WebRoot::load(t.path()).is_ok());
    }

    #[test]
    fn load_refuses_a_name_outside_the_pattern() {
        for bad in [".DS_Store", "a b.js", "a..b.js", "-x.js", "é.js", "a\"b.js"] {
            let t = build();
            t.write(&format!("assets/{bad}"), b"x");
            assert!(refusal(&t).contains("not allowed"), "{bad}");
        }
        let t = build();
        t.write(&format!("assets/{}.js", "a".repeat(197)), b"x");
        assert!(WebRoot::load(t.path()).is_ok(), "200 characters is allowed");
        t.write(&format!("assets/{}.js", "a".repeat(198)), b"x");
        assert!(refusal(&t).contains("not allowed"), "201 characters is not");
    }

    #[test]
    fn load_refuses_an_extension_outside_the_table() {
        for bad in ["app.js.map", "a.html", "a.json", "noext", "a.wasm"] {
            let t = build();
            t.write(&format!("assets/{bad}"), b"x");
            assert!(refusal(&t).contains("extension"), "{bad}");
        }
        let t = build();
        t.write("assets/UPPER.JS", b"x");
        let web = WebRoot::load(t.path()).unwrap();
        assert_eq!(
            web.assets["UPPER.JS"].content_type,
            "text/javascript; charset=utf-8"
        );
    }

    #[test]
    fn load_refuses_a_subdirectory_in_assets() {
        let t = build();
        std::fs::create_dir(t.path().join("assets/sub")).unwrap();
        assert!(refusal(&t).contains("sub"));
    }

    #[cfg(unix)]
    #[test]
    fn load_never_follows_a_symlink() {
        use std::os::unix::fs::symlink;
        let outside = TempDir::new();
        outside.write("secret.txt", b"secret");

        // a symlink among the assets, to a file and to a directory
        for target in [
            outside.path().join("secret.txt"),
            outside.path().to_path_buf(),
        ] {
            let t = build();
            symlink(&target, t.path().join("assets/link.txt")).unwrap();
            assert!(refusal(&t).contains("link.txt"));
        }
        // index.html as a symlink
        let t = TempDir::new();
        t.write("real.html", INDEX);
        symlink(t.path().join("real.html"), t.path().join("index.html")).unwrap();
        assert!(refusal(&t).contains("index.html"));
        // assets itself as a symlink
        let t = TempDir::new();
        t.write("index.html", INDEX);
        symlink(outside.path(), t.path().join("assets")).unwrap();
        assert!(refusal(&t).contains("assets"));
        // a symlink as the configured directory is the operator's choice
        let t = build();
        let link = outside.path().join("web-link");
        symlink(t.path(), &link).unwrap();
        assert!(WebRoot::load(&link).is_ok());
    }

    /// A second name for the same inode could lead outside the build.
    #[test]
    fn load_refuses_a_hard_linked_asset_and_a_hard_linked_index() {
        let outside = TempDir::new();
        outside.write("secret.txt", b"secret");
        let t = build();
        std::fs::hard_link(
            outside.path().join("secret.txt"),
            t.path().join("assets/linked.txt"),
        )
        .unwrap();
        assert_eq!(
            refusal(&t),
            "WB_WEB_DIR: asset linked.txt has more than one hard link"
        );
        let t = TempDir::new();
        outside.write("real.html", INDEX);
        std::fs::hard_link(
            outside.path().join("real.html"),
            t.path().join("index.html"),
        )
        .unwrap();
        assert_eq!(
            refusal(&t),
            "WB_WEB_DIR: index.html has more than one hard link"
        );
    }

    /// The race itself is not practical to run; the check that closes it is: the open handle must be
    /// the file that was listed.
    #[test]
    fn the_open_file_must_be_the_listed_regular_file() {
        let t = TempDir::new();
        t.write("a", b"x");
        t.write("b", b"x");
        let meta = |n: &str| std::fs::symlink_metadata(t.path().join(n)).unwrap();
        let open = |n: &str| File::open(t.path().join(n)).unwrap().metadata().unwrap();
        assert!(same_regular_file(&meta("a"), &open("a")));
        // another inode: a swap after the check
        assert!(!same_regular_file(&meta("a"), &open("b")));
        // a directory is not a regular file, even when it is the same inode
        let dir = std::fs::metadata(t.path()).unwrap();
        assert!(!same_regular_file(&dir, &dir));
        // read_checked takes the same refusals
        assert_eq!(
            read_checked(&t.path().join("b"), &meta("a"), 10),
            Err(ReadFailure::Changed)
        );
        assert_eq!(
            read_checked(&t.path().join("b"), &meta("b"), 10),
            Ok(b"x".to_vec())
        );
        // a second hard link is its own refusal, not "changed"
        std::fs::hard_link(t.path().join("a"), t.path().join("a2")).unwrap();
        assert!(same_regular_file(&meta("a"), &open("a")));
        assert_eq!(
            read_checked(&t.path().join("a"), &meta("a"), 10),
            Err(ReadFailure::HardLinked)
        );
    }

    /// A file that is larger when it is read than when it was listed is cut at the budget.
    #[test]
    fn a_read_over_the_budget_is_refused_and_one_at_the_budget_is_not() {
        let t = TempDir::new();
        t.write("f", &[b'a'; 10]);
        let listed = std::fs::symlink_metadata(t.path().join("f")).unwrap();
        let read = |budget| read_checked(&t.path().join("f"), &listed, budget);
        assert_eq!(read(10), Ok(vec![b'a'; 10]));
        assert_eq!(read(9), Err(ReadFailure::Over));
        assert_eq!(read(0), Err(ReadFailure::Over));
        assert_eq!(
            read_checked(&t.path().join("missing"), &listed, 10),
            Err(ReadFailure::Unreadable)
        );
    }

    #[test]
    fn load_refuses_more_than_2000_files() {
        let t = TempDir::new();
        t.write("index.html", INDEX);
        for n in 0..2000 {
            t.write(&format!("assets/f{n}.txt"), b"");
        }
        assert_eq!(WebRoot::load(t.path()).unwrap().assets.len(), 2000);
        t.write("assets/one-more.txt", b"");
        assert!(refusal(&t).contains("2000"));
    }

    /// Sparse files: the sizes come from the metadata, so nothing is read before the refusal.
    #[test]
    fn load_refuses_assets_over_64_mib_together() {
        let sized = |t: &TempDir, name: &str, len: u64| {
            t.write(&format!("assets/{name}"), b"");
            std::fs::OpenOptions::new()
                .write(true)
                .open(t.path().join("assets").join(name))
                .unwrap()
                .set_len(len)
                .unwrap();
        };
        let t = TempDir::new();
        t.write("index.html", INDEX);
        sized(&t, "a.txt", 40 << 20);
        sized(&t, "b.txt", (24 << 20) + 1);
        assert!(refusal(&t).contains("64 MiB"));
        // one file alone over the limit
        let t = TempDir::new();
        t.write("index.html", INDEX);
        sized(&t, "big.txt", (64 << 20) + 1);
        assert!(refusal(&t).contains("64 MiB"));
    }
}

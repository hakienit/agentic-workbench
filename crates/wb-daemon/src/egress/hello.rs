//! The first bytes of a tunnel (docs/specs/WB-012-tasks-2.md section 3.2).
//!
//! One pure function reads what the client has sent so far and says what it is. It does no IO and
//! keeps nothing between calls: the caller calls it again with more bytes. Every length is checked
//! against what is there, and every container must be filled exactly, because another parser might
//! read what this one leaves over, for example a second name.
//!
//! ponytail: the caller calls it on all bytes after each read, so a client that sends one byte at
//! a time costs up to 16 KiB squared byte steps in the 10 s that it has. Keep a cursor if that
//! shows in a measurement.

/// What the bytes are.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum First {
    /// Not decided; read more.
    More,
    /// A complete ClientHello. `None`: no server name.
    Tls(Option<String>),
    /// A complete request line of HTTP/1.0 or HTTP/1.1.
    Http,
    /// Neither, or a ClientHello that breaks a rule.
    Other,
}

/// The type byte of a TLS handshake record.
pub(super) const HANDSHAKE: u8 = 0x16;
/// The longest content of a TLS record.
const RECORD_MAX: usize = 16_384;
/// The type of a ClientHello message, and of the extension `server_name`.
const CLIENT_HELLO: u8 = 1;
const SERVER_NAME: u16 = 0;

/// What `bytes`, the start of a tunnel, are. Without `plain_http` the first byte that is not the
/// start of a TLS record gives `Other`, so `Http` cannot occur.
pub(super) fn first(bytes: &[u8], plain_http: bool) -> First {
    match bytes.first() {
        None => First::More,
        Some(&HANDSHAKE) => tls(bytes),
        Some(_) if plain_http => http(bytes),
        Some(_) => First::Other,
    }
}

/// Whether the name of the ClientHello is the host of the `CONNECT`: without upper and lower case,
/// after one dot at the end is removed on both sides. Never an entry of the allowlist.
pub(super) fn same_host(name: &str, host: &str) -> bool {
    fn bare(text: &str) -> &str {
        text.strip_suffix('.').unwrap_or(text)
    }
    bare(name).eq_ignore_ascii_case(bare(host))
}

/// Reads from the front of a slice; every read checks what is there.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u16(&mut self) -> Option<u16> {
        let [a, b] = *self.take(2)? else { return None };
        Some(u16::from_be_bytes([a, b]))
    }

    /// A length of two bytes and as many bytes as it says.
    fn block16(&mut self) -> Option<&'a [u8]> {
        let n = self.u16()?;
        self.take(usize::from(n))
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The handshake message of the records, put together; then the ClientHello in it.
fn tls(bytes: &[u8]) -> First {
    let mut message: Vec<u8> = Vec::new();
    let mut at = 0;
    loop {
        let rest = bytes.get(at..).unwrap_or_default();
        // What is there is checked at once; a record that breaks a rule need not be finished.
        if rest.first().is_some_and(|b| *b != HANDSHAKE) || rest.get(1).is_some_and(|b| *b != 3) {
            return First::Other;
        }
        let Some(Ok([_, _, _, high, low])) = rest.get(..5).map(<[u8; 5]>::try_from) else {
            return First::More;
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        if length == 0 || length > RECORD_MAX {
            return First::Other;
        }
        let payload = rest.get(5..).unwrap_or_default();
        let have = payload.get(..length).unwrap_or(payload);
        let whole = have.len() == length;
        message.extend_from_slice(have);
        if message.first().is_some_and(|t| *t != CLIENT_HELLO) {
            return First::Other;
        }
        if let Some(&[_, a, b, c]) = message.get(..4) {
            let total = 4 + (usize::from(a) << 16 | usize::from(b) << 8 | usize::from(c));
            // Left-over bytes of the last record: another parser might read a second message.
            if message.len() > total {
                return First::Other;
            }
            if message.len() == total {
                // A record that is not whole may still bring bytes that do not belong here.
                return match whole {
                    true => client_hello(message.get(4..).unwrap_or_default()),
                    false => First::More,
                };
            }
        }
        if !whole {
            return First::More;
        }
        at += 5 + length;
    }
}

/// The body of a ClientHello.
fn client_hello(body: &[u8]) -> First {
    name(body).map_or(First::Other, First::Tls)
}

/// `None`: the body breaks a rule. `Some(None)`: no server name.
fn name(body: &[u8]) -> Option<Option<String>> {
    let mut r = Reader(body);
    // Version and random.
    r.take(2 + 32)?;
    let id = r.u8()?;
    if id > 32 {
        return None;
    }
    r.take(usize::from(id))?;
    let suites = r.block16()?;
    if suites.is_empty() || suites.len() % 2 != 0 {
        return None;
    }
    let methods = r.u8()?;
    if methods == 0 {
        return None;
    }
    r.take(usize::from(methods))?;
    // A hello may end here: it has no extensions and so no name.
    if r.is_empty() {
        return Some(None);
    }
    let block = r.block16()?;
    // The block fills the rest of the ClientHello exactly.
    if !r.is_empty() {
        return None;
    }
    let mut extensions = Reader(block);
    let mut found = None;
    while !extensions.is_empty() {
        let kind = extensions.u16()?;
        let data = extensions.block16()?;
        if kind == SERVER_NAME {
            // A second extension of this type is a second list of names.
            if found.is_some() {
                return None;
            }
            found = Some(server_name(data)?);
        }
    }
    Some(found)
}

/// The data of the extension `server_name`: a list that fills it exactly, with one entry of type 0.
fn server_name(data: &[u8]) -> Option<String> {
    let mut r = Reader(data);
    let mut list = Reader(r.block16()?);
    if !r.is_empty() {
        return None;
    }
    if list.u8()? != 0 {
        return None;
    }
    let name = list.block16()?;
    // A second entry of any type is left over.
    if !list.is_empty() || name.is_empty() || !name.iter().all(|b| (0x21..=0x7e).contains(b)) {
        return None;
    }
    String::from_utf8(name.to_vec()).ok()
}

fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// A request line: a token, one space, a target, one space, the version, CR LF. What follows the
/// line is not read. A prefix of a request line is `More`.
fn http(bytes: &[u8]) -> First {
    const VERSIONS: [&[u8]; 2] = [b"HTTP/1.0\r\n", b"HTTP/1.1\r\n"];
    let method = bytes.iter().take_while(|b| is_token(**b)).count();
    match bytes.get(method) {
        None => return First::More,
        Some(b' ') if method > 0 => {}
        Some(_) => return First::Other,
    }
    let after = bytes.get(method + 1..).unwrap_or_default();
    let target = after
        .iter()
        .take_while(|b| (0x21..=0x7e).contains(*b))
        .count();
    match after.get(target) {
        None => return First::More,
        Some(b' ') if target > 0 => {}
        Some(_) => return First::Other,
    }
    let version = after.get(target + 1..).unwrap_or_default();
    if VERSIONS.iter().any(|v| version.starts_with(v)) {
        First::Http
    } else if VERSIONS.iter().any(|v| v.starts_with(version)) {
        First::More
    } else {
        First::Other
    }
}

/// Bytes of ClientHellos for the tests, here and in `egress.rs`: hand made, so that each rule has
/// a hello that breaks only it.
#[cfg(test)]
pub(super) mod build {
    pub fn ext(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut out = kind.to_be_bytes().to_vec();
        out.extend_from_slice(&u16::try_from(data.len()).unwrap().to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    /// One entry of type 0 for each name.
    pub fn names(names: &[&str]) -> Vec<u8> {
        let mut list = Vec::new();
        for name in names {
            list.push(0);
            list.extend_from_slice(&u16::try_from(name.len()).unwrap().to_be_bytes());
            list.extend_from_slice(name.as_bytes());
        }
        let mut data = u16::try_from(list.len()).unwrap().to_be_bytes().to_vec();
        data.extend_from_slice(&list);
        data
    }

    pub fn sni(names_of: &[&str]) -> Vec<u8> {
        ext(0, &names(names_of))
    }

    /// The body of a ClientHello up to the extensions: no byte of the block of extensions.
    pub fn start() -> Vec<u8> {
        let mut body = vec![3, 3];
        body.extend_from_slice(&[7; 32]);
        body.push(0);
        // Two cipher suites and the method `null`.
        body.extend_from_slice(&[0, 4, 0x13, 0x01, 0x13, 0x02, 1, 0]);
        body
    }

    /// A body with its block of extensions, whose length is right.
    pub fn body(extensions: &[u8]) -> Vec<u8> {
        let mut body = start();
        body.extend_from_slice(&u16::try_from(extensions.len()).unwrap().to_be_bytes());
        body.extend_from_slice(extensions);
        body
    }

    /// Type 1 and a length of three bytes.
    pub fn message(body: &[u8]) -> Vec<u8> {
        let n = body.len();
        let mut out = vec![1, (n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(body);
        out
    }

    pub fn record(payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x16, 3, 1];
        out.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    /// The message in records of at most `size` bytes of content.
    pub fn records(message: &[u8], size: usize) -> Vec<u8> {
        message.chunks(size).flat_map(record).collect()
    }

    /// Extensions that a real hello has, one before and one after the name.
    pub fn others() -> (Vec<u8>, Vec<u8>) {
        (ext(43, &[2, 3, 4]), ext(10, &[0, 2, 0, 29]))
    }

    /// A hello in one record. `None`: no extension `server_name`, but others.
    pub fn hello(name: Option<&str>) -> Vec<u8> {
        let (before, after) = others();
        let mut extensions = before;
        if let Some(name) = name {
            extensions.extend_from_slice(&sni(&[name]));
        }
        extensions.extend_from_slice(&after);
        record(&message(&body(&extensions)))
    }

    /// A hello of exactly `total` bytes, in one record, with a padding extension.
    pub fn sized(name: &str, total: usize) -> Vec<u8> {
        let plain = hello(Some(name)).len();
        // The padding extension has a header of four bytes.
        let pad = total.checked_sub(plain + 4).unwrap();
        let (before, after) = others();
        let mut extensions = before;
        extensions.extend_from_slice(&sni(&[name]));
        extensions.extend_from_slice(&ext(21, &vec![0; pad]));
        extensions.extend_from_slice(&after);
        let out = record(&message(&body(&extensions)));
        assert_eq!(out.len(), total);
        out
    }

    /// The first flight of a real client: what `rustls` writes for `server`. The provider that the
    /// daemon builds with is `ring`, whose `default_provider` is deprecated for its lack of a
    /// post-quantum group; here only the shape of the hello matters.
    #[allow(deprecated)]
    pub fn rustls(server: &str) -> Vec<u8> {
        use std::sync::Arc;

        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(server.to_owned()).unwrap();
        let mut client = rustls::ClientConnection::new(Arc::new(config), name).unwrap();
        let mut out = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut out).unwrap();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;

    fn tls(name: &str) -> First {
        First::Tls(Some(name.to_owned()))
    }

    fn verdict(bytes: &[u8]) -> First {
        first(bytes, false)
    }

    /// A hello whose block of extensions is `extensions`, in one record.
    fn with(extensions: &[u8]) -> Vec<u8> {
        record(&message(&body(extensions)))
    }

    #[test]
    fn a_hello_gives_its_name_and_every_prefix_of_it_is_undecided() {
        let bytes = hello(Some("a.example"));
        assert_eq!(verdict(&bytes), tls("a.example"));
        for end in 0..bytes.len() {
            assert_eq!(verdict(&bytes[..end]), First::More, "prefix of {end}");
        }
        // What comes after the record is not read.
        let mut more = bytes.clone();
        more.extend_from_slice(b"\x14\x03\x03\x00\x01\x01");
        assert_eq!(verdict(&more), tls("a.example"));
    }

    #[test]
    fn a_hello_of_rustls_is_read_as_it_is() {
        let bytes = rustls("a.example");
        assert_eq!(bytes.first(), Some(&0x16));
        assert_eq!(verdict(&bytes), tls("a.example"));
        for end in 0..bytes.len() {
            assert_eq!(verdict(&bytes[..end]), First::More, "prefix of {end}");
        }
        // An address has no server name.
        assert_eq!(verdict(&rustls("93.184.216.34")), First::Tls(None));
    }

    #[test]
    fn a_hello_split_over_records_is_put_together() {
        let whole = message(&body(&[ext(43, &[2, 3, 4]), sni(&["a.example"])].concat()));
        for size in [1, 2, 3, 7, 40, whole.len() - 1] {
            let bytes = records(&whole, size);
            assert_eq!(verdict(&bytes), tls("a.example"), "records of {size}");
            for end in 0..bytes.len() {
                assert_eq!(verdict(&bytes[..end]), First::More, "{size}, prefix {end}");
            }
        }
        // The same in a real client's records.
        let real = rustls("a.example");
        let payload = &real[5..];
        assert_eq!(verdict(&records(payload, 100)), tls("a.example"));
    }

    #[test]
    fn a_record_that_breaks_a_rule_is_other() {
        let good = hello(Some("a.example"));
        let with_head = |head: &[u8]| {
            let mut bytes = good.clone();
            bytes[..head.len()].copy_from_slice(head);
            bytes
        };
        // Major version, a length of 0 and one above 16,384.
        assert_eq!(verdict(&with_head(&[0x16, 2])), First::Other);
        assert_eq!(verdict(&with_head(&[0x16, 4])), First::Other);
        assert_eq!(verdict(&with_head(&[0x16, 3, 1, 0, 0])), First::Other);
        let long = (RECORD_MAX as u16 + 1).to_be_bytes();
        assert_eq!(
            verdict(&with_head(&[0x16, 3, 1, long[0], long[1]])),
            First::Other
        );
        // Short heads that are wrong already.
        assert_eq!(verdict(&[0x16, 2]), First::Other);
        assert_eq!(verdict(&[0x16, 3, 1, 0, 0]), First::Other);
        // A record of another type before the end of the message.
        let whole = message(&body(&[sni(&["a.example"])].concat()));
        let (one, two) = whole.split_at(10);
        let mut bytes = record(one);
        bytes.extend_from_slice(&[0x17, 3, 3, 0, 1, 0]);
        bytes.extend_from_slice(&record(two));
        assert_eq!(verdict(&bytes), First::Other);
        let mut alert = record(one);
        alert.extend_from_slice(&[0x15, 3, 3, 0, 2, 2, 40]);
        assert_eq!(verdict(&alert), First::Other);
        // A message that is not a ClientHello.
        let mut other = message(&body(&[]));
        other[0] = 2;
        assert_eq!(verdict(&record(&other)), First::Other);
        // The type is wrong at the first byte of the message already.
        assert_eq!(verdict(&[0x16, 3, 1, 0, 40, 2]), First::Other);
    }

    #[test]
    fn a_length_that_does_not_fit_its_container_is_other() {
        let sni = sni(&["a.example"]);
        let good = body(&sni);
        // Cut at each place that a length stands, and make that length too long or too short.
        let cuts = [
            // Session id.
            2 + 32,
            // Cipher suites and compression methods.
            2 + 32 + 1,
            2 + 32 + 1 + 2 + 4,
        ];
        for at in cuts {
            for delta in [1_i16, -1] {
                let mut bytes = good.clone();
                bytes[at] = u8::try_from(i16::from(bytes[at]) + delta).unwrap_or(255);
                assert_eq!(
                    verdict(&record(&message(&bytes))),
                    First::Other,
                    "{at} {delta}"
                );
            }
        }
        // A session id above 32, an odd list of suites, none, and no compression method.
        let mut long = good.clone();
        long[34] = 33;
        long.splice(35..35, [0; 33]);
        assert_eq!(verdict(&record(&message(&long))), First::Other);
        for suites in [vec![0, 3, 1, 2, 3], vec![0, 0]] {
            let mut bytes = start()[..35].to_vec();
            bytes.extend_from_slice(&suites);
            bytes.extend_from_slice(&[1, 0]);
            bytes.extend_from_slice(&[0, sni.len() as u8]);
            bytes.extend_from_slice(&sni);
            assert_eq!(verdict(&record(&message(&bytes))), First::Other);
        }
        let mut no_method = start()[..start().len() - 2].to_vec();
        no_method.extend_from_slice(&[0, 0, 0]);
        assert_eq!(verdict(&record(&message(&no_method))), First::Other);
        // A body that is cut short anywhere, in a message that says it is whole.
        for end in 0..good.len() - 1 {
            // Only the cut right after the compression methods is a hello without extensions.
            if end == start().len() {
                continue;
            }
            let got = verdict(&record(&message(&good[..end])));
            assert_eq!(got, First::Other, "cut at {end}");
        }
        assert_eq!(
            verdict(&record(&message(&good[..start().len()]))),
            First::Tls(None)
        );
        // An extension longer than the block, and one that has no room for its length.
        let long_ext = [0, 21, 0, 9, 1, 2];
        assert_eq!(verdict(&with(&long_ext)), First::Other);
        assert_eq!(verdict(&with(&[0, 21, 0])), First::Other);
        assert_eq!(verdict(&with(&[0])), First::Other);
        // A list of names that is longer or shorter than its extension.
        let mut list = names(&["a.example"]);
        list[1] += 1;
        assert_eq!(verdict(&with(&ext(0, &list))), First::Other);
        let mut list = names(&["a.example"]);
        list[1] -= 1;
        assert_eq!(verdict(&with(&ext(0, &list))), First::Other);
        // A name longer than its entry.
        let mut list = names(&["a.example"]);
        list[4] += 1;
        assert_eq!(verdict(&with(&ext(0, &list))), First::Other);
    }

    #[test]
    fn left_over_bytes_in_any_container_are_other() {
        // Behind the extensions, in the ClientHello.
        let mut bytes = body(&sni(&["a.example"]));
        bytes.push(0);
        assert_eq!(verdict(&record(&message(&bytes))), First::Other);
        // Behind the list of names, in the extension.
        let mut data = names(&["a.example"]);
        data.push(0);
        assert_eq!(verdict(&with(&ext(0, &data))), First::Other);
        // Behind the entry, in the list: a second name, of any type.
        for second in [&["b.example"][..], &[]] {
            let mut list = names(&["a.example"]);
            let extra = match second.first() {
                Some(name) => names(&[name])[2..].to_vec(),
                None => vec![1, 0, 1, b'x'],
            };
            list.extend_from_slice(&extra);
            let n = (list.len() - 2) as u8;
            list[1] = n;
            assert_eq!(verdict(&with(&ext(0, &list))), First::Other, "{second:?}");
        }
        assert_eq!(
            verdict(&with(&sni(&["a.example", "b.example"]))),
            First::Other
        );
        // Behind the ClientHello, in its message.
        let mut padded = message(&body(&sni(&["a.example"])));
        padded.push(0);
        assert_eq!(verdict(&record(&padded)), First::Other);
        // The same when the message ends in the record before the last one.
        let whole = message(&body(&sni(&["a.example"])));
        let (first_part, second_part) = whole.split_at(whole.len() - 1);
        let mut bytes = record(first_part);
        bytes.extend_from_slice(&record(&[second_part, &[0]].concat()));
        assert_eq!(verdict(&bytes), First::Other);
        // Not complete yet: the record may still bring bytes that do not belong.
        let mut cut = record(&padded);
        cut.truncate(cut.len() - 1);
        assert_eq!(verdict(&cut), First::More);
    }

    #[test]
    fn the_name_is_exactly_one_entry_of_one_extension() {
        let a = || sni(&["a.example"]);
        let (before, after) = others();
        // No extension, no name; and other extensions only.
        assert_eq!(verdict(&hello(None)), First::Tls(None));
        assert_eq!(verdict(&with(&[])), First::Tls(None));
        // One name, wherever it stands.
        for extensions in [
            [a(), before.clone(), after.clone()].concat(),
            [before.clone(), a(), after.clone()].concat(),
            [before.clone(), after.clone(), a()].concat(),
        ] {
            assert_eq!(verdict(&with(&extensions)), tls("a.example"));
        }
        // A second extension `server_name`, the same or another name.
        for extensions in [
            [a(), a()].concat(),
            [a(), before.clone(), sni(&["b.example"])].concat(),
        ] {
            assert_eq!(verdict(&with(&extensions)), First::Other);
        }
        // An empty list, an empty name, an entry of another type.
        assert_eq!(verdict(&with(&sni(&[]))), First::Other);
        assert_eq!(verdict(&with(&sni(&[""]))), First::Other);
        let mut other_type = names(&["a.example"]);
        other_type[2] = 1;
        assert_eq!(verdict(&with(&ext(0, &other_type))), First::Other);
        // A name that is not printable ASCII.
        for name in [
            "a b",
            "a\u{0}b",
            "a\u{7f}",
            "\u{e9}.example",
            "a\tb",
            "a\r\n",
        ] {
            assert_eq!(verdict(&with(&sni(&[name]))), First::Other, "{name:?}");
        }
        assert_eq!(verdict(&with(&sni(&["A.Example."]))), tls("A.Example."));
    }

    #[test]
    fn the_name_is_compared_with_the_host_of_the_connect() {
        for (name, host) in [
            ("a.example", "a.example"),
            ("A.Example", "a.example"),
            ("a.example", "A.EXAMPLE"),
            ("a.example.", "a.example"),
            ("a.example", "a.example."),
            ("a.example.", "a.example."),
        ] {
            assert!(same_host(name, host), "{name} {host}");
        }
        for (name, host) in [
            ("b.example", "a.example"),
            ("a.example..", "a.example"),
            ("a.example", "a.example.."),
            ("*.example", "a.example"),
            ("a.example", "*.example"),
            ("xa.example", "a.example"),
            ("a.example.evil", "a.example"),
            ("", "a.example"),
        ] {
            assert!(!same_host(name, host), "{name} {host}");
        }
    }

    #[test]
    fn what_is_not_tls_is_other_without_the_flag() {
        for bytes in [
            &b"GET / HTTP/1.1\r\n\r\n"[..],
            b"SSH-2.0-x\r\n",
            b"\x00\x01\x02",
            b"\x15\x03\x03",
            b"\x17\x03\x03",
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n",
            b" ",
        ] {
            assert_eq!(verdict(bytes), First::Other, "{bytes:?}");
            // One byte decides it.
            assert_eq!(verdict(&bytes[..1]), First::Other, "{bytes:?}");
        }
        assert_eq!(verdict(b""), First::More);
        assert_eq!(first(b"", true), First::More);
    }

    #[test]
    fn a_request_line_is_http_only_with_the_flag() {
        let http = |bytes: &[u8]| first(bytes, true);
        for line in [
            &b"GET / HTTP/1.1\r\n"[..],
            b"GET / HTTP/1.0\r\n",
            b"POST http://a.example/p?q=1 HTTP/1.1\r\nHost: a.example\r\n\r\nbody",
            b"M-SEARCH * HTTP/1.1\r\n",
            b"G /\x7e HTTP/1.1\r\n",
        ] {
            assert_eq!(http(line), First::Http, "{line:?}");
            // Each prefix of the line is undecided, and no prefix is `Other`.
            let end = line.windows(2).position(|w| w == b"\r\n").unwrap() + 2;
            for cut in 1..end {
                assert_eq!(http(&line[..cut]), First::More, "{line:?} {cut}");
            }
        }
        for line in [
            &b"GET  / HTTP/1.1\r\n"[..],
            b" GET / HTTP/1.1\r\n",
            b"GET / HTTP/2.0\r\n",
            b"GET / HTTP/1.2\r\n",
            b"GET / HTTP/1.1\n",
            b"GET / HTTP/1.1 \r\n",
            b"GET /\x20/ HTTP/1.1\r\n",
            b"GET /\x01 HTTP/1.1\r\n",
            b"GET /\xe9 HTTP/1.1\r\n",
            b"GET\t/ HTTP/1.1\r\n",
            b"G(T / HTTP/1.1\r\n",
            b"GET / http/1.1\r\n",
            b"SSH-2.0-OpenSSH_9.6\r\n",
            b"\x00\x01\x02\x03",
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n",
        ] {
            assert_eq!(http(line), First::Other, "{line:?}");
        }
        // Text without an end of line stays undecided.
        assert_eq!(http(b"SSH-2.0-no-end-of-line"), First::More);
        assert_eq!(http(b"GET /a"), First::More);
        assert_eq!(http(b"GET / HTTP/1.1\r"), First::More);
        // A hello is still a hello with the flag.
        assert_eq!(http(&hello(Some("a.example"))), tls("a.example"));
    }

    #[test]
    fn random_bytes_and_cut_hellos_never_panic() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let real = [hello(Some("a.example")), rustls("a.example")];
        for round in 0..30_000_u32 {
            let mut bytes = match next() % 3 {
                0 => real[next() as usize % 2].clone(),
                1 => (0..next() % 80).map(|_| next() as u8).collect(),
                _ => {
                    let mut bytes = vec![0x16, 3, 1, 0, (next() % 90) as u8 + 1, 1, 0, 0];
                    bytes.extend((0..next() % 90).map(|_| next() as u8));
                    bytes
                }
            };
            // Flip, cut and grow.
            for _ in 0..next() % 4 {
                if bytes.is_empty() {
                    break;
                }
                let at = next() as usize % bytes.len();
                match next() % 3 {
                    0 => bytes[at] = next() as u8,
                    1 => bytes.truncate(at),
                    _ => bytes.insert(at, next() as u8),
                }
            }
            for plain in [false, true] {
                first(&bytes, plain);
            }
            if round % 1000 == 0 {
                for end in 0..bytes.len() {
                    first(&bytes[..end], true);
                }
            }
        }
        // Every prefix and every suffix of a real hello.
        for bytes in &real {
            for at in 0..bytes.len() {
                first(&bytes[..at], false);
                first(&bytes[at..], true);
            }
        }
    }
}

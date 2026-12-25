//! The spool of the daemon (docs/specs/WB-008-tasks.md 2.14, docs/p0/04 section 10): a directory per
//! stream with append-only segments. An event counts only after its `fsync` and is deleted only
//! after its acknowledgement. A file that is damaged or not ours is kept. Everything is
//! synchronous. The daemon's streams are behind a mutex that the session shares with the
//! supervisor; the stream of a worker is written by its own thread without that lock, and the
//! `Gauge` counts the bytes of both (docs/specs/WB-010-tasks.md 10.5).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::fs::OFlags;
use uuid::Uuid;
use wb_proto::Message as _;
use wb_proto::pb;

use crate::{Failure, identity};

/// 1 GiB.
pub const CAP: u64 = 1 << 30;
const SEGMENT_MAX: u64 = 16 << 20;
/// The largest encoded event.
const RECORD_MAX: usize = 65_536;
/// `len` and `crc`.
const HEADER: usize = 8;
const BATCH_EVENTS: usize = 500;
/// The message limit of the server (2.18), 65,544, less the 4 bytes that wrap the batch in it.
const BATCH_BYTES: usize = 65_540;
/// Entries of `Hello.spool_streams`.
const DECLARED: usize = 1_000;
/// One part of the cap in this many is kept for the daemon's own events.
const RESERVE_PART: u64 = 64;
/// The file that makes a stream directory a worker's.
const META: &str = "meta";

/// CRC-32 (IEEE), bit by bit: no crate for it is in the tree.
fn crc32(parts: [&[u8]; 2]) -> u32 {
    let mut crc = !0u32;
    for &byte in parts.into_iter().flatten() {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn segment_name(first: u64) -> String {
    format!("{first:020}.seg")
}

/// 20 digits and `.seg`, from 1 to 2^62 so that no sum of numbers overflows; every other name is
/// foreign.
fn segment_first(name: &str) -> Option<u64> {
    let digits = name.strip_suffix(".seg")?;
    let ours = digits.len() == 20 && digits.bytes().all(|b| b.is_ascii_digit());
    let first = digits.parse().ok();
    first.filter(|first| ours && (1..=1 << 62).contains(first))
}

/// A stream directory is named with a UUID in the form that the daemon writes.
fn stream_id(name: &str) -> Option<Uuid> {
    Uuid::parse_str(name)
        .ok()
        .filter(|id| id.to_string() == name)
}

/// Without following a link and without blocking on a FIFO.
fn open_plain(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits();
    options.custom_flags(flags.cast_signed()).open(path)
}

fn damage() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

/// A regular file of this user with mode 0600; anything else is damage.
fn open_segment(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    let file = open_plain(path, options)?;
    let meta = file.metadata()?;
    let ours = meta.is_file()
        && meta.uid() == rustix::process::geteuid().as_raw()
        && meta.mode() & 0o7777 == 0o600
        && meta.len() <= SEGMENT_MAX;
    if ours { Ok(file) } else { Err(damage()) }
}

enum Record {
    /// And the bytes that it takes in the file.
    Event(Box<pb::PlatformEvent>, u64),
    End,
    /// Reaches past the end, or only zeros are left: a write that was cut.
    Torn,
    Bad,
}

fn read_record(from: &mut impl Read, stream: &str, sequence: u64) -> io::Result<Record> {
    let mut header = Vec::with_capacity(HEADER);
    from.by_ref().take(HEADER as u64).read_to_end(&mut header)?;
    if header.is_empty() {
        return Ok(Record::End);
    }
    if header.iter().all(|b| *b == 0) {
        let mut rest = Vec::new();
        from.by_ref().take(SEGMENT_MAX).read_to_end(&mut rest)?;
        return Ok(if rest.iter().all(|b| *b == 0) {
            Record::Torn
        } else {
            Record::Bad
        });
    }
    if header.len() < HEADER {
        return Ok(Record::Torn);
    }
    let (len_bytes, crc) = header.split_at(4);
    let len = u32::from_le_bytes(len_bytes.try_into().map_err(|_| damage())?) as usize;
    if len > RECORD_MAX {
        return Ok(Record::Bad);
    }
    let mut payload = Vec::with_capacity(len);
    from.by_ref().take(len as u64).read_to_end(&mut payload)?;
    if payload.len() < len {
        return Ok(Record::Torn);
    }
    if crc32([len_bytes, &payload]).to_le_bytes() != crc {
        return Ok(Record::Bad);
    }
    Ok(match pb::PlatformEvent::decode(payload.as_slice()) {
        Ok(event) if event.stream_id == stream && event.sequence == sequence => {
            Record::Event(Box::new(event), (HEADER + len) as u64)
        }
        _ => Record::Bad,
    })
}

/// Whether the segment holds the records `first..end` and nothing else.
fn intact(path: &Path, stream: &str, first: u64, end: u64) -> bool {
    let Ok(file) = open_segment(path, OpenOptions::new().read(true)) else {
        return false;
    };
    let mut reader = BufReader::new(file);
    let mut next = first;
    loop {
        match read_record(&mut reader, stream, next) {
            Ok(Record::Event(..)) if next < end => next += 1,
            Ok(Record::End) => return next == end,
            _ => return false,
        }
    }
}

/// Reads the last segment of a stream, cuts a torn end off and makes what is left durable: the
/// process that wrote it may have died before its `fsync`. `count` rises with each good record.
fn recover_segment(path: &Path, stream: &str, first: u64, count: &mut u64) -> io::Result<()> {
    let file = open_segment(path, OpenOptions::new().read(true).write(true))?;
    let mut reader = BufReader::new(&file);
    let mut good = 0;
    let end = loop {
        match read_record(&mut reader, stream, first + *count)? {
            Record::Event(_, bytes) => {
                good += bytes;
                *count += 1;
            }
            end => break end,
        }
    };
    let durable = if matches!(end, Record::Torn) {
        file.set_len(good)
    } else {
        Ok(())
    };
    // Without it nothing of this segment is sent.
    if let Err(e) = durable.and_then(|()| file.sync_all()) {
        *count = 0;
        return Err(e);
    }
    if matches!(end, Record::Bad) {
        return Err(damage());
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Segment {
    first: u64,
    size: u64,
}

#[derive(Default)]
struct Stream {
    segments: VecDeque<Segment>,
    /// The number of the last event that is written and `fsync`ed.
    last: u64,
    acked: u64,
    damaged: bool,
    /// Where the next batch starts: segment, offset, number.
    cursor: Option<(u64, u64, u64)>,
}

impl Stream {
    fn load(dir: &Path, name: &str) -> Stream {
        let mut stream = Stream::default();
        if stream.scan(dir, name).is_err() {
            stream.damaged = true;
        }
        stream
    }

    /// Only the last segment is read; the others are checked while they are sent.
    fn scan(&mut self, dir: &Path, name: &str) -> io::Result<()> {
        let euid = rustix::process::geteuid().as_raw();
        let meta = fs::symlink_metadata(dir)?;
        if !meta.is_dir() || meta.uid() != euid || meta.mode() & 0o077 != 0 {
            return Err(damage());
        }
        let mut segments = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let Some(first) = entry.file_name().to_str().and_then(segment_first) else {
                continue;
            };
            // Of the entry itself: a link is not followed.
            let meta = entry.metadata()?;
            let size = if meta.is_file() { meta.len() } else { 0 };
            segments.push(Segment { first, size });
        }
        segments.sort_by_key(|s| s.first);
        self.segments = segments.into();
        let (Some(oldest), Some(newest)) = (self.segments.front(), self.segments.back()) else {
            return Ok(());
        };
        let (acked, first) = (oldest.first - 1, newest.first);
        self.acked = acked;
        let path = dir.join(segment_name(first));
        let mut count = 0;
        let read = recover_segment(&path, name, first, &mut count);
        self.last = (first - 1 + count).max(acked);
        // Smaller if a torn end was cut off.
        if let Some(newest) = self.segments.back_mut() {
            let meta = fs::symlink_metadata(&path)?;
            newest.size = if meta.is_file() { meta.len() } else { 0 };
        }
        read?;
        identity::sync_dir(dir)
    }

    fn read(
        &mut self,
        dir: &Path,
        name: &str,
        events: &mut Vec<pb::PlatformEvent>,
    ) -> io::Result<()> {
        let want = self.acked + 1;
        let mut index = self
            .segments
            .iter()
            .rposition(|s| s.first <= want)
            .ok_or_else(damage)?;
        let (mut offset, mut next) = match self.cursor {
            Some((first, offset, next)) if next == want && first == self.segments[index].first => {
                (offset, next)
            }
            _ => (0, self.segments[index].first),
        };
        let mut bytes = 0;
        loop {
            let first = self.segments[index].first;
            let following = self.segments.get(index + 1).map(|s| s.first);
            // The first number that this segment does not hold.
            let end = following.unwrap_or(self.last + 1).min(self.last + 1);
            let path = dir.join(segment_name(first));
            let mut file = open_segment(&path, OpenOptions::new().read(true))?;
            file.seek(SeekFrom::Start(offset))?;
            let mut reader = BufReader::new(file);
            while next < end {
                let Record::Event(event, taken) = read_record(&mut reader, name, next)? else {
                    return Err(damage());
                };
                if next > self.acked {
                    let len = event.encoded_len();
                    // Tag, length, event.
                    let field = 1 + (len.max(1).ilog2() / 7 + 1) as usize + len;
                    if events.len() == BATCH_EVENTS || bytes + field > BATCH_BYTES {
                        self.cursor = Some((first, offset, next));
                        return Ok(());
                    }
                    bytes += field;
                    events.push(*event);
                }
                offset += taken;
                next += 1;
            }
            if next > self.last || following.is_none() {
                self.cursor = Some((first, offset, next));
                return Ok(());
            }
            index += 1;
            offset = 0;
        }
    }
}

/// How a write reaches the disk.
#[derive(Clone, Copy, Default)]
struct Disk {
    /// Sleep before each `fsync`: zero in every normal build.
    delay: Duration,
    /// Tests fail an `fsync` of an append here.
    #[cfg(test)]
    before_sync: Option<fn(&Path) -> io::Result<()>>,
}

/// What goes into which segment: its first number, whether it is new, the bytes.
type Plan = Vec<(u64, bool, Vec<u8>)>;

/// The records of `events`, which carry their numbers, behind `tail`; and the bytes that they take.
fn plan(
    events: &[pb::PlatformEvent],
    mut tail: Option<Segment>,
    segment_max: u64,
) -> io::Result<(Plan, u64)> {
    let mut plan = Plan::new();
    let mut total = 0;
    for event in events {
        let payload = event.encode_to_vec();
        if payload.len() > RECORD_MAX {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let len = u32::try_from(payload.len()).map_err(io::Error::other)?;
        let len = len.to_le_bytes();
        let crc = crc32([&len, &payload]).to_le_bytes();
        let size = (HEADER + payload.len()) as u64;
        total += size;
        let segment = match tail {
            Some(tail) if tail.size + size <= segment_max => {
                if plan.is_empty() {
                    plan.push((tail.first, false, Vec::new()));
                }
                tail
            }
            _ => {
                plan.push((event.sequence, true, Vec::new()));
                Segment {
                    first: event.sequence,
                    size: 0,
                }
            }
        };
        tail = Some(Segment {
            size: segment.size + size,
            ..segment
        });
        if let Some((_, _, bytes)) = plan.last_mut() {
            bytes.extend_from_slice(&len);
            bytes.extend_from_slice(&crc);
            bytes.extend_from_slice(&payload);
        }
    }
    Ok((plan, total))
}

/// Writes and `fsync`s segment by segment; after an error, cuts everything back. The flag: a cut
/// failed, so bytes of this write may still be there.
fn write_plan(dir: &Path, plan: &Plan, disk: Disk) -> (io::Result<()>, bool) {
    let mut undo: Vec<(PathBuf, Option<u64>)> = Vec::new();
    let result = plan.iter().try_for_each(|(first, new, bytes)| {
        let path = dir.join(segment_name(*first));
        let mut options = OpenOptions::new();
        options.append(true);
        let mut file = if *new {
            let file = open_plain(&path, options.create_new(true).mode(0o600))?;
            undo.push((path, None));
            file
        } else {
            let file = open_segment(&path, &mut options)?;
            undo.push((path, Some(file.metadata()?.len())));
            file
        };
        file.write_all(bytes)?;
        #[cfg(test)]
        if let (Some(fail), Some((path, _))) = (disk.before_sync, undo.last()) {
            fail(path)?;
        }
        if !disk.delay.is_zero() {
            std::thread::sleep(disk.delay);
        }
        file.sync_all()?;
        if *new {
            identity::sync_dir(dir)?;
        }
        Ok(())
    });
    let mut cut_failed = false;
    if result.is_err() {
        for (path, len) in undo.into_iter().rev() {
            let cut = match len {
                // The directory too, or a power cut can bring the segment back.
                None => fs::remove_file(&path).and_then(|()| identity::sync_dir(dir)),
                Some(len) => open_segment(&path, OpenOptions::new().write(true))
                    .and_then(|file| file.set_len(len).and_then(|()| file.sync_all())),
            };
            cut_failed |= cut.is_err();
        }
    }
    (result, cut_failed)
}

/// The segments after `plan` was written.
fn add_segments(segments: &mut VecDeque<Segment>, plan: Plan) {
    for (first, new, bytes) in plan {
        let size = bytes.len() as u64;
        match segments.back_mut() {
            Some(tail) if !new => tail.size += size,
            _ => segments.push_back(Segment { first, size }),
        }
    }
}

fn size_of(segments: &VecDeque<Segment>) -> u64 {
    segments.iter().fold(0, |sum, s| sum.saturating_add(s.size))
}

pub struct Spool {
    data: PathBuf,
    dir: PathBuf,
    node_id: Uuid,
    /// The stream of this process: its boot id.
    own: Uuid,
    /// Shared with the worker streams; holds the cap.
    gauge: Arc<Gauge>,
    segment_max: u64,
    streams: BTreeMap<Uuid, Stream>,
    /// A failed write could not be cut back: no more events in this process.
    closed: bool,
    disk: Disk,
}

/// `spool/node_id` names the node of the streams. A spool of another node is moved aside and kept.
/// The line to print, if that was done.
fn claim(data: &Path, dir: &Path, node_id: Uuid) -> Result<Option<&'static str>, Failure> {
    let failed = |why: &str| Failure::Failed(format!("{}: {why}", data.display()));
    if !identity::present(dir).map_err(|e| failed(&format!("spool: {e}")))? {
        return Ok(None);
    }
    let mut text = String::new();
    match open_plain(&dir.join("node_id"), OpenOptions::new().read(true)) {
        Ok(file) => {
            file.take(64)
                .read_to_string(&mut text)
                .map_err(|e| failed(&format!("cannot read spool/node_id: {e}")))?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let entries = fs::read_dir(dir).map_err(|e| failed(&format!("spool: {e}")))?;
            for entry in entries {
                let name = entry
                    .map_err(|e| failed(&format!("spool: {e}")))?
                    .file_name();
                if name.to_str().and_then(stream_id).is_some() {
                    return Err(failed("spool/ holds streams but no node_id"));
                }
            }
            return Ok(None);
        }
        Err(e) => return Err(failed(&format!("cannot read spool/node_id: {e}"))),
    }
    // A UUID before it is part of a path.
    let old = Uuid::parse_str(&text).map_err(|_| failed("spool/node_id is not a UUID"))?;
    if old == node_id {
        return Ok(None);
    }
    let target = data.join(format!("spool-{old}"));
    // `present` does not follow a link, so a dangling one counts.
    if identity::present(&target).map_err(|e| failed(&e.to_string()))? {
        return Err(failed(
            "cannot move the spool of another node aside: the target exists",
        ));
    }
    fs::rename(dir, &target)
        .and_then(|()| identity::sync_dir(data))
        .map_err(|e| failed(&format!("cannot move the spool aside: {e}")))?;
    Ok(Some("the spool of another node was moved aside"))
}

fn make_dir(parent: &Path, dir: &Path) -> io::Result<()> {
    if !identity::present(dir)? {
        DirBuilder::new().mode(0o700).create(dir)?;
    }
    identity::sync_dir(parent)
}

impl Spool {
    /// Under `lock`. Makes no file: `spool/` comes with the first event.
    pub fn open(
        data: &Path,
        node_id: Uuid,
        own: Uuid,
        cap: u64,
    ) -> Result<(Spool, Option<&'static str>), Failure> {
        let dir = data.join("spool");
        let moved = claim(data, &dir, node_id)?;
        let mut spool = Spool {
            data: data.to_path_buf(),
            dir,
            node_id,
            own,
            gauge: Arc::new(Gauge::new(cap)),
            segment_max: SEGMENT_MAX,
            streams: BTreeMap::new(),
            closed: false,
            disk: Disk::default(),
        };
        spool
            .load()
            .map_err(|e| Failure::Failed(format!("{}: cannot read spool/: {e}", data.display())))?;
        Ok((spool, moved))
    }

    fn load(&mut self) -> io::Result<()> {
        if !identity::present(&self.dir)? {
            return Ok(());
        }
        for entry in fs::read_dir(&self.dir)? {
            let name = entry?.file_name();
            let Some(id) = name.to_str().and_then(stream_id) else {
                continue;
            };
            let dir = self.dir.join(&name);
            let stream = Stream::load(&dir, &id.to_string());
            if stream.damaged {
                self.gauge.set_damaged();
            }
            // A worker's stream is counted and left alone: never declared, sent or removed here.
            // Only a missing `meta` means a daemon stream: any other error ends the start. A plain
            // file in place of a stream holds no `meta`: it is damage, and never declared or sent.
            let worker = match identity::present(&dir.join(META)) {
                Err(e) if e.kind() == io::ErrorKind::NotADirectory => false,
                looked => looked?,
            };
            if worker {
                self.gauge.add_worker(size_of(&stream.segments));
                continue;
            }
            self.gauge.add_daemon(size_of(&stream.segments));
            let drained = stream.acked == stream.last && !stream.damaged;
            self.streams.insert(id, stream);
            // An old boot with nothing left to send: an empty directory, or one empty segment.
            if drained && id != self.own {
                self.ack(id, 0);
            }
        }
        identity::sync_dir(&self.dir)
    }

    /// Gives the events the own stream and the next numbers, writes them and `fsync`s. All or
    /// nothing: after an error none of them is in the spool.
    pub fn append(&mut self, mut events: Vec<pb::PlatformEvent>) -> io::Result<()> {
        let own = self.own.to_string();
        let stream = self.streams.get(&self.own);
        if self.closed || stream.is_some_and(|s| s.damaged) {
            return Err(damage());
        }
        if events.is_empty() {
            return Ok(());
        }
        let last = stream.map_or(0, |s| s.last);
        let tail = stream.and_then(|s| s.segments.back().copied());
        for (sequence, event) in (last + 1..).zip(&mut events) {
            event.stream_id.clone_from(&own);
            event.sequence = sequence;
        }
        let (plan, total) = plan(&events, tail, self.segment_max)?;
        self.gauge.take_daemon(total)?;
        let written = self.make_spool().and_then(|()| {
            let dir = self.dir.join(&own);
            make_dir(&self.dir, &dir)?;
            let (written, cut_failed) = write_plan(&dir, &plan, self.disk);
            self.closed |= cut_failed;
            written
        });
        if let Err(e) = written {
            // What could not be cut back stays counted.
            if !self.closed {
                self.gauge.give_daemon(total);
            }
            return Err(e);
        }

        let stream = self.streams.entry(self.own).or_default();
        stream.last = last + events.len() as u64;
        add_segments(&mut stream.segments, plan);
        Ok(())
    }

    /// `spool/` and `spool/node_id`, which stands before the first stream directory.
    fn make_spool(&self) -> io::Result<()> {
        make_dir(&self.data, &self.dir)?;
        if !identity::present(&self.dir.join("node_id"))? {
            identity::write_file(&self.dir, "node_id", self.node_id.to_string().as_bytes())?;
        }
        Ok(())
    }

    /// The next events of `stream` after the acknowledged number, within the limits of a batch.
    /// Empty when there is none; damage keeps what is before it and ends the stream there.
    pub fn batch(&mut self, id: Uuid) -> Vec<pb::PlatformEvent> {
        let mut events = Vec::new();
        let Some(stream) = self.streams.get_mut(&id) else {
            return events;
        };
        if stream.acked >= stream.last {
            return events;
        }
        let name = id.to_string();
        let read = stream.read(&self.dir.join(&name), &name, &mut events);
        if read.is_err() || events.is_empty() {
            stream.damaged = true;
            self.gauge.set_damaged();
            stream.last = events.last().map_or(stream.acked, |e| e.sequence);
        }
        events
    }

    /// Everything up to `upto` is stored by the server: deletes the segments that hold nothing
    /// else, oldest first. Only names of segments, and a directory only when it is empty.
    pub fn ack(&mut self, id: Uuid, upto: u64) {
        let Some(stream) = self.streams.get_mut(&id) else {
            return;
        };
        stream.acked = stream.acked.max(upto.min(stream.last));
        let name = id.to_string();
        let dir = self.dir.join(&name);
        while !stream.damaged {
            let Some(segment) = stream.segments.front() else {
                break;
            };
            let end = stream.segments.get(1).map_or(stream.last + 1, |s| s.first);
            if end > stream.acked + 1 {
                break;
            }
            let path = dir.join(segment_name(segment.first));
            if !intact(&path, &name, segment.first, end) {
                stream.damaged = true;
                self.gauge.set_damaged();
                break;
            }
            if fs::remove_file(&path).is_err() {
                break;
            }
            self.gauge.give_daemon(segment.size);
            stream.segments.pop_front();
            stream.cursor = None;
            // The directory too: after a power cut a later segment must not be gone alone.
            if identity::sync_dir(&dir).is_err() {
                break;
            }
        }
        if stream.segments.is_empty() && !stream.damaged && id != self.own {
            // Fails, and keeps the directory, if it holds a file that is not ours.
            let _ = fs::remove_dir(&dir);
            self.streams.remove(&id);
        }
    }

    pub fn own(&self) -> Uuid {
        self.own
    }

    /// The last written and the acknowledged number.
    pub fn position(&self, id: Uuid) -> (u64, u64) {
        self.streams.get(&id).map_or((0, 0), |s| (s.last, s.acked))
    }

    /// The old streams with something to send, oldest first, with their last number.
    pub fn declared(&self) -> Vec<(Uuid, u64)> {
        // ponytail: more than 1,000 old boots wait for the next session.
        self.streams
            .iter()
            .filter(|(id, s)| **id != self.own && s.acked < s.last)
            .map(|(id, s)| (*id, s.last))
            .take(DECLARED)
            .collect()
    }

    /// Nothing is left to send and nothing is unreadable.
    pub fn all_stored(&self) -> bool {
        self.streams
            .values()
            .all(|s| s.acked >= s.last && !s.damaged)
    }

    /// Events of the stream were lost here: nothing of it is deleted any more.
    pub fn mark_damaged(&mut self, id: Uuid) {
        if let Some(stream) = self.streams.get_mut(&id) {
            stream.damaged = true;
            self.gauge.set_damaged();
        }
    }

    /// The count that this spool and its worker streams share.
    pub fn gauge(&self) -> Arc<Gauge> {
        Arc::clone(&self.gauge)
    }

    /// Sleep before each `fsync`, of the worker streams made from here on too.
    pub fn set_sync_delay(&mut self, delay: Duration) {
        self.disk.delay = delay;
    }

    /// The last valid record of a worker's stream: its number, and whether it ends the execution.
    /// (0, false) without a stream or a record. Reads only.
    pub fn worker_end(&self, stream: Uuid) -> io::Result<(u64, bool)> {
        use pb::platform_event::Payload;

        let id = stream.to_string();
        let dir = self.dir.join(&id);
        if !identity::present(&dir)? {
            return Ok((0, false));
        }
        let mut firsts = Vec::new();
        for entry in fs::read_dir(&dir)? {
            firsts.extend(entry?.file_name().to_str().and_then(segment_first));
        }
        // Newest first: a crash can leave the newest segment without a record.
        firsts.sort_unstable_by(|a, b| b.cmp(a));
        for first in firsts {
            let mut last = None;
            each_record(&dir, &id, first, |event| last = Some(event))?;
            if let Some(event) = last {
                let ends = matches!(
                    event.payload,
                    Some(
                        Payload::ExecutionCompleted(_)
                            | Payload::ExecutionFailed(_)
                            | Payload::ExecutionCancelled(_)
                    )
                );
                return Ok((event.sequence, ends));
            }
        }
        Ok((0, false))
    }

    /// Which of these event ids the daemon streams hold. For the start only: it reads them all.
    pub fn held(&self, events: &[Uuid]) -> io::Result<BTreeSet<Uuid>> {
        let wanted: BTreeMap<String, Uuid> =
            events.iter().map(|id| (id.to_string(), *id)).collect();
        let mut held = BTreeSet::new();
        for (id, stream) in &self.streams {
            let name = id.to_string();
            let dir = self.dir.join(&name);
            for segment in &stream.segments {
                each_record(&dir, &name, segment.first, |event| {
                    held.extend(wanted.get(&event.event_id));
                })?;
            }
        }
        Ok(held)
    }
}

/// Calls `take` for each valid record of a segment, up to its end or its first bad one. A segment
/// that is not ours or not plain has none.
fn each_record(
    dir: &Path,
    stream: &str,
    first: u64,
    mut take: impl FnMut(Box<pb::PlatformEvent>),
) -> io::Result<()> {
    let path = dir.join(segment_name(first));
    let file = match open_segment(&path, OpenOptions::new().read(true)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut reader = BufReader::new(file);
    let mut next = first;
    while let Record::Event(event, _) = read_record(&mut reader, stream, next)? {
        take(event);
        next += 1;
    }
    Ok(())
}

/// The one place that counts used bytes, for the daemon's and the workers' streams
/// (docs/specs/WB-010-tasks.md 10.5). The percentage and `high` are over both counts. Its lock is
/// held only to read or change the two numbers, never over a read or a write of a file, so the
/// session asks it at any time.
pub struct Gauge {
    cap: u64,
    /// Bytes of the daemon streams, and of the worker streams.
    used: Mutex<(u64, u64)>,
    damaged: AtomicBool,
}

impl Gauge {
    fn new(cap: u64) -> Gauge {
        Gauge {
            cap,
            used: Mutex::default(),
            damaged: AtomicBool::new(false),
        }
    }

    fn used(&self) -> MutexGuard<'_, (u64, u64)> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What living workers may fill together with everything else.
    fn workers_limit(&self) -> u64 {
        self.cap - self.cap / RESERVE_PART
    }

    /// The daemon's own events: room while their bytes alone stay within the cap. Workers, living
    /// or dead, never stop them (10.5).
    fn take_daemon(&self, bytes: u64) -> io::Result<()> {
        let mut used = self.used();
        if used.0.saturating_add(bytes) > self.cap {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        used.0 = used.0.saturating_add(bytes);
        Ok(())
    }

    /// A worker's events. `capped`: the worker lives, so all bytes stay within cap minus reserve.
    fn take_worker(&self, bytes: u64, capped: bool) -> io::Result<()> {
        let mut used = self.used();
        let all = used.0.saturating_add(used.1).saturating_add(bytes);
        if capped && all > self.workers_limit() {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        used.1 = used.1.saturating_add(bytes);
        Ok(())
    }

    fn add_daemon(&self, bytes: u64) {
        let mut used = self.used();
        used.0 = used.0.saturating_add(bytes);
    }

    fn give_daemon(&self, bytes: u64) {
        let mut used = self.used();
        used.0 = used.0.saturating_sub(bytes);
    }

    fn add_worker(&self, bytes: u64) {
        let mut used = self.used();
        used.1 = used.1.saturating_add(bytes);
    }

    fn give_worker(&self, bytes: u64) {
        let mut used = self.used();
        used.1 = used.1.saturating_sub(bytes);
    }

    fn set_damaged(&self) {
        self.damaged.store(true, Ordering::Relaxed);
    }

    fn total(&self) -> u64 {
        let used = self.used();
        used.0.saturating_add(used.1)
    }

    /// At most 100.
    pub fn used_percent(&self) -> u32 {
        let percent = u128::from(self.total()) * 100 / u128::from(self.cap.max(1));
        u32::try_from(percent.min(100)).unwrap_or(100)
    }

    /// Above 80 percent of the cap.
    pub fn high(&self) -> bool {
        u128::from(self.total()) * 100 > u128::from(self.cap) * 80
    }

    /// A stream is damaged: it is kept and not sent.
    pub fn damaged(&self) -> bool {
        self.damaged.load(Ordering::Relaxed)
    }
}

/// `<parent>/<id>` with its `meta`, in one rename. A failure leaves nothing of it behind.
fn make_stream_dir(parent: &Path, id: &str, meta: &[u8]) -> io::Result<()> {
    // No UUID, so `load` does not see it before the rename.
    let new = parent.join(format!(".{id}.new"));
    DirBuilder::new().mode(0o700).create(&new)?;
    let dir = parent.join(id);
    let renamed = identity::write_file(&new, META, meta).and_then(|()| fs::rename(&new, &dir));
    if let Err(e) = renamed {
        let _ = fs::remove_dir_all(&new);
        return Err(e);
    }
    // A stream that may not last is taken back, so that the next try can make it.
    identity::sync_dir(parent).inspect_err(|_| {
        let _ = fs::remove_dir_all(&dir);
    })
}

/// The stream of one worker.
pub struct WorkerStream {
    dir: PathBuf,
    /// The stream id, which each of its events carries.
    id: String,
    gauge: Arc<Gauge>,
    segments: VecDeque<Segment>,
    segment_max: u64,
    last: u64,
    /// A failed write could not be cut back: no more events.
    closed: bool,
    disk: Disk,
}

impl WorkerStream {
    /// Directory and `meta` appear in one rename.
    pub fn create(spool: &Mutex<Spool>, stream: Uuid, worker: Uuid) -> io::Result<WorkerStream> {
        let spool = spool.lock().unwrap_or_else(PoisonError::into_inner);
        let id = stream.to_string();
        let dir = spool.dir.join(&id);
        // A rename onto an empty directory would replace it.
        if stream == spool.own || identity::present(&dir)? {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        spool.make_spool()?;
        let meta = serde_json::json!({
            "kind": "worker",
            "workerId": worker.to_string(),
            "lastSeq": 0,
            "ackedSeq": 0,
        });
        make_stream_dir(&spool.dir, &id, meta.to_string().as_bytes())?;
        Ok(WorkerStream {
            dir,
            id,
            gauge: spool.gauge(),
            segments: VecDeque::new(),
            segment_max: spool.segment_max,
            last: 0,
            closed: false,
            disk: spool.disk,
        })
    }

    /// All or nothing, one fsync, without the lock of `Spool`: it takes its bytes from `Gauge`.
    /// `StorageFull` when the room of living workers is used up.
    pub fn append(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()> {
        self.write(events, true)
    }

    /// The same without the cap. Only after the worker is dead.
    pub fn append_rest(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()> {
        self.write(events, false)
    }

    /// The events must carry this stream and the next numbers: anything else would read back as
    /// damage.
    fn write(&mut self, events: &[pb::PlatformEvent], capped: bool) -> io::Result<()> {
        if self.closed {
            return Err(damage());
        }
        if events.is_empty() {
            return Ok(());
        }
        let numbered = (self.last + 1..)
            .zip(events)
            .all(|(sequence, e)| e.sequence == sequence && e.stream_id == self.id);
        if !numbered {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let tail = self.segments.back().copied();
        let (plan, total) = plan(events, tail, self.segment_max)?;
        self.gauge.take_worker(total, capped)?;
        let (written, cut_failed) = write_plan(&self.dir, &plan, self.disk);
        self.closed |= cut_failed;
        if let Err(e) = written {
            if !cut_failed {
                self.gauge.give_worker(total);
            }
            return Err(e);
        }
        self.last += events.len() as u64;
        add_segments(&mut self.segments, plan);
        Ok(())
    }

    /// The number of the last written event.
    pub fn last(&self) -> u64 {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufRead as _;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use wb_proto::pb::{DaemonMessage, EventBatch, daemon_message};

    use super::*;
    use crate::identity::testing::TempDir;

    const NODE: Uuid = Uuid::from_u128(1);
    /// Streams of old processes, in the order of their age.
    const A: Uuid = Uuid::from_u128(0xa);
    const B: Uuid = Uuid::from_u128(0xb);
    /// The process that looks at what `A` left.
    const NEXT: Uuid = Uuid::from_u128(0x99);

    fn event(bytes: usize) -> pb::PlatformEvent {
        pb::PlatformEvent {
            organization_id: "o".repeat(bytes),
            ..Default::default()
        }
    }

    fn open(data: &Path, own: Uuid) -> Spool {
        Spool::open(data, NODE, own, u64::MAX).ok().unwrap().0
    }

    /// A process of the stream `own`, with `per` records in each segment.
    fn writer(data: &Path, own: Uuid, per: u64) -> Spool {
        let mut spool = open(data, own);
        // A record of `event(8)` and its stream id is this long, up to number 127.
        spool.segment_max = per * record_len();
        spool
    }

    fn record_len() -> u64 {
        let mut one = event(8);
        one.stream_id = A.to_string();
        one.sequence = 1;
        (HEADER + one.encoded_len()) as u64
    }

    fn write(data: &Path, own: Uuid, count: usize, per: u64) {
        let mut spool = writer(data, own, per);
        for _ in 0..count {
            spool.append(vec![event(8)]).unwrap();
        }
    }

    fn dir(data: &Path, stream: Uuid) -> PathBuf {
        data.join("spool").join(stream.to_string())
    }

    fn segment(data: &Path, stream: Uuid, first: u64) -> PathBuf {
        dir(data, stream).join(segment_name(first))
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir).map_or_else(
            |_| Vec::new(),
            |entries| {
                entries
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect()
            },
        );
        names.sort();
        names
    }

    fn numbers(events: &[pb::PlatformEvent]) -> Vec<u64> {
        events.iter().map(|e| e.sequence).collect()
    }

    /// Takes batch after batch without acknowledging, as far as the stream goes.
    fn readable(spool: &mut Spool, stream: Uuid) -> Vec<u64> {
        let mut all = Vec::new();
        loop {
            let events = spool.batch(stream);
            let Some(last) = events.last().map(|e| e.sequence) else {
                return all;
            };
            all.extend(numbers(&events));
            if let Some(s) = spool.streams.get_mut(&stream) {
                s.acked = last;
            }
        }
    }

    #[test]
    fn crc32_gives_the_known_value() {
        assert_eq!(crc32([b"1234", b"56789"]), 0xcbf4_3926);
    }

    #[test]
    fn what_one_process_appends_the_next_one_reads_in_order() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let (mut spool, moved) = Spool::open(data, NODE, A, u64::MAX).ok().unwrap();
        assert!(moved.is_none());
        assert!(
            !data.join("spool").exists(),
            "nothing before the first event"
        );
        spool.append(Vec::new()).unwrap();
        assert!(!data.join("spool").exists());
        spool.append(vec![event(1), event(2), event(3)]).unwrap();
        spool.append(vec![event(4), event(5)]).unwrap();
        assert_eq!(spool.position(A), (5, 0));
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o7777;
        assert_eq!(mode(&data.join("spool")), 0o700);
        assert_eq!(mode(&dir(data, A)), 0o700);
        assert_eq!(mode(&segment(data, A, 1)), 0o600);
        assert_eq!(mode(&data.join("spool/node_id")), 0o600);
        let node_id = fs::read_to_string(data.join("spool/node_id")).unwrap();
        assert_eq!(node_id, NODE.to_string());
        drop(spool);

        let mut spool = open(data, NEXT);
        assert_eq!(spool.declared(), [(A, 5)]);
        assert!(!spool.all_stored());
        let events = spool.batch(A);
        assert_eq!(numbers(&events), [1, 2, 3, 4, 5]);
        assert!(events.iter().all(|e| e.stream_id == A.to_string()));
        let sizes: Vec<usize> = events.iter().map(|e| e.organization_id.len()).collect();
        assert_eq!(sizes, [1, 2, 3, 4, 5]);
        // Until an acknowledgement, the same again.
        assert_eq!(numbers(&spool.batch(A)), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_file_cut_at_every_byte_of_the_last_record_keeps_the_earlier_ones() {
        let tmp = TempDir::new();
        let data = tmp.path();
        write(data, A, 3, 10);
        let path = segment(data, A, 1);
        let whole = fs::read(&path).unwrap();
        let two = 2 * record_len() as usize;
        assert_eq!(whole.len(), two + record_len() as usize);
        let mut cuts: Vec<Vec<u8>> = (two + 1..whole.len())
            .map(|n| whole[..n].to_vec())
            .collect();
        // The length of the file is on disk and the content is not.
        for zeros in [1, 7, 8, 9, 200] {
            cuts.push([&whole[..two], &vec![0; zeros]].concat());
        }
        for (case, cut) in cuts.iter().enumerate() {
            fs::write(&path, cut).unwrap();
            let mut spool = open(data, NEXT);
            assert_eq!(spool.declared(), [(A, 2)], "case {case}");
            assert_eq!(numbers(&spool.batch(A)), [1, 2], "case {case}");
            assert!(!spool.gauge().damaged(), "case {case}");
            assert_eq!(fs::read(&path).unwrap(), whole[..two], "case {case}");
            assert_eq!(spool.gauge().total(), two as u64, "case {case}");
        }
        // Cut inside the first record: nothing is left, and no directory.
        fs::write(&path, &whole[..5]).unwrap();
        let spool = open(data, NEXT);
        assert!(spool.declared().is_empty() && spool.all_stored() && !spool.gauge().damaged());
        assert!(!dir(data, A).exists());
    }

    #[test]
    fn a_bad_record_is_damage_and_nothing_is_cut_or_deleted() {
        let tmp = TempDir::new();
        let other = tmp.path().join("other");
        fs::create_dir(&other).unwrap();
        write(&other, B, 3, 10);
        let of_b = fs::read(segment(&other, B, 1)).unwrap();
        let one = record_len() as usize;
        for case in [
            "crc",
            "len",
            "another stream",
            "number",
            "zeros then not",
            "not a record",
        ] {
            let data = tmp.path().join(case);
            fs::create_dir(&data).unwrap();
            write(&data, A, 3, 10);
            let path = segment(&data, A, 1);
            let mut bytes = fs::read(&path).unwrap();
            match case {
                "crc" => bytes[one + HEADER + 3] ^= 1,
                "len" => bytes[one..one + 4].copy_from_slice(&70_000u32.to_le_bytes()),
                "another stream" => bytes[one..2 * one].copy_from_slice(&of_b[one..2 * one]),
                "number" => bytes.copy_within(0..one, one),
                "zeros then not" => bytes[one..one + HEADER].fill(0),
                _ => {
                    let junk = [0xff; 8];
                    let len = 8u32.to_le_bytes();
                    let crc = crc32([&len, &junk]).to_le_bytes();
                    bytes.truncate(one);
                    bytes.extend([&len[..], &crc, &junk].concat());
                }
            }
            fs::write(&path, &bytes).unwrap();
            let mut spool = open(&data, NEXT);
            assert!(spool.gauge().damaged(), "{case}");
            assert_eq!(readable(&mut spool, A), [1], "{case}");
            spool.ack(A, 1);
            assert!(!spool.all_stored(), "{case}");
            assert_eq!(fs::read(&path).unwrap(), bytes, "{case}");
            drop(spool);
            // The same at the next start.
            let mut spool = open(&data, NEXT);
            assert_eq!(readable(&mut spool, A), [1], "{case}");
            assert_eq!(fs::read(&path).unwrap(), bytes, "{case}");
        }
    }

    #[test]
    fn damage_before_the_last_segment_is_found_while_sending() {
        let tmp = TempDir::new();
        for case in ["missing", "cut", "crc", "zeros", "longer"] {
            let data = tmp.path().join(case);
            fs::create_dir(&data).unwrap();
            write(&data, A, 4, 1);
            let path = segment(&data, A, 2);
            let mut bytes = fs::read(&path).unwrap();
            match case {
                "missing" => fs::remove_file(&path).unwrap(),
                "cut" => bytes.truncate(bytes.len() - 1),
                "crc" => bytes[HEADER] ^= 1,
                "zeros" => bytes.fill(0),
                // Holds what was written, and more.
                _ => bytes.extend_from_slice(b"junk"),
            }
            if case != "missing" {
                fs::write(&path, &bytes).unwrap();
            }
            let mut spool = open(&data, NEXT);
            assert!(
                !spool.gauge().damaged(),
                "{case}: only the last segment is read"
            );
            assert_eq!(spool.declared(), [(A, 4)], "{case}");
            let sent = numbers(&spool.batch(A));
            if case == "longer" {
                assert_eq!(sent, [1, 2, 3, 4], "{case}");
            } else {
                assert_eq!(sent, [1], "{case}");
            }
            spool.ack(A, *sent.last().unwrap());
            assert!(spool.gauge().damaged(), "{case}");
            assert!(spool.batch(A).is_empty(), "{case}");
            assert!(!spool.all_stored(), "{case}");
            if case != "missing" {
                assert_eq!(fs::read(&path).unwrap(), bytes, "{case}");
            }
            for first in [3, 4] {
                assert!(segment(&data, A, first).exists(), "{case}: {first}");
            }
        }
    }

    /// Three segments with two, two and one record.
    fn three_segments(data: &Path) -> Vec<String> {
        write(data, A, 5, 2);
        let names = names(&dir(data, A));
        assert_eq!(names, [1, 3, 5].map(segment_name));
        names
    }

    #[test]
    fn an_ack_deletes_only_the_segments_that_it_covers() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let all = three_segments(data);
        let mut spool = open(data, NEXT);
        for (upto, left) in [(0, 0), (1, 0), (2, 1), (3, 1), (4, 2)] {
            spool.ack(A, upto);
            assert_eq!(names(&dir(data, A)), all[left..], "ack {upto}");
        }
        // Never more than is written.
        spool.ack(A, 99);
        assert!(!dir(data, A).exists());
        assert!(spool.all_stored() && !spool.gauge().damaged());
    }

    /// The process of the stream that is being written keeps its numbers.
    #[test]
    fn the_own_stream_goes_on_after_everything_was_deleted() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mut spool = writer(data, A, 2);
        spool.append(vec![event(8), event(8), event(8)]).unwrap();
        spool.ack(A, 3);
        assert!(dir(data, A).exists() && names(&dir(data, A)).is_empty());
        spool.append(vec![event(8)]).unwrap();
        assert_eq!(names(&dir(data, A)), [segment_name(4)]);
        assert_eq!(numbers(&spool.batch(A)), [4]);
        assert!(spool.declared().is_empty(), "the own stream is not named");
    }

    #[test]
    fn a_delete_cut_after_each_step_sends_only_duplicates() {
        let tmp = TempDir::new();
        for deleted in 0..=3usize {
            let data = tmp.path().join(deleted.to_string());
            fs::create_dir(&data).unwrap();
            for name in &three_segments(&data)[..deleted] {
                fs::remove_file(dir(&data, A).join(name)).unwrap();
            }
            let mut spool = open(&data, NEXT);
            let from = [1, 3, 5, 6][deleted];
            assert_eq!(readable(&mut spool, A), (from..=5).collect::<Vec<_>>());
            assert!(!spool.gauge().damaged(), "{deleted}");
            assert_eq!(dir(&data, A).exists(), deleted < 3, "{deleted}");
        }
    }

    #[test]
    fn a_foreign_file_is_never_deleted_and_keeps_its_directory() {
        let tmp = TempDir::new();
        let data = tmp.path();
        write(data, A, 3, 2);
        let foreign = [
            "1.seg",
            "00000000000000000001.seg.bak",
            "00000000000000000000.seg",
            "04611686018427387905.seg",
            "18446744073709551615.seg",
            "notes",
        ];
        for name in foreign {
            fs::write(dir(data, A).join(name), name).unwrap();
        }
        let upper = data.join("spool").join(B.to_string().to_uppercase());
        fs::create_dir(&upper).unwrap();
        fs::write(data.join("spool/marker"), "mine").unwrap();

        let mut spool = open(data, NEXT);
        assert_eq!(readable(&mut spool, A), [1, 2, 3]);
        spool.ack(A, 3);
        let mut left: Vec<String> = foreign.iter().map(|n| (*n).to_owned()).collect();
        left.sort();
        assert_eq!(names(&dir(data, A)), left);
        assert!(spool.all_stored() && !spool.gauge().damaged());
        let spool = open(data, NEXT);
        assert!(spool.declared().is_empty() && spool.all_stored() && !spool.gauge().damaged());
        assert_eq!(names(&dir(data, A)), left);
        assert!(upper.exists() && data.join("spool/marker").exists());
    }

    #[test]
    fn a_segment_that_is_a_link_a_fifo_or_open_to_others_is_damage() {
        let tmp = TempDir::new();
        for case in ["link", "fifo", "0644", "0400"] {
            for last in [true, false] {
                let data = tmp.path().join(format!("{case}-{last}"));
                fs::create_dir(&data).unwrap();
                write(&data, A, 3, 1);
                let number = if last { 3 } else { 2 };
                let path = segment(&data, A, number);
                let elsewhere = data.join("elsewhere");
                let content = fs::read(&path).unwrap();
                match case {
                    "link" => {
                        // A good record behind the link: it is still not read.
                        fs::rename(&path, &elsewhere).unwrap();
                        symlink(&elsewhere, &path).unwrap();
                    }
                    "fifo" => {
                        fs::remove_file(&path).unwrap();
                        let mut made = Command::new("mkfifo");
                        made.args(["-m", "600"]).arg(&path);
                        assert!(made.status().unwrap().success());
                    }
                    mode => {
                        let mode = u32::from_str_radix(mode, 8).unwrap();
                        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
                    }
                }
                let mut spool = open(&data, NEXT);
                let sent = readable(&mut spool, A);
                assert_eq!(sent, (1..number).collect::<Vec<_>>(), "{case} {last}");
                assert!(
                    spool.gauge().damaged() && !spool.all_stored(),
                    "{case} {last}"
                );
                spool.ack(A, 3);
                assert!(fs::symlink_metadata(&path).is_ok(), "{case} {last}");
                if case == "link" {
                    assert_eq!(fs::read(&elsewhere).unwrap(), content, "{case} {last}");
                }
            }
        }
    }

    /// Acknowledged without being read in this process: still not deleted.
    #[test]
    fn a_segment_that_is_damaged_is_not_deleted_by_an_ack_that_passes_over_it() {
        let tmp = TempDir::new();
        let data = tmp.path();
        write(data, A, 3, 1);
        fs::write(segment(data, A, 2), b"not a record at all").unwrap();
        let mut spool = open(data, NEXT);
        spool.ack(A, 3);
        assert_eq!(names(&dir(data, A)), [2, 3].map(segment_name));
        assert!(spool.gauge().damaged());
    }

    #[test]
    fn a_stream_directory_that_is_a_link_or_open_to_others_is_damage() {
        let tmp = TempDir::new();
        for case in ["link", "open", "a file"] {
            let data = tmp.path().join(case);
            fs::create_dir(&data).unwrap();
            write(&data, A, 2, 1);
            let elsewhere = data.join("elsewhere");
            match case {
                "link" => {
                    fs::rename(dir(&data, A), &elsewhere).unwrap();
                    symlink(&elsewhere, dir(&data, A)).unwrap();
                }
                "open" => {
                    let mode = fs::Permissions::from_mode(0o750);
                    fs::set_permissions(dir(&data, A), mode).unwrap();
                }
                _ => {
                    fs::rename(dir(&data, A), &elsewhere).unwrap();
                    fs::write(dir(&data, A), "a file").unwrap();
                }
            }
            let mut spool = open(&data, NEXT);
            assert!(spool.declared().is_empty(), "{case}");
            assert!(spool.batch(A).is_empty(), "{case}");
            spool.ack(A, 9);
            assert!(spool.gauge().damaged() && !spool.all_stored(), "{case}");
            let kept = if case == "open" {
                dir(&data, A)
            } else {
                elsewhere
            };
            assert_eq!(names(&kept), [1, 2].map(segment_name), "{case}");
        }
    }

    /// Every file below `dir`, with its content.
    fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = Vec::new();
        for name in names(dir) {
            let path = dir.join(name);
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                all.push((path.clone(), Vec::new()));
                all.extend(tree(&path));
            } else if meta.is_file() {
                all.push((path.clone(), fs::read(&path).unwrap()));
            } else {
                all.push((path, b"neither".to_vec()));
            }
        }
        all
    }

    #[test]
    fn a_spool_of_another_node_is_moved_aside_and_a_new_one_is_made() {
        let tmp = TempDir::new();
        let data = tmp.path();
        write(data, A, 2, 10);
        let before = tree(&data.join("spool"));
        let other = Uuid::from_u128(2);
        let (mut spool, moved) = Spool::open(data, other, NEXT, u64::MAX).ok().unwrap();
        assert_eq!(moved, Some("the spool of another node was moved aside"));
        assert!(spool.declared().is_empty());
        assert!(!data.join("spool").exists());
        let aside = data.join(format!("spool-{NODE}"));
        let after = tree(&aside);
        assert_eq!(after.len(), before.len());
        assert!(after.iter().zip(&before).all(|(a, b)| a.1 == b.1));

        // Cut after the rename: the next start finds no spool and the first event makes one.
        spool.append(vec![event(8)]).unwrap();
        let node_id = fs::read_to_string(data.join("spool/node_id")).unwrap();
        assert_eq!(node_id, other.to_string());
        let (_, moved) = Spool::open(data, other, B, u64::MAX).ok().unwrap();
        assert!(moved.is_none());
        assert_eq!(tree(&aside), after);
    }

    #[test]
    fn a_node_id_that_cannot_be_trusted_or_a_taken_target_changes_nothing() {
        let tmp = TempDir::new();
        for case in [
            "up",
            "empty",
            "link",
            "fifo",
            "missing",
            "target is a dangling link",
            "target is a directory",
        ] {
            let data = tmp.path().join(case);
            fs::create_dir(&data).unwrap();
            write(&data, A, 2, 10);
            let id = data.join("spool/node_id");
            let target = data.join(format!("spool-{NODE}"));
            let mut node = Uuid::from_u128(2);
            match case {
                "up" => fs::write(&id, "../../outside").unwrap(),
                "empty" => fs::write(&id, "").unwrap(),
                "link" => {
                    fs::rename(&id, data.join("id")).unwrap();
                    symlink(data.join("id"), &id).unwrap();
                    node = NODE;
                }
                "fifo" => {
                    fs::remove_file(&id).unwrap();
                    assert!(Command::new("mkfifo").arg(&id).status().unwrap().success());
                }
                "missing" => {
                    fs::remove_file(&id).unwrap();
                    node = NODE;
                }
                "target is a dangling link" => symlink(data.join("nowhere"), &target).unwrap(),
                _ => fs::create_dir(&target).unwrap(),
            }
            let before = tree(&data);
            let result = Spool::open(&data, node, NEXT, u64::MAX);
            let Err(Failure::Failed(why)) = result else {
                panic!("{case}");
            };
            let taken = why.ends_with("the target exists");
            assert_eq!(taken, case.starts_with("target"), "{case}: {why}");
            assert_eq!(tree(&data), before, "{case}");
        }
        // No streams: nothing to lose, and the first event writes the node.
        let data = tmp.path().join("marker only");
        fs::create_dir_all(data.join("spool")).unwrap();
        fs::write(data.join("spool/marker"), "").unwrap();
        let mut spool = open(&data, A);
        spool.append(vec![event(8)]).unwrap();
        assert!(data.join("spool/node_id").exists() && data.join("spool/marker").exists());
    }

    #[test]
    fn a_full_spool_refuses_the_whole_append_and_leaves_no_gap() {
        let tmp = TempDir::new();
        let data = tmp.path();
        write(data, A, 2, 10);
        let mut spool = Spool::open(data, NODE, B, 5 * record_len()).ok().unwrap().0;
        spool.segment_max = 2 * record_len();
        spool.append(vec![event(8), event(8)]).unwrap();
        assert_eq!(
            (spool.gauge().used_percent(), spool.gauge().high()),
            (80, false)
        );
        let before = tree(data);
        // One fits, two do not.
        let full = spool.append(vec![event(8), event(8)]).unwrap_err();
        assert_eq!(full.kind(), io::ErrorKind::StorageFull);
        assert_eq!(tree(data), before);
        assert_eq!(spool.position(B), (2, 0));
        spool.append(vec![event(8)]).unwrap();
        assert_eq!(
            (spool.gauge().used_percent(), spool.gauge().high()),
            (100, true)
        );
        assert!(spool.append(vec![event(8)]).is_err());
        // Sending and deleting go on, and make room.
        assert_eq!(numbers(&spool.batch(A)), [1, 2]);
        spool.ack(A, 2);
        spool.append(vec![event(8), event(8)]).unwrap();
        assert_eq!(readable(&mut spool, B), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_write_that_fails_is_cut_back_and_uses_no_number() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mut spool = writer(data, A, 2);
        spool.append(vec![event(8)]).unwrap();
        let before = fs::read(segment(data, A, 1)).unwrap();
        // Numbers 2 goes into the first segment, 3 and 4 into a second, 5 into a third.
        fs::create_dir(segment(data, A, 5)).unwrap();
        let four = vec![event(8), event(8), event(8), event(8)];
        assert!(spool.append(four.clone()).is_err());
        assert_eq!(spool.position(A), (1, 0));
        assert_eq!(fs::read(segment(data, A, 1)).unwrap(), before);
        assert!(!segment(data, A, 3).exists());
        fs::remove_dir(segment(data, A, 5)).unwrap();
        spool.append(four).unwrap();
        assert_eq!(readable(&mut spool, A), [1, 2, 3, 4, 5]);
    }

    /// Its numbers after the damage are unknown: none is given again.
    #[test]
    fn a_damaged_own_stream_takes_no_more_events() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mut spool = writer(data, A, 1);
        spool.append(vec![event(8), event(8)]).unwrap();
        fs::write(segment(data, A, 1), b"not a record at all").unwrap();
        spool.ack(A, 1);
        assert!(spool.gauge().damaged());
        let before = tree(data);
        assert!(spool.append(vec![event(8)]).is_err());
        assert_eq!(tree(data), before);
    }

    #[test]
    fn no_stream_directory_is_made_before_node_id() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mut spool = open(data, A);
        // The temporary name of `node_id` is taken: it cannot be written.
        fs::create_dir_all(data.join("spool/.node_id.tmp")).unwrap();
        assert!(spool.append(vec![event(8)]).is_err());
        assert!(!dir(data, A).exists());
    }

    #[test]
    fn a_failed_fsync_is_cut_back_and_uses_no_number() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mut spool = writer(data, A, 2);
        spool.append(vec![event(8)]).unwrap();
        let before = fs::read(segment(data, A, 1)).unwrap();
        // Of the second segment of the call: the first one is written and durable by then.
        spool.disk.before_sync = Some(|path| {
            if path.ends_with(segment_name(3)) {
                Err(io::Error::other("injected"))
            } else {
                Ok(())
            }
        });
        assert!(spool.append(vec![event(8), event(8)]).is_err());
        assert_eq!(spool.position(A), (1, 0));
        assert_eq!(fs::read(segment(data, A, 1)).unwrap(), before);
        assert!(!segment(data, A, 3).exists());
        spool.disk.before_sync = None;
        spool.append(vec![event(8), event(8)]).unwrap();
        assert_eq!(readable(&mut spool, A), [1, 2, 3]);
    }

    /// What could not be cut back stays: nothing is written behind it, and no number is reused.
    #[test]
    fn a_cut_back_that_fails_closes_the_stream() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mut spool = writer(data, A, 10);
        spool.append(vec![event(8)]).unwrap();
        // The segment turns read-only under the write, then `fsync` fails.
        spool.disk.before_sync = Some(|path| {
            fs::set_permissions(path, fs::Permissions::from_mode(0o400))?;
            Err(io::Error::other("injected"))
        });
        assert!(spool.append(vec![event(8)]).is_err());
        spool.disk.before_sync = None;
        let path = segment(data, A, 1);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let left = fs::read(&path).unwrap();
        assert!(spool.append(vec![event(8)]).is_err());
        assert_eq!(fs::read(&path).unwrap(), left);
        assert_eq!(numbers(&spool.batch(A)), [1], "not what failed");
        drop(spool);
        // The next process sends what is in the file, under the numbers that it has there.
        assert_eq!(readable(&mut open(data, NEXT), A), [1, 2]);
    }

    #[test]
    fn a_segment_name_counts_from_1_to_2_to_the_62() {
        let top = 1u64 << 62;
        for first in [1, top] {
            assert_eq!(segment_first(&segment_name(first)), Some(first));
        }
        for first in [0, top + 1, u64::MAX] {
            assert_eq!(segment_first(&segment_name(first)), None, "{first}");
        }
    }

    /// Removed, but the removal not durable: it could come back and give one number two events.
    #[test]
    fn a_new_segment_whose_removal_cannot_be_synced_closes_the_stream() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mut spool = writer(data, A, 1);
        spool.append(vec![event(8)]).unwrap();
        // The directory can be written and not opened: `remove_file` works, its `fsync` not.
        spool.disk.before_sync = Some(|path| {
            let mode = fs::Permissions::from_mode(0o300);
            fs::set_permissions(path.parent().unwrap(), mode)?;
            Err(io::Error::other("injected"))
        });
        assert!(spool.append(vec![event(8)]).is_err());
        spool.disk.before_sync = None;
        fs::set_permissions(dir(data, A), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!segment(data, A, 2).exists());
        assert!(spool.append(vec![event(8)]).is_err());
    }

    #[test]
    fn a_deleted_segment_is_forgotten_also_when_the_directory_cannot_be_synced() {
        let tmp = TempDir::new();
        let data = tmp.path();
        write(data, A, 3, 1);
        let mut spool = open(data, NEXT);
        let mode = |mode| fs::set_permissions(dir(data, A), fs::Permissions::from_mode(mode));
        mode(0o300).unwrap();
        spool.ack(A, 1);
        mode(0o700).unwrap();
        assert_eq!(names(&dir(data, A)), [2, 3].map(segment_name));
        assert_eq!(spool.gauge().total(), 2 * record_len());
        spool.ack(A, 2);
        assert_eq!(names(&dir(data, A)), [segment_name(3)]);
        assert!(!spool.gauge().damaged());
    }

    /// `count` old streams of one event each, written without `append` and its `fsync`s.
    fn old_streams(data: &Path, count: u128) {
        let spool = data.join("spool");
        let private = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        fs::create_dir(&spool).unwrap();
        private(&spool, 0o700);
        fs::write(spool.join("node_id"), NODE.to_string()).unwrap();
        for n in 1..=count {
            let id = Uuid::from_u128(n);
            fs::create_dir(dir(data, id)).unwrap();
            private(&dir(data, id), 0o700);
            let one = pb::PlatformEvent {
                stream_id: id.to_string(),
                sequence: 1,
                ..Default::default()
            };
            let payload = one.encode_to_vec();
            let len = u32::try_from(payload.len()).unwrap().to_le_bytes();
            let crc = crc32([&len, &payload]).to_le_bytes();
            let path = segment(data, id, 1);
            fs::write(&path, [&len[..], &crc, &payload].concat()).unwrap();
            private(&path, 0o600);
        }
    }

    #[test]
    fn at_most_the_1000_oldest_streams_are_declared() {
        let tmp = TempDir::new();
        let data = tmp.path();
        old_streams(data, 1_001);
        // An own stream outside of them: `NEXT` is one of the numbers.
        let mut spool = open(data, Uuid::from_u128(u128::MAX));
        let declared = |spool: &Spool| -> Vec<u128> {
            spool.declared().iter().map(|d| d.0.as_u128()).collect()
        };
        assert_eq!(declared(&spool), (1..=1_000).collect::<Vec<_>>());
        assert!(!spool.gauge().damaged());
        // The last one follows when there is room.
        spool.ack(Uuid::from_u128(1), 1);
        assert_eq!(declared(&spool), (2..=1_001).collect::<Vec<_>>());
    }

    #[test]
    fn an_event_above_the_record_limit_is_refused() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mut spool = open(data, A);
        let largest = (0..)
            .map(|less| {
                let mut e = event(RECORD_MAX - less);
                e.stream_id = A.to_string();
                e.sequence = 1;
                (RECORD_MAX - less, e.encoded_len())
            })
            .find(|(_, len)| *len <= RECORD_MAX)
            .unwrap();
        assert_eq!(largest.1, RECORD_MAX);
        let refused = spool.append(vec![event(8), event(largest.0 + 1)]);
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(
            !data.join("spool").exists(),
            "nothing of the call is written"
        );
        spool.append(vec![event(largest.0)]).unwrap();
        // And it goes in a batch: exactly the message limit of the server.
        let events = spool.batch(A);
        assert_eq!(message_len(events), 65_544);
    }

    fn message_len(events: Vec<pb::PlatformEvent>) -> usize {
        let body = daemon_message::Body::EventBatch(EventBatch { events });
        DaemonMessage { body: Some(body) }.encoded_len()
    }

    #[test]
    fn a_batch_holds_at_most_500_events_and_fits_the_message_limit() {
        let tmp = TempDir::new();
        let data = tmp.path();
        open(data, A).append(vec![event(1); 1_001]).unwrap();
        open(data, B).append(vec![event(20_000); 8]).unwrap();
        let mut spool = open(data, NEXT);
        for want in [500, 500, 1] {
            let events = spool.batch(A);
            assert_eq!(events.len(), want);
            assert!(message_len(events.clone()) <= 65_544);
            spool.ack(A, events.last().unwrap().sequence);
        }
        for want in [[1, 2, 3], [4, 5, 6]] {
            let events = spool.batch(B);
            assert_eq!(numbers(&events), want);
            assert!(message_len(events) <= 65_544);
            spool.ack(B, want[2]);
        }
        assert_eq!(numbers(&spool.batch(B)), [7, 8]);
        // An acknowledgement in the middle of a batch: from the next number.
        spool.ack(B, 7);
        assert_eq!(numbers(&spool.batch(B)), [8]);
    }

    /// Run by the test below, in a process of its own that is killed while it writes.
    #[test]
    fn the_writer_that_is_killed() {
        let Some(data) = std::env::var_os("SPOOL_KILL_DIR") else {
            return;
        };
        let mut spool = open(Path::new(&data), A);
        spool.segment_max = 4_096;
        loop {
            spool.append(vec![event(8), event(700), event(8)]).unwrap();
            println!("committed {}", spool.position(A).0);
        }
    }

    #[test]
    fn a_writer_that_is_killed_leaves_every_event_that_it_committed() {
        for round in 0..5 {
            let tmp = TempDir::new();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "spool::tests::the_writer_that_is_killed"])
                .args(["--nocapture", "--test-threads=1"])
                .env("SPOOL_KILL_DIR", tmp.path())
                .stdout(Stdio::piped())
                // A writer that panics says why here.
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // Open until the writer is dead: else it dies of a closed pipe, between two writes.
            let mut lines = io::BufReader::new(child.stdout.take().unwrap()).lines();
            let mut said = Vec::new();
            let committed = lines.by_ref().map(Result::unwrap).find_map(|line| {
                let last = line.rsplit_once("committed ");
                let Some(last) = last.and_then(|(_, n)| n.parse::<u64>().ok()) else {
                    said.push(line);
                    return None;
                };
                (last >= 60 + 33 * round).then_some(last)
            });
            let ended = |writer: Child| {
                let out = writer.wait_with_output().unwrap();
                let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
                let why = format!("round {round}: {}, stderr: {stderr:?}", out.status);
                (out.status, why)
            };
            let Some(committed) = committed else {
                panic!("the writer ended: {}, stdout: {said:?}", ended(child).1);
            };
            // A different moment of the next writes in each round.
            std::thread::sleep(Duration::from_millis(3 * round));
            child.kill().unwrap();
            let (status, why) = ended(child);
            assert_eq!(status.signal(), Some(9), "{why}");
            drop(lines);

            let mut spool = open(tmp.path(), NEXT);
            assert!(!spool.gauge().damaged(), "{why}");
            let all = readable(&mut spool, A);
            let last = *all.last().unwrap();
            assert!(last >= committed, "{last} < {committed}, {why}");
            assert_eq!(all, (1..=last).collect::<Vec<_>>(), "{why}");
        }
    }

    const WORKER: Uuid = Uuid::from_u128(0x7);
    const W1: Uuid = Uuid::from_u128(0x71);
    const W2: Uuid = Uuid::from_u128(0x72);

    /// The next `count` events of a worker's stream, as the worker numbers them.
    fn numbered(stream: &WorkerStream, count: u64, bytes: usize) -> Vec<pb::PlatformEvent> {
        (stream.last() + 1..=stream.last() + count)
            .map(|sequence| {
                let mut event = event(bytes);
                event.stream_id.clone_from(&stream.id);
                event.sequence = sequence;
                event
            })
            .collect()
    }

    fn shared(data: &Path, cap: u64) -> Mutex<Spool> {
        Mutex::new(Spool::open(data, NODE, A, cap).ok().unwrap().0)
    }

    fn bytes_on_disk(data: &Path) -> u64 {
        tree(data)
            .iter()
            .filter(|(path, _)| path.extension().is_some_and(|e| e == "seg"))
            .map(|(_, bytes)| bytes.len() as u64)
            .sum()
    }

    #[test]
    fn a_worker_stream_appears_with_its_meta_and_takes_only_its_next_numbers() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let spool = shared(data, u64::MAX);
        let mut stream = WorkerStream::create(&spool, W1, WORKER).unwrap();
        let meta: serde_json::Value =
            serde_json::from_slice(&fs::read(dir(data, W1).join("meta")).unwrap()).unwrap();
        assert_eq!(
            meta,
            serde_json::json!({"kind": "worker", "workerId": WORKER.to_string(),
                "lastSeq": 0, "ackedSeq": 0})
        );
        assert_eq!(names(&dir(data, W1)), ["meta"]);
        assert!(names(&data.join("spool")).contains(&"node_id".to_owned()));
        for taken in [W1, A] {
            let again = WorkerStream::create(&spool, taken, WORKER).err().unwrap();
            assert_eq!(again.kind(), io::ErrorKind::AlreadyExists, "{taken}");
        }

        stream.append(&numbered(&stream, 2, 8)).unwrap();
        stream.append(&[]).unwrap();
        assert_eq!(stream.last(), 2);
        let before = tree(data);
        let mut gap = numbered(&stream, 2, 8);
        gap.remove(0);
        let mut foreign = numbered(&stream, 1, 8);
        foreign[0].stream_id = W2.to_string();
        let large = numbered(&stream, 1, RECORD_MAX);
        for bad in [gap, foreign, large] {
            let why = stream.append_rest(&bad).unwrap_err();
            assert_eq!(why.kind(), io::ErrorKind::InvalidInput);
        }
        assert_eq!(tree(data), before);
        assert_eq!(spool.lock().unwrap().gauge().total(), bytes_on_disk(data));

        // More than one segment.
        stream.segment_max = 1;
        stream.append(&numbered(&stream, 2, 8)).unwrap();
        assert_eq!(names(&dir(data, W1)).len(), 4);
        assert_eq!(spool.lock().unwrap().worker_end(W1).unwrap(), (4, false));
    }

    #[test]
    fn a_failed_write_of_a_worker_stream_is_cut_back_and_gives_its_bytes_back() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let spool = shared(data, u64::MAX);
        let mut stream = WorkerStream::create(&spool, W1, WORKER).unwrap();
        stream.append(&numbered(&stream, 1, 8)).unwrap();
        let (before, counted) = (tree(data), spool.lock().unwrap().gauge().total());
        stream.disk.before_sync = Some(|_| Err(io::ErrorKind::QuotaExceeded.into()));
        let why = stream.append(&numbered(&stream, 1, 8)).unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::QuotaExceeded);
        assert_eq!((stream.last(), tree(data)), (1, before));
        assert_eq!(spool.lock().unwrap().gauge().total(), counted);
        stream.disk.before_sync = None;
        stream.append(&numbered(&stream, 1, 8)).unwrap();
        assert_eq!(stream.last(), 2);
    }

    #[test]
    fn living_workers_together_stop_at_the_cap_minus_the_reserve() {
        let tmp = TempDir::new();
        let cap = 64 * 1024;
        let spool = shared(tmp.path(), cap);
        let limit = cap - cap / 64;
        let streams = [W1, W2].map(|id| WorkerStream::create(&spool, id, WORKER).unwrap());
        let filled: Vec<WorkerStream> = std::thread::scope(|scope| {
            let threads = streams.map(|mut stream| {
                scope.spawn(move || {
                    for _ in 0..1_000 {
                        let next = numbered(&stream, 1, 500);
                        if let Err(e) = stream.append(&next) {
                            assert_eq!(e.kind(), io::ErrorKind::StorageFull);
                            return stream;
                        }
                    }
                    panic!("no bound");
                })
            });
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let gauge = spool.lock().unwrap().gauge();
        assert_eq!(gauge.total(), bytes_on_disk(tmp.path()));
        // Full, and not by one record more: a record is above 500 bytes and below 600.
        assert!(
            gauge.total() <= limit && gauge.total() > limit - 600,
            "{}",
            gauge.total()
        );
        assert!(filled.iter().all(|s| s.last() > 0));
    }

    /// The case of 10.5: an own backlog, living workers at their limit, dying workers above it.
    #[test]
    fn neither_living_nor_dead_workers_stop_the_daemons_events() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let cap = 64 * 1024;
        let spool = shared(data, cap);
        // The backlog of the daemon's own stream.
        let own = 6;
        for _ in 0..own {
            spool.lock().unwrap().append(vec![event(1_000)]).unwrap();
        }
        let mut stream = WorkerStream::create(&spool, W1, WORKER).unwrap();
        let rest = numbered(&stream, 40, 2_000);
        assert_eq!(
            stream.append(&rest).unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        stream.append_rest(&rest).unwrap();
        let gauge = spool.lock().unwrap().gauge();
        assert!(gauge.total() > cap && gauge.high());
        assert_eq!(gauge.used_percent(), 100);

        // The daemon appends until its own bytes alone are at the cap: also after a restart.
        let fill = |spool: &mut Spool| {
            let mut appended = 0;
            while spool.append(vec![event(1_000)]).is_ok() {
                appended += 1;
                assert!(appended < 100, "no bound");
            }
            appended
        };
        let first = fill(&mut spool.lock().unwrap());
        // Far more than the reserve of one 64th.
        assert!(first > 20, "{first}");
        let restarted = |own| Spool::open(data, NODE, own, cap).ok().unwrap().0;
        let mut again = restarted(B);
        assert!(again.gauge().high());
        assert_eq!(again.gauge().total(), bytes_on_disk(data));
        // The events of the old boot are its "own bytes" too: the cap is used up.
        assert_eq!(fill(&mut again), 0);
        // Sent and deleted: room again.
        let used = again.gauge().total();
        again.ack(A, own + first);
        assert!(again.gauge().total() < used);
        assert_eq!(again.gauge().total(), bytes_on_disk(data));
        assert_eq!(fill(&mut again), own + first);

        // A living worker finds no room.
        let again = Mutex::new(again);
        let mut other = WorkerStream::create(&again, W2, WORKER).unwrap();
        assert!(other.append(&numbered(&other, 1, 8)).is_err());
    }

    #[test]
    fn a_worker_stream_is_counted_and_otherwise_left_alone() {
        let tmp = TempDir::new();
        let data = tmp.path();
        write(data, B, 1, 10);
        let spool = shared(data, u64::MAX);
        let mut stream = WorkerStream::create(&spool, W1, WORKER).unwrap();
        stream.append(&numbered(&stream, 3, 8)).unwrap();
        WorkerStream::create(&spool, W2, WORKER).unwrap();
        // What a crash in `create` leaves.
        fs::create_dir(data.join("spool/.left.new")).unwrap();

        let mut spool = open(data, NEXT);
        assert_eq!(spool.declared(), [(B, 1)]);
        assert!(spool.batch(W1).is_empty());
        assert_eq!(spool.position(W1), (0, 0));
        assert_eq!(spool.gauge().total(), bytes_on_disk(data));
        spool.ack(B, 1);
        assert!(spool.all_stored() && !spool.gauge().damaged());
        // The empty one is still there, and the full one.
        assert_eq!(names(&dir(data, W2)), ["meta"]);
        assert_eq!(names(&dir(data, W1)).len(), 2);

        // Damage in a worker's stream shows in the health.
        let path = segment(data, W1, 1);
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&path, &bytes).unwrap();
        let spool = open(data, NEXT);
        assert!(spool.gauge().damaged());
        assert_eq!(spool.worker_end(W1).unwrap(), (2, false));
    }

    #[test]
    fn the_end_of_a_worker_stream_is_its_last_valid_record() {
        use pb::platform_event::Payload;

        let tmp = TempDir::new();
        let data = tmp.path();
        let spool = shared(data, u64::MAX);
        let end = |id| spool.lock().unwrap().worker_end(id).unwrap();
        assert_eq!(end(W1), (0, false), "no stream");
        let mut stream = WorkerStream::create(&spool, W1, WORKER).unwrap();
        assert_eq!(end(W1), (0, false), "no record");
        for (payload, ends) in [
            (Payload::ExecutionCompleted(Default::default()), true),
            (Payload::ExecutionFailed(Default::default()), true),
            (Payload::ExecutionCancelled(Default::default()), true),
            (Payload::ExecutionStarted(Default::default()), false),
        ] {
            let mut next = numbered(&stream, 1, 8);
            next[0].payload = Some(payload.clone());
            stream.append(&next).unwrap();
            assert_eq!(end(W1), (stream.last(), ends), "{payload:?}");
        }
        // A crash can leave a newer segment with nothing or half a record in it.
        let empty = segment(data, W1, 5);
        fs::write(&empty, [1, 2, 3]).unwrap();
        fs::set_permissions(&empty, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(end(W1), (4, false));
        assert_eq!(fs::read(&empty).unwrap(), [1, 2, 3], "it only reads");
    }

    #[test]
    fn held_names_the_events_of_the_daemon_streams_and_no_others() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let id = |n: u128| Uuid::from_u128(0xe000 + n);
        let with_id = |n: u128| pb::PlatformEvent {
            event_id: id(n).to_string(),
            ..event(8)
        };
        let mut old = writer(data, B, 1);
        old.append(vec![with_id(1), with_id(2)]).unwrap();
        let spool = shared(data, u64::MAX);
        spool.lock().unwrap().append(vec![with_id(3)]).unwrap();
        let mut stream = WorkerStream::create(&spool, W1, WORKER).unwrap();
        let mut next = numbered(&stream, 1, 8);
        next[0].event_id = id(4).to_string();
        stream.append(&next).unwrap();
        let all = [id(1), id(2), id(3), id(4), id(5)];
        let held = spool.lock().unwrap().held(&all).unwrap();
        assert_eq!(held, BTreeSet::from([id(1), id(2), id(3)]));
    }

    #[test]
    fn the_delay_of_a_test_build_comes_before_each_fsync() {
        let tmp = TempDir::new();
        let mut spool = open(tmp.path(), A);
        spool.set_sync_delay(Duration::from_millis(300));
        let started = std::time::Instant::now();
        spool.append(vec![event(8)]).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(300));
        let spool = Mutex::new(spool);
        let mut stream = WorkerStream::create(&spool, W1, WORKER).unwrap();
        let started = std::time::Instant::now();
        stream.append(&numbered(&stream, 1, 8)).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(300));
    }

    /// A worker stream that cannot be told from a daemon stream would be declared and sent.
    #[test]
    fn an_entry_whose_meta_cannot_be_looked_at_ends_the_start() {
        let tmp = TempDir::new();
        let data = tmp.path();
        write(data, B, 1, 10);
        let entry = dir(data, W1);
        fs::create_dir(&entry).unwrap();
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o000)).unwrap();
        let why = match Spool::open(data, NODE, NEXT, u64::MAX) {
            Err(Failure::Failed(why)) => why,
            _ => panic!("the start went on"),
        };
        assert!(why.contains("cannot read spool/"), "{why}");
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn a_stream_that_cannot_be_made_leaves_nothing_behind() {
        let tmp = TempDir::new();
        let parent = tmp.path();
        // The rename cannot replace a file.
        fs::write(parent.join("taken"), "").unwrap();
        assert!(make_stream_dir(parent, "taken", b"{}").is_err());
        assert_eq!(names(parent), ["taken"]);
        // What is there under the id already is not taken back.
        fs::create_dir(parent.join("full")).unwrap();
        fs::write(parent.join("full/kept"), "").unwrap();
        assert!(make_stream_dir(parent, "full", b"{}").is_err());
        assert_eq!(names(&parent.join("full")), ["kept"]);
        fs::remove_dir_all(parent.join("full")).unwrap();
        // The last sync fails: a folder that cannot be read cannot be opened for it.
        fs::set_permissions(parent, fs::Permissions::from_mode(0o300)).unwrap();
        let unsynced = make_stream_dir(parent, "unsynced", b"{}");
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(unsynced.is_err());
        assert_eq!(names(parent), ["taken"]);
        make_stream_dir(parent, "free", b"{}").unwrap();
        assert_eq!(names(&parent.join("free")), ["meta"]);
    }

    #[test]
    fn the_counts_saturate() {
        let gauge = Gauge::new(u64::MAX);
        gauge.add_worker(u64::MAX);
        gauge.add_worker(1);
        gauge.add_daemon(u64::MAX);
        assert_eq!((gauge.total(), gauge.used_percent()), (u64::MAX, 100));
        assert!(gauge.high());
        gauge.take_worker(1, false).unwrap();
        gauge.give_daemon(u64::MAX);
        gauge.give_daemon(1);
        assert_eq!(gauge.total(), u64::MAX);
    }
}

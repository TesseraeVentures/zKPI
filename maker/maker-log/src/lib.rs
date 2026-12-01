//! The event log the house maker runs on, and replay.
//!
//! This is the Rust side of `wat/events.py`, which is the reference. Everything
//! the maker sees and everything it decides is one line in an append-only file.
//! The maker's logic is a state machine that reads events and returns actions.
//! It never reads the system clock, the network or a random source directly, so
//! running it again over the same file gives the same actions.
//!
//! The file is JSON Lines. Each line is one event:
//!
//! ```text
//! {"body":{},"seq":12,"source":"timer","ts":1794300000000000000,"type":"clock.tick"}
//! ```
//!
//! - `seq` counts up by one from zero with no gaps.
//! - `ts` is nanoseconds since 1970 UTC and never goes backwards.
//! - `type` is one of [`EVENT_TYPES`]. `source` says what produced it.
//! - `body` is a JSON object, set out per type in `docs/maker_stack_spec.md`.
//!
//! Lines are written in a canonical form (keys sorted by code point, no spaces,
//! text beyond ASCII written as it is), so the same event is the same bytes in
//! both languages. A body holds no floating point number at any depth: a count
//! is an integer and a price or a size is a decimal string ([`decimal`]).
//!
//! The files in `tests/fixtures/events/` at the repository root are the test
//! both implementations must pass.

pub mod decimal;

pub use serde_json;

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// Every event type. A new one is a contract change: add it here, in
/// `wat/events.py` and in the spec's table in the same commit.
pub const EVENT_TYPES: [&str; 14] = [
    // the world
    "clock.tick",
    "forecast.run",
    "obs.hour",
    "record.day",
    "price.file",
    // the chain
    "chain.slot",
    "chain.fill",
    "chain.update_landed",
    "chain.update_failed",
    "paper.fill",
    // what the maker decided, logged before it is carried out
    "action.publish_update",
    "action.hedge",
    "action.pause_market",
    "action.resume_market",
];

/// What every action type starts with.
pub const ACTION_PREFIX: &str = "action.";

/// A JSON object: an event's body.
pub type Body = Map<String, Value>;

/// The log breaks one of its own rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogError(pub String);

impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LogError {}

impl From<io::Error> for LogError {
    fn from(error: io::Error) -> Self {
        LogError(format!("the log file could not be used: {error}"))
    }
}

fn err<T>(message: impl Into<String>) -> Result<T, LogError> {
    Err(LogError(message.into()))
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub seq: u64,
    pub ts: u64,
    pub kind: String,
    pub source: String,
    pub body: Body,
}

impl Event {
    /// The event as its one canonical line, without the line ending.
    pub fn line(&self) -> String {
        let mut out = String::with_capacity(128);
        out.push_str("{\"body\":");
        write_object(&self.body, &mut out);
        out.push_str(",\"seq\":");
        out.push_str(&self.seq.to_string());
        out.push_str(",\"source\":");
        write_text(&self.source, &mut out);
        out.push_str(",\"ts\":");
        out.push_str(&self.ts.to_string());
        out.push_str(",\"type\":");
        write_text(&self.kind, &mut out);
        out.push('}');
        out
    }

    pub fn is_action(&self) -> bool {
        self.kind.starts_with(ACTION_PREFIX)
    }

    /// A text field of the body, or an error naming the event and the field.
    pub fn text(&self, field: &str) -> Result<&str, LogError> {
        match self.body.get(field) {
            Some(Value::String(text)) => Ok(text),
            _ => err(format!(
                "{} (seq {}): `{field}` must be text",
                self.kind, self.seq
            )),
        }
    }

    /// A whole, non-negative number field of the body.
    pub fn count(&self, field: &str) -> Result<u64, LogError> {
        match self.body.get(field).and_then(Value::as_u64) {
            Some(number) => Ok(number),
            None => err(format!(
                "{} (seq {}): `{field}` must be a whole number, zero or more",
                self.kind, self.seq
            )),
        }
    }

    /// A true or false field of the body.
    pub fn flag(&self, field: &str) -> Result<bool, LogError> {
        match self.body.get(field) {
            Some(Value::Bool(flag)) => Ok(*flag),
            _ => err(format!(
                "{} (seq {}): `{field}` must be true or false",
                self.kind, self.seq
            )),
        }
    }
}

/// Something a machine wants done. `kind` starts with `action.`.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub kind: String,
    pub body: Body,
}

/// A deterministic state machine: take one event, change state, and return the
/// actions to carry out.
pub trait Machine {
    fn update(&mut self, event: &Event) -> Vec<Action>;
}

fn write_text(text: &str, out: &mut String) {
    // serde_json escapes exactly what Python's json.dumps(ensure_ascii=False) does:
    // the quote, the backslash and the control characters below U+0020.
    out.push_str(&serde_json::to_string(text).expect("text always serialises"));
}

fn write_object(object: &Body, out: &mut String) {
    // Sorted here, whatever order the map itself keeps: another crate in the same
    // build can switch serde_json to insertion order, and the bytes must not move.
    let mut keys: Vec<&String> = object.keys().collect();
    keys.sort_unstable();
    out.push('{');
    for (index, key) in keys.into_iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_text(key, out);
        out.push(':');
        write_value(&object[key], out);
    }
    out.push('}');
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => write_text(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(object) => write_object(object, out),
    }
}

/// One fixed text for a JSON value: keys sorted by code point, no spaces, text
/// beyond ASCII written as it is. A float never reaches here from a body:
/// [`check`] refuses it first.
pub fn canonical(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, &mut out);
    out
}

fn no_floats(value: &Value, kind: &str) -> Result<(), LogError> {
    match value {
        Value::Number(number) if !(number.is_u64() || number.is_i64()) => err(format!(
            "{kind}: a float in the body. Write a count as an integer and a price or size as \
             a decimal string."
        )),
        Value::Array(items) => items.iter().try_for_each(|item| no_floats(item, kind)),
        Value::Object(object) => object.values().try_for_each(|item| no_floats(item, kind)),
        _ => Ok(()),
    }
}

/// The rules one event must keep on its own.
pub fn check(kind: &str, source: &str, body: &Body) -> Result<(), LogError> {
    if !EVENT_TYPES.contains(&kind) {
        return err(format!("unknown event type: {kind}"));
    }
    body.values().try_for_each(|item| no_floats(item, kind))?;
    if source.is_empty() {
        return err(format!("{kind}: the source is empty"));
    }
    Ok(())
}

fn parse_line(raw: &[u8], path: &Path, number: usize) -> Result<Event, LogError> {
    let not_an_event = |why: String| {
        LogError(format!(
            "{} line {number}: not an event ({why})",
            path.display()
        ))
    };
    let item: Value = serde_json::from_slice(raw).map_err(|e| not_an_event(e.to_string()))?;
    let Value::Object(mut item) = item else {
        return Err(not_an_event("the line is not an object".into()));
    };
    let mut take = |key: &str| {
        item.remove(key)
            .ok_or_else(|| not_an_event(format!("no `{key}`")))
    };
    let (seq, ts, kind) = (take("seq")?, take("ts")?, take("type")?);
    let (source, body) = (take("source")?, take("body")?);
    let Value::String(kind) = kind else {
        return Err(not_an_event("`type` is not text".into()));
    };
    if !EVENT_TYPES.contains(&kind.as_str()) {
        return err(format!("unknown event type: {kind}"));
    }
    let Value::Object(body) = body else {
        return err(format!("{kind}: the body must be an object"));
    };
    let Value::String(source) = source else {
        return Err(not_an_event("`source` is not text".into()));
    };
    check(&kind, &source, &body)?;
    let Some(ts) = ts.as_u64() else {
        return err(format!("{kind}: ts must be a whole number of nanoseconds"));
    };
    let Some(seq) = seq.as_u64() else {
        return err(format!(
            "{} line {number}: seq must be a whole number",
            path.display()
        ));
    };
    Ok(Event {
        seq,
        ts,
        kind,
        source,
        body,
    })
}

/// Every event in the file, in order, checked against the log's rules.
///
/// A last line with no line ending is a write that a crash interrupted, and is
/// left out. Any other broken line is an error: the log is not to be trusted
/// past it.
pub fn read_log(path: &Path) -> Result<Vec<Event>, LogError> {
    let data = fs::read(path)?;
    let mut events = Vec::new();
    let (mut expected, mut last_ts) = (0u64, 0u64);
    let mut rest = data.as_slice();
    let mut number = 0usize;
    while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
        number += 1;
        let event = parse_line(&rest[..end], path, number)?;
        if event.seq != expected {
            return err(format!(
                "{} line {number}: seq {}, expected {expected}",
                path.display(),
                event.seq
            ));
        }
        if event.ts < last_ts {
            return err(format!(
                "{} line {number}: time goes backwards",
                path.display()
            ));
        }
        expected = event.seq + 1;
        last_ts = event.ts;
        events.push(event);
        rest = &rest[end + 1..];
    }
    Ok(events)
}

/// The log files of a folder in name order (`2026-11-10.jsonl` before
/// `2026-11-11.jsonl`), or the one file if `path` is a file.
pub fn log_files(path: &Path) -> Result<Vec<PathBuf>, LogError> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?.path();
        if entry.is_file() && entry.extension().is_some_and(|ext| ext == "jsonl") {
            files.push(entry);
        }
    }
    files.sort();
    Ok(files)
}

fn drop_torn_tail(path: &Path) -> Result<(), LogError> {
    let data = fs::read(path)?;
    if !data.is_empty() && data.last() != Some(&b'\n') {
        let keep = data
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        OpenOptions::new()
            .write(true)
            .open(path)?
            .set_len(keep as u64)?;
    }
    Ok(())
}

/// Appends events to a log file, continuing an existing file where it ends.
///
/// One writer per file. With `sync` each event is flushed to the disk before
/// `append` returns, which is what the live maker wants: an action is on disk
/// before it is carried out.
pub struct LogWriter {
    path: PathBuf,
    file: File,
    sync: bool,
    next_seq: u64,
    last_ts: u64,
}

impl LogWriter {
    pub fn open(path: &Path, sync: bool) -> Result<Self, LogError> {
        let (mut next_seq, mut last_ts) = (0, 0);
        if path.exists() {
            if let Some(last) = read_log(path)?.last() {
                next_seq = last.seq + 1;
                last_ts = last.ts;
            }
            drop_torn_tail(path)?;
        } else if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().append(true).create(true).open(path)?;
        Ok(LogWriter {
            path: path.to_path_buf(),
            file,
            sync,
            next_seq,
            last_ts,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The `seq` the next event will take.
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// The `ts` of the last event, or zero for an empty log.
    pub fn last_ts(&self) -> u64 {
        self.last_ts
    }

    pub fn append(
        &mut self,
        ts: u64,
        kind: &str,
        source: &str,
        body: Body,
    ) -> Result<Event, LogError> {
        check(kind, source, &body)?;
        if ts < self.last_ts {
            return err(format!(
                "{kind}: ts {ts} is before the last event's {}",
                self.last_ts
            ));
        }
        let event = Event {
            seq: self.next_seq,
            ts,
            kind: kind.to_string(),
            source: source.to_string(),
            body,
        };
        let mut line = event.line();
        line.push('\n');
        self.file.write_all(line.as_bytes())?;
        self.file.flush()?;
        if self.sync {
            self.file.sync_data()?;
        }
        self.next_seq = event.seq + 1;
        self.last_ts = ts;
        Ok(event)
    }
}

/// Run a machine over events and collect what it decides.
///
/// Actions already in the log are passed to the machine like any other event,
/// so it can track what it has asked for, and are not carried out again. The
/// result pairs each action with the `seq` of the event that caused it.
pub fn replay<'a>(
    events: impl IntoIterator<Item = &'a Event>,
    machine: &mut dyn Machine,
) -> Result<Vec<(u64, Action)>, LogError> {
    let mut decided = Vec::new();
    for event in events {
        for action in machine.update(event) {
            if !action.kind.starts_with(ACTION_PREFIX) || !EVENT_TYPES.contains(&&*action.kind) {
                return err(format!(
                    "a machine returned an unknown action: {}",
                    action.kind
                ));
            }
            decided.push((event.seq, action));
        }
    }
    Ok(decided)
}

/// A fingerprint of a run's decisions. Two runs agree exactly when these match.
pub fn digest<'a>(decided: impl IntoIterator<Item = &'a (u64, Action)>) -> String {
    let mut hasher = Sha256::new();
    for (seq, action) in decided {
        let mut line = String::with_capacity(128);
        line.push('[');
        line.push_str(&seq.to_string());
        line.push(',');
        write_text(&action.kind, &mut line);
        line.push(',');
        write_object(&action.body, &mut line);
        line.push_str("]\n");
        hasher.update(line.as_bytes());
    }
    hex(&hasher.finalize())
}

/// The actions a live run wrote to its log, each with the `seq` of the event
/// that caused it: the last event before it that is not itself an action.
pub fn logged_actions<'a>(events: impl IntoIterator<Item = &'a Event>) -> Vec<(u64, Action)> {
    let mut cause = 0;
    let mut actions = Vec::new();
    for event in events {
        if event.is_action() {
            actions.push((
                cause,
                Action {
                    kind: event.kind.clone(),
                    body: event.body.clone(),
                },
            ));
        } else {
            cause = event.seq;
        }
    }
    actions
}

/// The SHA-256 of some bytes, as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// A body from field names and values, for building events and actions.
#[macro_export]
macro_rules! body {
    ($($key:literal : $value:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut map = $crate::Body::new();
        $( map.insert($key.to_string(), $crate::serde_json::Value::from($value)); )*
        map
    }};
}

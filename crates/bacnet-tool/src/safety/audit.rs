//! `audit.jsonl`: an append-only, client-side record of every change a
//! front end (the TUI, the MCP server) makes and every safety decision
//! around it, one JSON object a line.
//!
//! Each record names when (UTC), who (OS user and host), the front end
//! (`front_end`, and for MCP the `principal`), where (profile, transport
//! and local address), the session level and the event; a write adds its
//! target, service, parameters, priority, pre-image and outcome. Arming,
//! disarming, refusals and declined confirmations are recorded too. Each
//! front end flushes and syncs each of its lines before its next. Front
//! ends append to one
//! file without the workspace's lock: each record is one `write` of a whole
//! line in append mode. A full disk can tear one, leaving a part of a line
//! with no end; the next record then starts with a newline, so it stands on
//! a line of its own (#2969). The torn part is left there, since cutting it
//! off could take another front end's record with it.
//!
//! That look at how the file ends, and the append after it, are made under
//! an OS lock on [`LOCK`] beside the log, which every front end's handle
//! takes, in one process or several. Without it a look could fall in the
//! middle of another handle's append, whose line Linux makes visible a page
//! at a time, see a line with no end yet, and start a blank line
//! (RB-3115). A record waits for another front end's hold at most
//! [`LOCK_WAIT`]; one held longer, as by a front end stopped partway (Ctrl-Z,
//! a debugger), fails the record, which refuses the write as any record that
//! can't be written does, rather than hang this front end too. The log
//! itself is never locked: Windows refuses to read a locked range, and a
//! reader (a person tailing the log, a test) is never refused or kept
//! waiting. One that reads during an append may see that record cut short,
//! never a blank line.
//!
//! Secrets never reach the file: any field whose name holds `password`,
//! `token`, `authorization`, `secret` or `key` is redacted on the way out.
//! This record is separate from BACnet audit reporting (Clause 19.6).

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use super::{FrontEnd, Level};

/// The log's file in the workspace.
pub const FILE: &str = "audit.jsonl";

/// The lock file beside the log, locked by each front end for the look at
/// how the log ends and the append after it; never written.
pub const LOCK: &str = "audit.lock";

/// The longest a record waits while another front end holds [`LOCK`]. A
/// working holder keeps it for one look and one append, microseconds even
/// on a slow disk, as the sync comes after; one that keeps it for seconds
/// has stopped. Five seconds is thousands of times what a working holder
/// takes, and still short enough that the person or agent waiting sees the
/// write refused rather than a hang.
pub const LOCK_WAIT: Duration = Duration::from_secs(5);

/// How long a record sleeps between tries for [`LOCK`]: under contention it
/// adds no more than this to a record, less than the record's own sync.
const LOCK_RETRY: Duration = Duration::from_millis(5);

/// What a redacted value is written as.
pub const REDACTED: &str = "[redacted]";

/// The words a field name holding a secret contains (#2068 widened them
/// from `password` alone).
pub const SECRET_KEYS: [&str; 5] = ["password", "token", "authorization", "secret", "key"];

/// Replace every value under a key that names a secret ([`SECRET_KEYS`]).
pub fn redact(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                let key = key.to_ascii_lowercase();
                if SECRET_KEYS.iter().any(|word| key.contains(word)) {
                    *value = Value::String(REDACTED.into());
                } else {
                    redact(value);
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(redact),
        _ => {}
    }
}

/// Where the session runs, repeated in every record.
#[derive(Debug, Clone)]
pub struct Context {
    /// The profile, if any.
    pub profile: Option<String>,
    /// `BIP`, `BIP6` or `SC`.
    pub transport: &'static str,
    /// The local address.
    pub local: String,
}

/// The open log. Records are written on the blocking pool (the host name
/// lookup and the sync can stall), one at a time, each awaited.
pub struct Audit {
    files: Arc<Mutex<Files>>,
    context: Context,
    front_end: FrontEnd,
    principal: Option<String>,
}

/// The log, and the lock file its appends are made under. The mutex keeps
/// one handle's records apart: an OS lock taken twice through one handle
/// doesn't wait.
struct Files {
    log: File,
    lock: File,
    /// Where `lock` is, for a refusal to name.
    lock_path: PathBuf,
}

/// The OS lock on [`LOCK`], released when dropped, by a panic too, so
/// another front end never waits on a lock no one will release.
struct Held<'a>(&'a File);

impl<'a> Held<'a> {
    /// Take the OS lock on `lock`, at `path`, trying again every
    /// [`LOCK_RETRY`] while another handle holds it, for up to `wait`; past
    /// that, or on any other failure, the refusal says why.
    fn take(lock: &'a File, path: &Path, wait: Duration) -> Result<Self, String> {
        let started = Instant::now();
        loop {
            match File::try_lock(lock) {
                Ok(()) => return Ok(Self(lock)),
                Err(TryLockError::WouldBlock) if started.elapsed() < wait => {
                    std::thread::sleep(LOCK_RETRY);
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(format!(
                        "cannot write the audit log: another front end has held {} for over \
                         {wait:?}, so the record was not written; a front end stopped partway \
                         (as by Ctrl-Z) holds it until it goes on or ends",
                        path.display()
                    ));
                }
                Err(TryLockError::Error(error)) => {
                    return Err(format!(
                        "cannot write the audit log: cannot lock {}: {error}",
                        path.display()
                    ));
                }
            }
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // A lock that won't release now goes when the handle closes.
        let _ = File::unlock(self.0);
    }
}

impl Audit {
    /// Open (or create) the log in `workspace` for appending.
    pub fn open(workspace: &Path, context: Context) -> Result<Self, String> {
        let path = workspace.join(FILE);
        let mut options = OpenOptions::new();
        // Read too, for how the file ends ([`torn`]).
        options.create(true).append(true).read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let log = options
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let lock_path = workspace.join(LOCK);
        let lock = super::lock::open(&lock_path)?;
        Ok(Self {
            files: Arc::new(Mutex::new(Files {
                log,
                lock,
                lock_path,
            })),
            context,
            front_end: FrontEnd::Tui,
            principal: None,
        })
    }

    /// The log, with every record naming `front_end` (the TUI otherwise)
    /// and `principal`.
    pub fn written_by(mut self, front_end: FrontEnd, principal: Option<String>) -> Self {
        self.front_end = front_end;
        self.principal = principal;
        self
    }

    /// Append one record: the common fields, `event`, then `fields`. Done
    /// on the blocking pool; the handle's mutex and the OS lock on [`LOCK`]
    /// are held only there, never across an await, and the OS lock only for
    /// the look at the log's end and the append, not the sync. Fails when
    /// another front end holds that lock for over [`LOCK_WAIT`].
    pub async fn record(&self, level: Level, event: &str, fields: Value) -> Result<(), String> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(error) = testing::injected(event) {
            return Err(error);
        }
        let files = Arc::clone(&self.files);
        let context = self.context.clone();
        let mut fields = fields;
        if let Value::Object(map) = &mut fields {
            map.insert("front_end".into(), json!(self.front_end.name()));
            if let Some(principal) = &self.principal {
                map.entry("principal").or_insert(json!(principal));
            }
        }
        let event = event.to_string();
        #[cfg(any(test, feature = "test-support"))]
        let wait = testing::lock_wait().unwrap_or(LOCK_WAIT);
        #[cfg(not(any(test, feature = "test-support")))]
        let wait = LOCK_WAIT;
        tokio::task::spawn_blocking(move || {
            let mut line = line(&context, level, &event, fields);
            // lock-poison: fail-closed (a panic mid-write may have torn a record)
            let mut files = files
                .lock()
                .map_err(|_| "the audit log's lock is poisoned".to_string())?;
            let Files {
                log,
                lock,
                lock_path,
            } = &mut *files;
            let held = Held::take(lock, lock_path, wait)?;
            // Looked at each time: another front end's record may be the
            // torn one.
            if torn(log).map_err(|e| format!("cannot read the audit log: {e}"))? {
                line.insert(0, '\n');
            }
            let written = log.write_all(line.as_bytes()).and_then(|()| log.flush());
            drop(held);
            written
                .and_then(|()| log.sync_data())
                .map_err(|e| format!("cannot write the audit log: {e}"))
        })
        .await
        .map_err(|e| format!("the audit writer failed: {e}"))?
    }
}

/// Whether `file` ends partway through a line, as a record cut short by a
/// full disk leaves it. Appending goes to the end wherever this has read.
fn torn(file: &mut File) -> std::io::Result<bool> {
    let end = file.seek(SeekFrom::End(0))?;
    let Some(last) = end.checked_sub(1) else {
        return Ok(false);
    };
    file.seek(SeekFrom::Start(last))?;
    let mut byte = [0];
    file.read_exact(&mut byte)?;
    Ok(byte != *b"\n")
}

/// A seam for tests, other crates' too (the `test-support` feature): fail
/// records asked for on this thread, on every platform, as a full disk
/// would, with nothing written. Not a stable API.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod testing {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    type Fails = Box<dyn FnMut(&str) -> bool>;

    thread_local! {
        static FAILS: RefCell<Option<Fails>> = const { RefCell::new(None) };
        static LOCK_WAIT: Cell<Option<Duration>> = const { Cell::new(None) };
    }

    /// Records asked for on this thread wait at most `wait` for another
    /// front end's hold on [`super::LOCK`], in place of
    /// [`super::LOCK_WAIT`], so a test of a held lock needn't wait seconds.
    pub fn wait_for_the_lock(wait: Duration) {
        LOCK_WAIT.with(|w| w.set(Some(wait)));
    }

    pub(super) fn lock_wait() -> Option<Duration> {
        LOCK_WAIT.with(Cell::get)
    }

    /// From now on, fail each record on this thread whose event `fails`
    /// picks; it is asked once a record, in order, so it can count them.
    pub fn fail_records(fails: impl FnMut(&str) -> bool + 'static) {
        FAILS.with(|f| *f.borrow_mut() = Some(Box::new(fails)));
    }

    /// Write every record again.
    pub fn write_records() {
        FAILS.with(|f| *f.borrow_mut() = None);
    }

    pub(super) fn injected(event: &str) -> Option<String> {
        FAILS
            .with(|f| f.borrow_mut().as_mut().is_some_and(|fails| fails(event)))
            .then(|| "cannot write the audit log: injected failure".into())
    }
}

/// One record as a line.
fn line(context: &Context, level: Level, event: &str, fields: Value) -> String {
    let mut record = Map::new();
    record.insert("time".into(), json!(utc_now()));
    record.insert("user".into(), json!(os_user()));
    record.insert("host".into(), json!(host_name()));
    record.insert("profile".into(), json!(context.profile));
    record.insert("transport".into(), json!(context.transport));
    record.insert("local".into(), json!(context.local));
    record.insert("level".into(), json!(level.audit_name()));
    record.insert("event".into(), json!(event));
    if let Value::Object(fields) = fields {
        record.extend(fields);
    }
    let mut record = Value::Object(record);
    redact(&mut record);
    let mut line = record.to_string();
    line.push('\n');
    line
}

/// The OS user: `USER`, `USERNAME` or `LOGNAME`.
fn os_user() -> &'static str {
    static USER: OnceLock<String> = OnceLock::new();
    USER.get_or_init(|| {
        ["USER", "USERNAME", "LOGNAME"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
            .unwrap_or_else(|| "unknown".into())
    })
}

/// The host name: `HOSTNAME` or `COMPUTERNAME`, else the `hostname`
/// command, which Linux, macOS and Windows all have. Looked up once.
fn host_name() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        ["HOSTNAME", "COMPUTERNAME"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
            .or_else(|| {
                let out = std::process::Command::new("hostname").output().ok()?;
                let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
                (out.status.success() && !name.is_empty()).then_some(name)
            })
            .unwrap_or_else(|| "unknown".into())
    })
}

/// Now, as `2026-10-18T12:34:56.789Z`.
pub fn utc_now() -> String {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    utc(since.as_secs(), since.subsec_millis())
}

/// `secs` after the Unix epoch as an ISO 8601 UTC time.
pub fn utc(secs: u64, millis: u32) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_times_are_iso_8601() {
        assert_eq!(utc(0, 0), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc(951_782_400, 5), "2000-02-29T00:00:00.005Z");
        assert_eq!(utc(1_792_326_896, 789), "2026-10-18T12:34:56.789Z");
    }

    /// Records name their front end and principal, and the widened keys
    /// are redacted at any depth (#2068).
    #[tokio::test]
    async fn records_name_the_front_end_and_hide_tokens_and_keys() {
        let dir = tempfile::tempdir().unwrap();
        let context = Context {
            profile: Some("lab".into()),
            transport: "BIP",
            local: "10.0.0.1:47808".into(),
        };
        let audit = Audit::open(dir.path(), context.clone())
            .unwrap()
            .written_by(FrontEnd::Mcp, Some("agent".into()));
        let fields = json!({ "tool": "bacnet_write", "client": { "name": "host" },
            "params": { "Authorization": "Bearer s3cr3t-a", "api_key": "s3cr3t-b",
                        "refresh_token": "s3cr3t-c", "client_secret": "s3cr3t-d" } });
        audit
            .record(Level::ReadOnly, "write", fields)
            .await
            .unwrap();
        Audit::open(dir.path(), context)
            .unwrap()
            .record(Level::ReadOnly, "arm", json!({}))
            .await
            .unwrap();
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!text.contains("s3cr3t"), "{text}");
        let records: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records[0]["front_end"], "mcp");
        assert_eq!(records[0]["principal"], "agent");
        assert_eq!(records[0]["tool"], "bacnet_write");
        assert_eq!(records[0]["params"]["api_key"], REDACTED);
        assert_eq!(records[1]["front_end"], "tui");
        assert!(records[1].get("principal").is_none());
    }

    /// Front ends that write at once, each through its own handle on the
    /// log, leave one whole line a record and no blank line (RB-3115).
    /// Each record is longer than a page, so every append spans a page
    /// boundary, where a file's size can be seen partway through it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn front_ends_writing_at_once_leave_one_line_a_record() {
        const WRITERS: usize = 4;
        const RECORDS: usize = 50;
        let dir = tempfile::tempdir().unwrap();
        let context = Context {
            profile: Some("lab".into()),
            transport: "BIP",
            local: "10.0.0.1:47808".into(),
        };
        let pad = "x".repeat(5_000);
        let writers: Vec<_> = (0..WRITERS)
            .map(|writer| {
                let audit = Audit::open(dir.path(), context.clone()).unwrap();
                let pad = pad.clone();
                tokio::spawn(async move {
                    for n in 0..RECORDS {
                        let fields = json!({ "writer": writer, "n": n, "pad": pad });
                        audit
                            .record(Level::ReadOnly, "write", fields)
                            .await
                            .unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.await.unwrap();
        }
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for (at, line) in text.lines().enumerate() {
            let record: Value = serde_json::from_str(line)
                .unwrap_or_else(|e| panic!("line {} is not a record ({e}): {line:.60}", at + 1));
            let key = (record["writer"].as_u64(), record["n"].as_u64());
            assert!(seen.insert(key), "record {key:?} twice");
        }
        assert_eq!(seen.len(), WRITERS * RECORDS);
        assert_eq!(text.lines().count(), WRITERS * RECORDS);
    }

    /// Another front end's hold on [`LOCK`], here a second handle on the
    /// lock file, held past the wait fails the record, naming the lock file,
    /// with nothing written; one let go within the wait lets the record
    /// land (RB-3115).
    #[tokio::test]
    async fn a_record_waits_a_while_for_the_lock_then_fails() {
        let dir = tempfile::tempdir().unwrap();
        let context = Context {
            profile: Some("lab".into()),
            transport: "BIP",
            local: "10.0.0.1:47808".into(),
        };
        let audit = Audit::open(dir.path(), context).unwrap();
        let other = super::super::lock::open(&dir.path().join(LOCK)).unwrap();
        File::lock(&other).unwrap();
        let wait = Duration::from_millis(50);
        testing::wait_for_the_lock(wait);
        let started = Instant::now();
        let record = audit.record(Level::ReadOnly, "write", json!({}));
        let error = record.await.unwrap_err();
        assert!(started.elapsed() >= wait, "{:?}", started.elapsed());
        assert!(error.contains(LOCK), "{error}");
        assert!(error.contains("another front end has held"), "{error}");
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_eq!(text, "");

        testing::wait_for_the_lock(LOCK_WAIT);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            File::unlock(&other).unwrap();
        });
        let record = audit.record(Level::ReadOnly, "write", json!({}));
        record.await.unwrap();
        release.join().unwrap();
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
    }
}

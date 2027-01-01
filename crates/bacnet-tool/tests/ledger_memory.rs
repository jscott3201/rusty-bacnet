//! What loading a ledger holds in memory at its peak (#2985), measured in
//! live heap octets through this binary's own allocator. A ledger file is
//! hostile input of up to `MAX_FILE` bytes: loading one costs under five
//! times its size, and a key the ledger doesn't know (whatever it holds)
//! is refused where it starts rather than kept in memory while the rest
//! is read. The count is the whole process's, so the tests take turns.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use bacnet_tool::safety::ledger::{FILE, Ledger, Refusal, VERSION};
use serde_json::{Value, json};

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

struct PeakOctets;

// SAFETY: every allocation and free goes to System unchanged, so the
// GlobalAlloc contract holds as System's does; the counts are atomics,
// which never allocate.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for PeakOctets {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live =
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed) + layout.size() as isize;
        PEAK.fetch_max(live, Ordering::Relaxed);
        // SAFETY: the caller's contract is System.alloc's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        // SAFETY: the block came from System.alloc with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: PeakOctets = PeakOctets;

/// Held for a whole test, so no other test in the process allocates
/// meanwhile (nextest runs each in a process of its own anyway).
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `f`; what it returned and the most it held live at once, above
/// what was live when it started.
fn peak<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let start = LIVE.load(Ordering::SeqCst);
    PEAK.store(start, Ordering::SeqCst);
    let value = f();
    let peak = PEAK.load(Ordering::SeqCst) - start;
    (value, usize::try_from(peak).unwrap_or(0))
}

/// A slot write of REAL 5 to AO:`instance` of device 7, as entry `id`.
fn entry(id: u64, instance: u64) -> Value {
    json!({
        "id": id, "run": "earlier", "at": "2026-12-06T00:00:00.000Z",
        "device": 7, "address": "10.0.0.7:47808",
        "object_type": 1, "instance": instance, "property": 85,
        "priority": 12, "commandable": true, "before": null,
        "written": { "bytes": "4440A00000", "text": "5" },
        "state": "applied", "seq": id,
    })
}

/// `file` written as the ledger in a new directory: the directory, and
/// the file's size.
fn written(file: &Value) -> (tempfile::TempDir, usize) {
    let dir = tempfile::tempdir().unwrap();
    let text = file.to_string();
    std::fs::write(dir.path().join(FILE), &text).unwrap();
    (dir, text.len())
}

/// An entry with a key no release writes, holding a few mebibytes of
/// empty lists, is refused at the key: the load holds little more than
/// the file's text, not the lists (each of which would take tens of
/// octets for its three in the file).
#[test]
fn a_key_the_ledger_does_not_know_is_refused_where_it_starts() {
    let _turn = one_at_a_time();
    let mut junk = entry(1, 1);
    junk["note"] = Value::Array(vec![json!([]); 2_000_000]);
    let (dir, size) = written(&json!({ "version": VERSION, "entries": [junk] }));
    let (loaded, held) = peak(|| Ledger::open(dir.path()));
    let refusal = loaded.expect_err("refused");
    assert!(
        matches!(refusal.refusal(), Some(Refusal::Malformed { .. })),
        "{refusal}"
    );
    assert!(
        held < size * 3 / 2,
        "held {held} octets for a {size}-octet file"
    );
}

/// A ledger of the most entries it keeps, one of a few large values, and
/// one near `MAX_FILE` of values whose text, written whole, would run to
/// megabytes each, each load in under five times the file's size
/// (measured: 3.7, 1.8 and 1.7; the last was 18.6 while the text was
/// written whole).
#[test]
fn a_ledger_loads_in_a_few_times_its_size() {
    let _turn = one_at_a_time();
    let many: Vec<Value> = (1..=10_000).map(|id| entry(id, id)).collect();
    let big = |id: u64| {
        let mut entry = entry(id, id);
        // An OCTET STRING of a million octets: its tag, a four-octet
        // length, then the octets.
        let octets = format!("65FF000F4240{}", "55".repeat(1_000_000));
        entry["before"] = json!({ "bytes": octets, "text": "?" });
        entry
    };
    let large: Vec<Value> = (1..=4).map(big).collect();
    // One opening tag around 9,998 Doubles of 5e-324, whose exact digits
    // run to 326 characters each: written whole, megabytes of text a
    // value. 160 of them come near `MAX_FILE`.
    let doubles = |id: u64| {
        let mut entry = entry(id, id);
        let bytes = format!("3E{}3F", "55080000000000000001".repeat(9_998));
        entry["written"] = json!({ "bytes": bytes, "text": "5" });
        entry
    };
    let digits: Vec<Value> = (1..=160).map(doubles).collect();
    for entries in [many, large, digits] {
        let (dir, size) = written(&json!({ "version": VERSION, "entries": entries }));
        let (loaded, held) = peak(|| Ledger::open(dir.path()));
        let count = loaded.expect("loads").entries().len();
        assert!(
            held < size * 5,
            "{count} entries: held {held} octets for {size}"
        );
    }
}

//! The lock: one opener per log, in this process and across processes,
//! and nothing left behind that keeps a later opener out.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use bacnet_types::error::Error;

use super::file_tests::{Scratch, open, text, unopened};
use super::lock::OsLock;
use super::tests::{blank, checkpoint, judge, limits, read_all, transaction};
use super::*;

/// Set, to the log's base path, in a process started to hold its lock.
const CHILD: &str = "RB_LOG_STORAGE_LOCK_CHILD";

fn refused(result: Result<LogOpened, Error>) -> String {
    match result {
        Err(Error::InvalidConfig(refusal)) => refusal.to_string(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_second_opener_in_this_process_is_refused_and_touches_nothing() {
    let scratch = Scratch::new("lock");
    let (first, _) = open(&scratch.base());
    checkpoint(&first, 0, 1).unwrap();
    first.append(&transaction(2)).unwrap();
    first.sync().unwrap();
    let journal = fs::read(&first.paths().journal).unwrap();

    let second = unopened(&scratch.base());
    let refusal = refused(second.open(&blank(), limits()));
    assert!(refusal.contains("already open"), "{refusal}");
    // The refusal names the log.
    assert!(refusal.contains("trend-7"), "{refusal}");
    // Refused again, however often it asks, and it can do nothing else.
    refused(second.open(&blank(), limits()));
    assert!(second.append(&transaction(3)).is_err());
    assert!(second.begin_image(1).is_err());
    assert!(second.empty_journal(&[0; MARK_LEN]).is_err());
    assert_eq!(fs::read(&first.paths().journal).unwrap(), journal);
    assert_eq!(fs::read(&first.paths().slots[1]).unwrap(), b"");

    // The first is not disturbed, and dropping the refused opener does
    // not let its lock go.
    drop(second);
    first.append(&transaction(3)).unwrap();
    first.sync().unwrap();
    let third = unopened(&scratch.base());
    refused(third.open(&blank(), limits()));

    // Dropping the holder does.
    drop(first);
    third.open(&blank(), limits()).unwrap();
    assert_eq!(judge(&read_all(&third)).last, 3);
    // The lock file stays; only the lock went.
    assert!(third.paths().lock.exists());
}

#[test]
fn a_lock_file_nobody_holds_keeps_nobody_out() {
    let scratch = Scratch::new("stale-file");
    // As a process that was killed leaves it, or a restored backup.
    fs::write(scratch.base().with_extension("lock"), b"").unwrap();
    let (storage, _) = open(&scratch.base());
    checkpoint(&storage, 0, 1).unwrap();
}

/// Run by the tests below in a process of its own (this test binary,
/// asked for this test alone): it opens the log named by [`CHILD`], says
/// on standard output whether it got the lock, and holds it until its
/// standard input closes or it is killed. Run as a test, it does nothing.
#[test]
fn child_opens_the_log_and_holds_its_lock() {
    let Some(base) = std::env::var_os(CHILD) else {
        return;
    };
    let say = |line: String| {
        let mut out = std::io::stdout().lock();
        out.write_all(line.as_bytes()).unwrap();
        out.flush().unwrap();
    };
    let storage = unopened(std::path::Path::new(&base));
    match storage.open(&blank(), limits()) {
        Ok(_) => say("\nCHILD LOCKED\n".to_string()),
        Err(error) => {
            say(format!("\nCHILD REFUSED {error}\n"));
            return;
        }
    }
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}

/// Start the child on `base` and wait for what it says.
fn start_child(base: &Path) -> (Child, String) {
    let test = module_path!()
        .split_once("::")
        .map(|(_, module)| format!("{module}::child_opens_the_log_and_holds_its_lock"))
        .unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([test.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, base)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    for line in output.lines() {
        let line = line.unwrap();
        if line.starts_with("CHILD ") {
            return (child, line);
        }
    }
    let status = child.wait().unwrap();
    panic!("the child said nothing and ended with {status}");
}

/// Load once the lock a process that has ended held is free. Unix lets a
/// lock go as the process ends; Windows only says it does so soon after.
fn open_after_exit(storage: &FileLogStorage) -> LogOpened {
    let tries = if cfg!(windows) { 500 } else { 1 };
    for attempt in 1..=tries {
        match storage.open(&blank(), limits()) {
            Ok(stored) => return stored,
            Err(Error::InvalidConfig(_)) if attempt < tries => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("the lock was not let go: {error}"),
        }
    }
    unreachable!()
}

#[test]
fn another_process_is_refused_while_this_one_has_the_log_open() {
    let scratch = Scratch::new("lock-ours");
    let (storage, _) = open(&scratch.base());
    checkpoint(&storage, 0, 1).unwrap();
    let (mut child, said) = start_child(&scratch.base());
    assert!(said.starts_with("CHILD REFUSED"), "{said}");
    assert!(said.contains("already open"), "{said}");
    child.wait().unwrap();
    // It changed nothing here.
    storage.append(&transaction(2)).unwrap();
    storage.sync().unwrap();
    assert_eq!(judge(&read_all(&storage)).last, 2);
}

#[test]
fn a_log_another_process_has_open_is_refused_until_that_process_ends() {
    let scratch = Scratch::new("lock-theirs");
    let (mut child, said) = start_child(&scratch.base());
    assert_eq!(said, "CHILD LOCKED");
    let storage = unopened(&scratch.base());
    let refusal = refused(storage.open(&blank(), limits()));
    assert!(refusal.contains("already open"), "{refusal}");
    // The child ends in its own time: its lock goes with it.
    drop(child.stdin.take());
    child.wait().unwrap();
    // What the child's first open made is there.
    let found = open_after_exit(&storage);
    assert_eq!(found.lengths.slots, [0, 0]);
    assert_eq!(found.lengths.journal, blank().len() as u64);
}

#[test]
fn a_killed_process_leaves_a_lock_file_and_no_lock() {
    let scratch = Scratch::new("lock-killed");
    let (mut child, said) = start_child(&scratch.base());
    assert_eq!(said, "CHILD LOCKED");
    let storage = unopened(&scratch.base());
    refused(storage.open(&blank(), limits()));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(storage.paths().lock.exists());
    open_after_exit(&storage);
    checkpoint(&storage, 0, 1).unwrap();
}

/// A storage beside `base` whose operating-system lock is `os`.
fn stubbed(base: &std::path::Path, policy: LockPolicy, os: OsLock) -> FileLogStorage {
    let storage = FileLogStorage::new(base, policy).unwrap();
    storage.hooks(|hooks| hooks.os_lock = os);
    storage
}

#[test]
fn a_second_storage_in_this_process_is_refused_where_the_system_s_lock_would_let_it_in() {
    // As on NFS under Linux, where the lock is the process's: a second
    // handle is simply granted it. Only the registry keeps it out.
    let scratch = Scratch::new("registry");
    let warn = LockPolicy::WarnIfUnsupported;
    let first = stubbed(&scratch.base(), warn, OsLock::Granted);
    first.open(&blank(), limits()).unwrap();
    checkpoint(&first, 0, 1).unwrap();
    let journal = fs::read(&first.paths().journal).unwrap();

    let second = stubbed(&scratch.base(), warn, OsLock::Granted);
    let refusal = refused(second.open(&blank(), limits()));
    assert!(refusal.contains("already open"), "{refusal}");
    assert!(second.append(&transaction(2)).is_err());
    assert_eq!(fs::read(&first.paths().journal).unwrap(), journal);
    // The same file by another path is the same log.
    let roundabout = scratch.path().join(".").join("trend-7");
    refused(stubbed(&roundabout, warn, OsLock::Granted).open(&blank(), limits()));
    // The refused opener's drop lets nothing go.
    drop(second);
    refused(stubbed(&scratch.base(), warn, OsLock::Granted).open(&blank(), limits()));

    // The holder's drop does; so does an open that fails after the lock.
    drop(first);
    let failing = stubbed(&scratch.base(), warn, OsLock::Granted);
    failing.hooks(|hooks| {
        hooks.sync_directory = Some(|_| Err(std::io::Error::other("injected")));
    });
    assert!(failing.open(&blank(), limits()).is_err());
    let third = stubbed(&scratch.base(), warn, OsLock::Granted);
    third.open(&blank(), limits()).unwrap();
    // Another log in the same directory is another lock.
    let other = stubbed(&scratch.path().join("trend-8"), warn, OsLock::Granted);
    other.open(&blank(), limits()).unwrap();
}

#[test]
fn a_file_system_without_locks_is_refused_or_reported_unexcluded_as_the_policy_says() {
    let scratch = Scratch::new("policy");
    let required = stubbed(&scratch.base(), LockPolicy::Require, OsLock::Unsupported);
    let refusal = refused(required.open(&blank(), limits()));
    assert!(refusal.contains("requires a file lock"), "{refusal}");
    assert!(refusal.contains("trend-7"), "{refusal}");
    // Refused before a slot or the journal was made, and holding nothing.
    assert!(!required.paths().journal.exists());
    assert!(!required.paths().slots[0].exists());

    let warned = stubbed(
        &scratch.base(),
        LockPolicy::WarnIfUnsupported,
        OsLock::Unsupported,
    );
    // Opened, and said to keep no second writer out: the log decides
    // (maintainer decision 2026-12-12, "Backend declares its exclusion").
    assert_eq!(
        warned.open(&blank(), limits()).unwrap().exclusion,
        WriterExclusion::None
    );
    checkpoint(&warned, 0, 1).unwrap();
    // Still one storage per log in this process.
    let second = stubbed(
        &scratch.base(),
        LockPolicy::WarnIfUnsupported,
        OsLock::Unsupported,
    );
    refused(second.open(&blank(), limits()));
    // Where the file system has locks, requiring one changes nothing.
    drop(warned);
    let real = FileLogStorage::new(scratch.base(), LockPolicy::Require).unwrap();
    assert_eq!(
        real.open(&blank(), limits()).unwrap().exclusion,
        WriterExclusion::Locked
    );
    let error = FileLogStorage::new(scratch.base(), LockPolicy::Require)
        .unwrap()
        .open(&blank(), limits())
        .unwrap_err();
    assert!(text(&error).contains("already open"), "{error}");
}

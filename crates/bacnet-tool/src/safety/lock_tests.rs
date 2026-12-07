use super::*;

/// What a refusal names for a holder that is `named` (`bacnet tui`) in
/// this process: Windows does not let another handle read a locked file,
/// so there the holder goes unnamed.
fn served_by(named: &str) -> String {
    if cfg!(windows) {
        "served by another bacnet process".into()
    } else {
        format!("served by {named} (pid {})", std::process::id())
    }
}

#[test]
fn a_second_holder_is_refused_until_the_first_lets_go() {
    let dir = tempfile::tempdir().unwrap();
    let first = lock(dir.path(), "tui").unwrap();
    let refused = lock(dir.path(), "mcp").unwrap_err();
    assert!(refused.contains("in use"), "{refused}");
    // Windows does not let another handle read a locked file.
    #[cfg(unix)]
    assert!(
        refused.contains(&format!("bacnet tui (pid {})", std::process::id())),
        "{refused}"
    );
    drop(first);
    lock(dir.path(), "mcp").unwrap();
}

/// One front end serves a profile at a time (#3038): whichever holds the
/// marker, a TUI session, a server or a one-shot write, every other is
/// refused, the holder named, until it lets go.
#[test]
fn one_front_end_at_a_time_serves_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (FrontEnd::Tui, "bacnet tui"),
        (FrontEnd::Mcp, "bacnet mcp serve"),
        (FrontEnd::Cli, "a one-shot bacnet write"),
    ];
    for (holder, named) in &cases {
        let held = serving(dir.path(), holder).unwrap();
        for (asking, _) in &cases {
            let refused = serving(dir.path(), asking).unwrap_err();
            assert!(refused.contains(&served_by(named)), "{refused}");
            assert!(refused.contains(SERVING), "{refused}");
            assert!(refused.contains("try again once that ends"), "{refused}");
        }
        drop(held);
    }
    serving(dir.path(), &FrontEnd::Tui).unwrap();
}

/// The marker names its holder as the ledger's lock does, read back from
/// the file; a file that names none gives the generic refusal, and a front
/// end this release doesn't know goes by its own name.
#[test]
fn the_marker_names_its_holder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(SERVING);
    let held = serving(dir.path(), &FrontEnd::Mcp).unwrap();
    // Windows does not let another handle read a locked file.
    #[cfg(unix)]
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("mcp {}", std::process::id())
    );
    drop(held);
    std::fs::write(&path, "").unwrap();
    let unnamed = open(&path).unwrap();
    unnamed.try_lock().unwrap();
    let refused = serving(dir.path(), &FrontEnd::Tui).unwrap_err();
    assert!(
        refused.contains("served by another bacnet process"),
        "{refused}"
    );
    drop(unnamed);
    let later = serving(dir.path(), &FrontEnd::Other("later".into())).unwrap();
    let refused = serving(dir.path(), &FrontEnd::Tui).unwrap_err();
    assert!(refused.contains(&served_by("bacnet later")), "{refused}");
    drop(later);
}

#[test]
fn the_holder_is_read_back() {
    assert_eq!(holder("tui 42\n"), Some(("tui".into(), 42)));
    assert_eq!(holder("mcp 7"), Some(("mcp".into(), 7)));
    assert_eq!(
        holder("42"),
        Some(("tui".into(), 42)),
        "an earlier release's file"
    );
    assert_eq!(holder(""), None);
    assert_eq!(holder("tui"), None);
    assert_eq!(holder("TUI 42"), None);
    assert_eq!(holder("tui 42 extra"), None);
}

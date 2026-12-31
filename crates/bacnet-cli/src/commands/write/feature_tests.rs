//! Without the `tui` feature, which holds the profiles, a `write` or
//! `writem`, or a `delete-object` given a profile (#3130), is refused before
//! anything is sent, naming the feature (#2979).

use clap::{CommandFactory, FromArgMatches};

use super::*;
use crate::core::guard::Reason;

/// The command line `args`, parsed on a large stack as `main` parses it.
fn parsed(args: &'static [&'static str]) -> Cli {
    crate::parse_on_large_stack(move || {
        let mut matches = Cli::command().try_get_matches_from(args).unwrap();
        Cli::from_arg_matches_mut(&mut matches).unwrap()
    })
}

#[test]
fn a_write_without_the_tui_feature_is_refused_naming_it() {
    for args in [
        &[
            "bacnet",
            "--allow-write",
            "write",
            "10.0.0.1",
            "av:1",
            "pv",
            "1",
            "--profile",
            "lab",
        ][..],
        &[
            "bacnet",
            "--allow-write",
            "writem",
            "10.0.0.1",
            "av:1",
            "pv=1",
        ],
        &[
            "bacnet",
            "--allow-write",
            "delete-object",
            "10.0.0.1",
            "file:8",
            "--profile",
            "lab",
        ],
    ] {
        let refusal = profile(&mut parsed(args)).unwrap_err();
        assert_eq!(refusal.reason, Reason::FeatureRequired, "{args:?}");
        let message = &refusal.message;
        assert!(message.contains("'tui' feature"), "{message}");
        assert!(message.ends_with("nothing was sent"), "{message}");
    }
    let read = &["bacnet", "read", "10.0.0.1", "av:1", "pv"];
    assert_eq!(profile(&mut parsed(read)), Ok(()));
    let bare = &["bacnet", "delete-object", "10.0.0.1", "file:8"];
    assert_eq!(profile(&mut parsed(bare)), Ok(()));
}

//! `control` and `reinit` take the password from `--password-stdin`,
//! a bare `--password`'s prompt or `BACNET_PASSWORD`, with the flag's
//! refusals on each (#2915).

use std::io::Cursor;

use clap::error::ErrorKind;

use super::*;
use crate::args::{Cli, Command};

const TWENTY: &str = "éééééééééééééééééééé";
const TWENTY_ONE: &str = "ééééééééééééééééééééé";

/// The derived parser's debug-build frames nearly fill a 1 MiB test
/// thread, so parse where `main` does (#953).
fn parse(args: Vec<&'static str>) -> Result<Cli, clap::Error> {
    crate::parse_on_large_stack(move || {
        use clap::{CommandFactory, FromArgMatches};
        let mut matches = Cli::command().try_get_matches_from(args)?;
        Cli::from_arg_matches_mut(&mut matches)
    })
}

/// Each command head, followed by `options`.
fn heads(options: &[&'static str]) -> Vec<Vec<&'static str>> {
    [
        ["bacnet", "control", "10.0.0.1", "enable"],
        ["bacnet", "dcc", "10.0.0.1", "enable"],
        ["bacnet", "reinit", "10.0.0.1", "warmstart"],
    ]
    .into_iter()
    .map(|head| head.iter().chain(options).copied().collect())
    .collect()
}

/// A command's [`PasswordArgs`].
fn password_args(cli: Cli) -> PasswordArgs {
    match cli.command {
        Some(Command::Control { password, .. } | Command::Reinit { password, .. }) => password,
        other => panic!("not control or reinit: {other:?}"),
    }
}

/// Sources with a set environment value, standard input and a prompt
/// answer, recording whether the prompt was asked.
struct Fake {
    env: Option<OsString>,
    stdin: Cursor<Vec<u8>>,
    prompt: Option<String>,
    prompted: bool,
}

impl Fake {
    fn new() -> Self {
        Self {
            env: None,
            stdin: Cursor::new(Vec::new()),
            prompt: None,
            prompted: false,
        }
    }

    fn with_env(value: &str) -> Self {
        Self {
            env: Some(value.into()),
            ..Self::new()
        }
    }

    fn with_stdin(input: &str) -> Self {
        Self {
            stdin: Cursor::new(input.as_bytes().to_vec()),
            ..Self::new()
        }
    }

    fn with_prompt(answer: &str) -> Self {
        Self {
            prompt: Some(answer.to_owned()),
            ..Self::new()
        }
    }
}

impl PasswordSources for Fake {
    fn env(&self) -> Option<OsString> {
        self.env.clone()
    }

    fn stdin(&mut self) -> &mut dyn BufRead {
        &mut self.stdin
    }

    fn prompt(&mut self) -> Result<String, PasswordRefusal> {
        self.prompted = true;
        self.prompt
            .clone()
            .ok_or_else(|| PasswordRefusal("no prompt here".to_owned()))
    }
}

/// Parse `options` after each command head and resolve with `sources`.
fn resolved(
    options: &[&'static str],
    mut sources: impl FnMut() -> Fake,
) -> Vec<Result<Option<String>, PasswordRefusal>> {
    heads(options)
        .into_iter()
        .map(|line| {
            let mut args = password_args(parse(line).unwrap());
            args.resolve(&mut sources())
                .map(|()| args.value().map(str::to_owned))
        })
        .collect()
}

#[test]
fn password_stdin_reads_the_first_line_without_its_ending() {
    for (input, expected) in [
        ("lab-pass\n", "lab-pass"),
        ("lab-pass\r\n", "lab-pass"),
        ("lab-pass", "lab-pass"),
        ("lab-pass\nsecond line\n", "lab-pass"),
        (" spaced pass \n", " spaced pass "),
    ] {
        for result in resolved(&["--password-stdin"], || Fake::with_stdin(input)) {
            assert_eq!(result.unwrap().as_deref(), Some(expected), "{input:?}");
        }
    }
}

#[test]
fn the_environment_variable_gives_the_password_when_no_flag_does() {
    for result in resolved(&[], || Fake::with_env("lab-pass")) {
        assert_eq!(result.unwrap().as_deref(), Some("lab-pass"));
    }
    // Unset, no password is sent.
    for result in resolved(&[], Fake::new) {
        assert_eq!(result.unwrap(), None);
    }
    // Either flag wins over the environment.
    let both = || Fake {
        env: Some("from-env".into()),
        ..Fake::with_stdin("from-stdin\n")
    };
    for result in resolved(&["--password-stdin"], both) {
        assert_eq!(result.unwrap().as_deref(), Some("from-stdin"));
    }
    for result in resolved(&["--password", "from-flag"], || Fake::with_env("from-env")) {
        assert_eq!(result.unwrap().as_deref(), Some("from-flag"));
    }
}

#[test]
fn a_bare_password_flag_asks_at_the_prompt() {
    for line in heads(&["--password"]) {
        let mut args = password_args(parse(line).unwrap());
        assert_eq!(args.password, Some(None));
        let mut sources = Fake {
            env: Some("from-env".into()),
            ..Fake::with_prompt("typed-pass")
        };
        args.resolve(&mut sources).unwrap();
        assert!(sources.prompted);
        assert_eq!(args.value(), Some("typed-pass"));
    }
    // A value given with the flag asks nothing.
    for line in heads(&["--password", "given"]) {
        let mut args = password_args(parse(line).unwrap());
        let mut sources = Fake::with_prompt("typed-pass");
        args.resolve(&mut sources).unwrap();
        assert!(!sources.prompted);
        assert_eq!(args.value(), Some("given"));
    }
}

#[test]
fn password_stdin_conflicts_with_password() {
    for options in [
        &["--password-stdin", "--password", "lab-pass"][..],
        &["--password", "lab-pass", "--password-stdin"],
        &["--password-stdin", "--password"],
    ] {
        for line in heads(options) {
            let error = parse(line).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ArgumentConflict, "{options:?}");
            assert!(!error.to_string().contains("lab-pass"), "{error}");
        }
    }
}

/// Each source refuses an empty password and one over 20 characters, and
/// no refusal repeats the password. Twenty multi-octet characters pass.
#[test]
fn every_source_refuses_an_empty_or_over_long_password() {
    type Source = (&'static [&'static str], fn(&str) -> Fake);
    let sources: [Source; 3] = [
        (&["--password-stdin"], |text| {
            Fake::with_stdin(&format!("{text}\n"))
        }),
        (&[], Fake::with_env),
        (&["--password"], Fake::with_prompt),
    ];
    for (options, source) in sources {
        for result in resolved(options, || source(TWENTY)) {
            assert_eq!(result.unwrap().as_deref(), Some(TWENTY), "{options:?}");
        }
        for result in resolved(options, || source(TWENTY_ONE)) {
            let text = result.unwrap_err().to_string();
            assert!(text.contains("20-character limit"), "{options:?}: {text}");
            assert!(!text.contains("éé"), "the password leaked: {text}");
        }
        for result in resolved(options, || source("")) {
            let text = result.unwrap_err().to_string();
            assert!(text.contains("empty password"), "{options:?}: {text}");
        }
    }
}

#[test]
fn password_stdin_refuses_input_that_ends_first() {
    for result in resolved(&["--password-stdin"], || Fake::with_stdin("")) {
        let text = result.unwrap_err().to_string();
        assert!(text.contains("ended before a password"), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn a_password_variable_that_is_not_unicode_is_refused() {
    use std::os::unix::ffi::OsStringExt;
    let bad = || Fake {
        env: Some(OsString::from_vec(vec![b'p', 0xff, b'w'])),
        ..Fake::new()
    };
    for result in resolved(&[], bad) {
        let text = result.unwrap_err().to_string();
        assert!(text.contains("not valid Unicode"), "{text}");
    }
}

/// A build without the prompt names the two other ways in.
#[test]
fn the_missing_prompt_names_the_other_sources() {
    assert!(NO_PROMPT.contains("--password-stdin"), "{NO_PROMPT}");
    assert!(NO_PROMPT.contains(PASSWORD_ENV), "{NO_PROMPT}");
}

/// Debug output shows whether a password is there, never its text.
#[test]
fn debug_output_masks_the_password() {
    for options in [&["--password", "lab-pass"][..], &["--password-stdin"]] {
        let mut args = password_args(parse(heads(options).remove(0)).unwrap());
        args.resolve(&mut Fake::with_stdin("lab-pass\n")).unwrap();
        let shown = format!("{args:?} {args:#?}");
        assert!(!shown.contains("lab-pass"), "{shown}");
        assert!(shown.contains("\"***\""), "{shown}");
    }
}

#[cfg(feature = "tui")]
mod prompt_keys {
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

    use super::super::prompt::collect;

    fn press(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn typed(events: Vec<Event>) -> Result<String, String> {
        let mut events = events.into_iter();
        collect(|| Ok(events.next().expect("the prompt read past Enter")))
            .map_err(|error| error.map_or_else(|io| io.to_string(), |r| r.to_string()))
    }

    #[test]
    fn the_prompt_reads_up_to_enter_with_backspace() {
        let mut events: Vec<Event> = "ab".chars().map(|c| press(KeyCode::Char(c))).collect();
        events.push(Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('z'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        )));
        events.push(Event::FocusGained);
        events.push(press(KeyCode::Backspace));
        events.push(Event::Key(KeyEvent::new(
            KeyCode::Char('C'),
            KeyModifiers::SHIFT,
        )));
        events.push(press(KeyCode::Enter));
        assert_eq!(typed(events).unwrap(), "aC");
    }

    #[test]
    fn ctrl_c_ctrl_d_and_esc_cancel_the_prompt() {
        for cancel in [
            Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Event::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
            press(KeyCode::Esc),
        ] {
            let error = typed(vec![press(KeyCode::Char('a')), cancel]).unwrap_err();
            assert!(error.contains("cancelled"), "{error}");
        }
    }

    /// Typing stops growing one past the limit, which is enough for the
    /// over-long refusal.
    #[test]
    fn the_prompt_keeps_one_character_past_the_limit() {
        let mut events: Vec<Event> = (0..30).map(|_| press(KeyCode::Char('x'))).collect();
        events.push(press(KeyCode::Enter));
        assert_eq!(typed(events).unwrap().chars().count(), 21);
    }
}

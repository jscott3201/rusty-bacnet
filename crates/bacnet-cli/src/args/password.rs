//! Where `control`, `reinit` and `sc-cert activate` take the device's
//! password from (#2915).
//!
//! A `--password` value can be read by other local users (`ps`) and stays
//! in shell history, so the password can also come from:
//! - `--password-stdin`: the first line of standard input, without its line
//!   ending;
//! - `--password` with no value: the `BACNET_PASSWORD` environment variable
//!   when it is set, else typed at a prompt that doesn't echo it. Only builds
//!   with the `tui` feature, which carry crossterm, have the prompt; any
//!   other build refuses the bare flag when the variable isn't set.
//!
//! With neither flag no password is sent, whatever the environment holds:
//! an exported password is never sent to a target unless the command line
//! asks for it.
//!
//! Each source has the flag's refusals: an empty password and one over
//! [`MAX_PASSWORD_CHARS`] characters are refused before anything is sent,
//! and no refusal repeats the password. `sc-cert activate` refuses
//! `--password-stdin` ([`STDIN_AT_A_TERMINAL`]).

use std::ffi::OsString;
use std::fmt;
use std::io::BufRead;

use bacnet_services::device_mgmt::{MAX_PASSWORD_CHARS, password_valid};
use clap::builder::TypedValueParser;

/// The environment variable a bare `--password` reads the password from.
pub(crate) const PASSWORD_ENV: &str = "BACNET_PASSWORD";

/// Why a bare `--password` is refused in a build without the prompt.
#[cfg(any(test, not(feature = "tui")))]
pub(crate) const NO_PROMPT: &str = "--password with no value reads BACNET_PASSWORD, which \
     isn't set, or asks at a prompt, which this build of bacnet lacks (it needs the tui \
     feature); set BACNET_PASSWORD or use --password-stdin";

/// The password options of `control`, `reinit` and `sc-cert activate`.
#[derive(Clone, Default, clap::Args)]
pub(crate) struct PasswordArgs {
    /// Password, at most 20 characters. Give the flag with no value (last,
    /// after the target) to read BACNET_PASSWORD or, when it isn't set, to
    /// type the password at a prompt that doesn't echo it. A value given here
    /// can be read by other local users and stays in shell history: prefer
    /// the bare flag or --password-stdin. Without either flag no password is
    /// sent.
    #[arg(long, value_name = "PASSWORD", num_args = 0..=1, value_parser = DevicePassword)]
    password: Option<Option<String>>,
    /// Read the password from the first line of standard input.
    #[arg(long, conflicts_with = "password")]
    password_stdin: bool,
    /// The password to send, once [`PasswordArgs::resolve`] has read it.
    #[arg(skip)]
    resolved: Option<String>,
}

impl fmt::Debug for PasswordArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mask = |password: Option<&String>| password.map(|_| "***");
        f.debug_struct("PasswordArgs")
            .field(
                "password",
                &self.password.as_ref().map(|p| mask(p.as_ref())),
            )
            .field("password_stdin", &self.password_stdin)
            .field("resolved", &mask(self.resolved.as_ref()))
            .finish()
    }
}

/// Where a password comes from besides the command line itself.
pub(crate) trait PasswordSources {
    /// [`PASSWORD_ENV`]'s value, when it is set.
    fn env(&self) -> Option<OsString>;
    /// Standard input, for `--password-stdin`.
    fn stdin(&mut self) -> &mut dyn BufRead;
    /// Ask at the terminal without echo, for a bare `--password`.
    fn prompt(&mut self) -> Result<String, PasswordRefusal>;
}

/// The process's own environment, standard input and terminal.
pub(crate) struct ProcessPasswords(std::io::StdinLock<'static>);

impl ProcessPasswords {
    /// The sources a `bacnet` process reads.
    pub(crate) fn new() -> Self {
        Self(std::io::stdin().lock())
    }
}

impl PasswordSources for ProcessPasswords {
    fn env(&self) -> Option<OsString> {
        std::env::var_os(PASSWORD_ENV)
    }

    fn stdin(&mut self) -> &mut dyn BufRead {
        &mut self.0
    }

    fn prompt(&mut self) -> Result<String, PasswordRefusal> {
        ask_unechoed()
    }
}

#[cfg(feature = "tui")]
use prompt::ask as ask_unechoed;

/// A build without the `tui` feature has no prompt: it refuses.
#[cfg(not(feature = "tui"))]
fn ask_unechoed() -> Result<String, PasswordRefusal> {
    Err(PasswordRefusal(NO_PROMPT.to_owned()))
}

/// Resolve the password of a `control`, `reinit` or `sc-cert activate`
/// command line ([`PasswordArgs::resolve`]); no other command carries one.
pub(crate) fn resolve(
    cli: &mut super::Cli,
    sources: &mut dyn PasswordSources,
) -> Result<(), PasswordRefusal> {
    match &mut cli.command {
        Some(super::Command::ScCert {
            step: super::ScCertStep::Activate { password, .. },
        }) if password.password_stdin => Err(PasswordRefusal(STDIN_AT_A_TERMINAL.to_owned())),
        Some(
            super::Command::Control { password, .. }
            | super::Command::Reinit { password, .. }
            | super::Command::ScCert {
                step: super::ScCertStep::Activate { password, .. },
            },
        ) => password.resolve(sources),
        _ => Ok(()),
    }
}

/// Why `sc-cert activate` refuses `--password-stdin`, before anything is
/// read: the step reads the device instance from the terminal, so its
/// standard input is never a pipe, and a line typed there would echo.
pub(crate) const STDIN_AT_A_TERMINAL: &str = "sc-cert activate takes no --password-stdin: \
     the step is confirmed by typing the device instance at a terminal, so standard input is \
     that terminal, not a pipe; give --password with no value to read BACNET_PASSWORD or to \
     type the password at a prompt that doesn't echo it";

/// A password refused before anything is sent. Its text never holds the
/// password.
#[derive(Debug)]
pub(crate) struct PasswordRefusal(String);

impl fmt::Display for PasswordRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PasswordRefusal {}

impl PasswordArgs {
    /// Read the password from where the options say: `--password-stdin`,
    /// the value of `--password`, or for a bare `--password`
    /// [`PASSWORD_ENV`] and else the prompt. Neither flag sends none. Called
    /// once, after the write guard and before anything is sent.
    pub(crate) fn resolve(
        &mut self,
        sources: &mut dyn PasswordSources,
    ) -> Result<(), PasswordRefusal> {
        self.resolved = match (&self.password, self.password_stdin) {
            (_, true) => Some(checked("--password-stdin", first_line(sources.stdin())?)?),
            (Some(Some(value)), false) => Some(checked("--password", value.clone())?),
            (Some(None), false) => match sources.env() {
                Some(value) => {
                    let value = value.into_string().map_err(|_| {
                        PasswordRefusal(format!("{PASSWORD_ENV} is not valid Unicode"))
                    })?;
                    Some(checked(PASSWORD_ENV, value)?)
                }
                None => Some(checked("the password prompt", sources.prompt()?)?),
            },
            (None, false) => None,
        };
        Ok(())
    }

    /// The password to send, once resolved; `None` sends none.
    pub(crate) fn value(&self) -> Option<&str> {
        self.resolved.as_deref()
    }
}

/// The first line of `input` without its line ending (`\n` or `\r\n`).
fn first_line(input: &mut dyn BufRead) -> Result<String, PasswordRefusal> {
    let mut line = String::new();
    match input.read_line(&mut line) {
        Ok(0) => Err(PasswordRefusal(
            "--password-stdin: standard input ended before a password".to_owned(),
        )),
        Ok(_) => {
            let line = line.strip_suffix('\n').unwrap_or(&line);
            Ok(line.strip_suffix('\r').unwrap_or(line).to_owned())
        }
        Err(error) => Err(PasswordRefusal(format!(
            "--password-stdin: reading standard input failed ({})",
            error.kind()
        ))),
    }
}

/// `password` if the requests can carry it, else the refusal `--password`
/// itself gives at parse time, naming `source`.
fn checked(source: &str, password: String) -> Result<String, PasswordRefusal> {
    if password_valid(&password) {
        return Ok(password);
    }
    Err(PasswordRefusal(
        if password.is_empty() && source == PASSWORD_ENV {
            // The variable is read only for a bare --password.
            format!(
                "{source} holds an empty password; set the password there, or leave out \
                 --password to send none"
            )
        } else if password.is_empty() {
            format!("{source} gave an empty password; give none to send no password")
        } else {
            format!("{source} gave a password over the {MAX_PASSWORD_CHARS}-character limit")
        },
    ))
}

/// The `--password` value parser: refused at parse time when longer than
/// the requests carry (#2085) or empty (#2094), so nothing is resolved or
/// sent. Its error names the limit but never echoes the password, which
/// clap's mapped parsers would.
#[derive(Clone, Copy)]
struct DevicePassword;

impl TypedValueParser for DevicePassword {
    type Value = String;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<String, clap::Error> {
        let password = clap::builder::StringValueParser::new().parse_ref(cmd, arg, value)?;
        if password_valid(&password) {
            return Ok(password);
        }
        let name = arg.map_or_else(|| "--password".to_owned(), ToString::to_string);
        let why = if password.is_empty() {
            format!("{name} is empty; leave it out to send no password\n")
        } else {
            format!("{name} exceeds the {MAX_PASSWORD_CHARS}-character limit\n")
        };
        Err(clap::Error::raw(clap::error::ErrorKind::ValueValidation, why).with_cmd(cmd))
    }
}

/// The prompt behind a bare `--password`, on crossterm's raw mode, which
/// turns the terminal's echo off.
#[cfg(feature = "tui")]
mod prompt {
    use std::io::{IsTerminal, Write};

    use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use ratatui::crossterm::terminal;

    use super::{MAX_PASSWORD_CHARS, PasswordRefusal};

    /// Ask for the password on stderr and read it from the terminal,
    /// unechoed. Refused when stdin is not a terminal.
    pub(super) fn ask() -> Result<String, PasswordRefusal> {
        if !std::io::stdin().is_terminal() {
            return Err(PasswordRefusal(
                "--password with no value reads BACNET_PASSWORD, which isn't set, or asks at \
                 a terminal, which standard input isn't; set BACNET_PASSWORD or use \
                 --password-stdin"
                    .to_owned(),
            ));
        }
        let failed = |error: std::io::Error| {
            PasswordRefusal(format!("the password prompt failed ({})", error.kind()))
        };
        let mut stderr = std::io::stderr();
        let _ = write!(stderr, "Password: ");
        let _ = stderr.flush();
        terminal::enable_raw_mode().map_err(failed)?;
        let typed = collect(event::read);
        // Restore the terminal before anything else, whatever was typed.
        let restored = terminal::disable_raw_mode();
        let _ = writeln!(stderr);
        restored.map_err(failed)?;
        typed.map_err(|error| error.unwrap_or_else(failed))
    }

    /// The text typed up to Enter, from `next`'s events. Backspace erases a
    /// character; Ctrl+C, Ctrl+D and Esc cancel. Control and Alt together
    /// with a character are that character: Windows reports AltGr so. A
    /// character past one over the limit is dropped: the refusal of an
    /// over-long password needs only to see that there were more.
    pub(super) fn collect(
        mut next: impl FnMut() -> std::io::Result<Event>,
    ) -> Result<String, Result<PasswordRefusal, std::io::Error>> {
        let mut typed = String::new();
        loop {
            let Event::Key(key) = next().map_err(Err)? else {
                continue;
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            // AltGr arrives as Control and Alt together on Windows.
            let control = key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT);
            match key.code {
                KeyCode::Enter => return Ok(typed),
                KeyCode::Backspace => {
                    typed.pop();
                }
                KeyCode::Esc => return Err(Ok(cancelled())),
                KeyCode::Char('c' | 'd') if control => return Err(Ok(cancelled())),
                KeyCode::Char(ch) if !control && typed.chars().count() <= MAX_PASSWORD_CHARS => {
                    typed.push(ch);
                }
                _ => {}
            }
        }
    }

    fn cancelled() -> PasswordRefusal {
        PasswordRefusal("the password prompt was cancelled; nothing was sent".to_owned())
    }
}

#[cfg(test)]
#[path = "password_tests.rs"]
mod tests;

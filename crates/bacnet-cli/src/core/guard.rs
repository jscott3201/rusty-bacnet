//! The write guard for one-shot commands (#972): a command that isn't a
//! [read](bacnet_tool::class::Class::Read) needs `--allow-write`, and a
//! device-management one also needs `--yes`, or the target typed at a
//! terminal. A refused command sends nothing. `write` and `writem` go on
//! through [`crate::commands::write`] (#2979): a profile, and a
//! confirmation by the tier of what they send (`confirm_tier`, with the
//! `tui` feature).

use std::io::{BufRead, IsTerminal, Write};

use serde::Serialize;

use bacnet_ops::target::{Target, parse_target};
use bacnet_tool::class::Class;
use bacnet_tool::safety::Tier;

/// The process exit status of a refused one-shot command.
/// 1 is a runtime error, 2 a usage error from clap, and 3 an `sc-check`
/// that could not complete.
pub(crate) const EXIT_REFUSED: u8 = 4;

/// What the command line allows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Policy {
    /// `--allow-write`.
    pub(crate) allow_write: bool,
    /// `--yes`.
    pub(crate) yes: bool,
    /// `--accept-tier`: the highest tier a `write` or `writem` may send
    /// at without a typed confirmation (#2979). `--yes` never stands in
    /// for it.
    #[cfg_attr(not(feature = "tui"), allow(dead_code))]
    pub(crate) accept: Option<Tier>,
}

/// Where a device-management confirmation comes from.
pub(crate) trait Confirm {
    /// True when a person can answer: stdin is a terminal.
    fn interactive(&self) -> bool;
    /// Show `prompt` and read one line; `None` at the end of input.
    fn ask(&mut self, prompt: &str) -> Option<String>;
}

/// The process's own stdin, prompting on stderr.
pub(crate) struct Stdin;

impl Confirm for Stdin {
    fn interactive(&self) -> bool {
        std::io::stdin().is_terminal()
    }

    fn ask(&mut self, prompt: &str) -> Option<String> {
        let mut stderr = std::io::stderr().lock();
        let _ = write!(stderr, "{prompt}");
        let _ = stderr.flush();
        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line),
        }
    }
}

/// Why a command was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
// Without the `tui` feature a write is refused for it alone.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub(crate) enum Reason {
    /// `--allow-write` is missing (and maybe `--yes` too).
    AllowWriteRequired,
    /// Device management with stdin not a terminal, without `--yes`.
    YesRequired,
    /// The typed confirmation didn't match, or input ended.
    NotConfirmed,
    /// The command has no class, so it is not run.
    Unclassified,
    /// `write` or `writem` without `--profile`, whose workspace keeps the
    /// ledger and the audit log (#2979).
    ProfileRequired,
    /// `write` or `writem` in a build without the `tui` feature, which
    /// holds the profiles.
    #[cfg_attr(feature = "tui", allow(dead_code))]
    FeatureRequired,
    /// Transport flags beside `--profile`: the profile's transport is used.
    TransportFlags,
    /// The profile named can't be loaded, or its workspace made.
    ProfileUnusable,
    /// The profile was never authorized in the TUI, or its authorization
    /// doesn't cover its write policy now.
    ProfileNotAuthorized,
    /// The profile sets `writes = "never"`.
    WritesNever,
    /// The OS user can't be named in the write ledger: over 256 bytes, or
    /// holding a control character.
    PrincipalUnusable,
    /// Another front end holds the profile's workspace (or its audit log
    /// can't be opened).
    WorkspaceLocked,
    /// The workspace's ledger file was refused or couldn't be read (#2985).
    LedgerUnusable,
    /// The planner refuses or blocks the change (a relinquish of a value
    /// with no priority array, or priority 6 without `dangerous`, say).
    Blocked,
    /// A write for a person only (a Command object's Present_Value, say)
    /// with stdin not a terminal: it goes only after the typed T3
    /// confirmation, which `--accept-tier` doesn't stand in for.
    PersonOnly,
    /// A T2 or T3 change with stdin not a terminal and no `--accept-tier`
    /// that covers its tier.
    TierNotAccepted,
}

/// A refused command. Its JSON form is the stable shape documented in
/// docs/CLI.md ("Write guard").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Refusal {
    /// Always `"refused"`.
    error: &'static str,
    /// Why.
    pub(crate) reason: Reason,
    /// The command as its canonical name (or the word given).
    pub(crate) command: String,
    /// Its class, `null` when it has none.
    pub(crate) class: Option<Class>,
    /// The flags that would have let it run.
    pub(crate) missing: Vec<&'static str>,
    /// The change's tier (`T1`, `T2` or `T3`), for a `write` or `writem`
    /// refused once it was planned; left out otherwise.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "tier_name")]
    pub(crate) tier: Option<Tier>,
    /// A sentence for people.
    pub(crate) message: String,
    /// Why the refusal isn't in the profile's audit log, when recording it
    /// there failed (#2979); left out otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) audit: Option<String>,
}

impl Refusal {
    fn new(
        reason: Reason,
        command: &str,
        class: Option<Class>,
        missing: Vec<&'static str>,
    ) -> Self {
        let what = class.map_or("an unclassified".to_string(), |class| {
            format!("a {}", class.name())
        });
        let message = match reason {
            Reason::AllowWriteRequired | Reason::YesRequired => {
                let why = if missing.contains(&"--yes") {
                    " (stdin is not a terminal, so it can't be confirmed by typing)"
                } else {
                    ""
                };
                format!(
                    "{command} is {what} command and needs {}{why}; nothing was sent",
                    missing.join(" and ")
                )
            }
            Reason::NotConfirmed => format!("{command} was not confirmed; nothing was sent"),
            Reason::Unclassified => format!("{command} is {what} command; nothing was sent"),
            // The write stage's reasons carry their own message (`because`).
            _ => format!("{command} was refused; nothing was sent"),
        };
        Self::because(reason, command, class, missing, message)
    }

    /// A refusal for `reason` with its own `message`, which says that
    /// nothing was sent.
    pub(crate) fn because(
        reason: Reason,
        command: &str,
        class: Option<Class>,
        missing: Vec<&'static str>,
        message: String,
    ) -> Self {
        Self {
            error: "refused",
            reason,
            command: command.to_string(),
            class,
            missing,
            tier: None,
            message,
            audit: None,
        }
    }

    /// The single-line JSON form.
    pub(crate) fn to_json(&self) -> String {
        bacnet_ops::format::json::compact(self).expect("a refusal serializes")
    }

    /// The JSON form, for an audit record's `why`.
    #[cfg(feature = "tui")]
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("a refusal serializes")
    }
}

/// A refusal's tier as its name, `T1` to `T3`.
fn tier_name<S: serde::Serializer>(tier: &Option<Tier>, serializer: S) -> Result<S::Ok, S::Error> {
    match tier {
        Some(tier) => serializer.collect_str(&format_args!("{tier:?}")),
        None => serializer.serialize_none(),
    }
}

/// A write refused once it was planned (#2979) comes back from the network
/// path as an error, which `main` prints as a refusal.
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

/// What to type to confirm device management of `target`: its device
/// instance when it names one, otherwise the target as given, as the TUI
/// asks for a device instance (or a BBMD address) at T3.
fn confirmation(target: &str) -> (String, String) {
    match parse_target(target) {
        Ok(Target::Instance(instance) | Target::Routed { instance, .. }) => (
            format!("the device instance ({instance})"),
            instance.to_string(),
        ),
        _ => (format!("the target ({target})"), target.to_string()),
    }
}

/// May `command` (a one-shot subcommand name) of `class`
/// run under `policy`? The caller gives the class: [`bacnet_tool::class::of`] by name,
/// or [`bacnet_tool::class::of_subscribe`] when the arguments decide it. `None` refuses
/// it as unclassified. `target` is what a device-management confirmation
/// names. Device management asks `confirm` only when the flags allow it
/// and `--yes` is absent at a terminal.
pub(crate) fn check(
    command: &str,
    class: Option<Class>,
    target: Option<&str>,
    policy: Policy,
    confirm: &mut dyn Confirm,
) -> Result<(), Refusal> {
    let refuse = |reason, class, missing| Err(Refusal::new(reason, command, class, missing));
    let Some(class) = class else {
        return refuse(Reason::Unclassified, None, vec![]);
    };
    match class {
        Class::Read => Ok(()),
        Class::Write if policy.allow_write => Ok(()),
        Class::Write => refuse(
            Reason::AllowWriteRequired,
            Some(class),
            vec!["--allow-write"],
        ),
        Class::DeviceManagement => {
            let interactive = confirm.interactive();
            if !policy.allow_write {
                let mut missing = vec!["--allow-write"];
                if !policy.yes && !interactive {
                    missing.push("--yes");
                }
                return refuse(Reason::AllowWriteRequired, Some(class), missing);
            }
            if policy.yes {
                return Ok(());
            }
            if !interactive {
                return refuse(Reason::YesRequired, Some(class), vec!["--yes"]);
            }
            let Some(target) = target else {
                return refuse(Reason::NotConfirmed, Some(class), vec![]);
            };
            let (what, expected) = confirmation(target);
            let prompt = format!(
                "{command} is a device-management command. Type {what} and Enter to send: "
            );
            match confirm.ask(&prompt) {
                Some(answer) if answer.trim() == expected => Ok(()),
                _ => refuse(Reason::NotConfirmed, Some(class), vec![]),
            }
        }
    }
}

/// How a `write` or `writem` planned at `tier` on device `device` is
/// confirmed (#2979). T1 goes on `--allow-write` alone, and T2 or T3 when
/// `--accept-tier` covers it. Otherwise, at a terminal, the `preview` is
/// shown and the TUI's confirmation asked for: `y` at T2, the device
/// instance typed at T3. Off a terminal it is refused, naming the flag;
/// `--yes` never stands in for it. `why` says why the change is above T1.
/// True when a person confirmed it here, so its targets are read again
/// before anything is sent.
#[cfg(feature = "tui")]
pub(crate) fn confirm_tier(
    command: &str,
    (tier, why): (Tier, Option<&str>),
    device: u32,
    policy: Policy,
    confirm: &mut dyn Confirm,
    preview: impl FnOnce() -> String,
) -> Result<bool, Refusal> {
    if tier == Tier::T1 || policy.accept.is_some_and(|accept| accept >= tier) {
        return Ok(false);
    }
    let refuse = |reason, missing, message| {
        let mut refusal = Refusal::because(reason, command, Some(Class::Write), missing, message);
        refusal.tier = Some(tier);
        Err(refusal)
    };
    let flag = match tier {
        Tier::T3 => "--accept-tier t3",
        _ => "--accept-tier t2",
    };
    if !confirm.interactive() {
        let why = why.map(|why| format!(": {why}")).unwrap_or_default();
        let message = format!(
            "{command} is a {tier:?} change{why}; it needs {flag} (stdin is not a terminal, so \
             it can't be confirmed by typing, and --yes doesn't cover it); nothing was sent"
        );
        return refuse(Reason::TierNotAccepted, vec![flag], message);
    }
    let (what, expected) = match tier {
        Tier::T3 => (
            format!("the device instance ({device})"),
            device.to_string(),
        ),
        _ => ("y".to_string(), "y".to_string()),
    };
    let prompt = format!("{}\nType {what} and Enter to send: ", preview());
    match confirm.ask(&prompt) {
        Some(answer) if answer.trim() == expected => Ok(true),
        _ => refuse(
            Reason::NotConfirmed,
            vec![],
            format!("{command} was not confirmed; nothing was sent"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`super::check`], classified by name.
    fn check(
        command: &str,
        target: Option<&str>,
        policy: Policy,
        confirm: &mut dyn Confirm,
    ) -> Result<(), Refusal> {
        super::check(
            command,
            bacnet_tool::class::of(command),
            target,
            policy,
            confirm,
        )
    }

    /// A terminal, or not, with typed answers.
    struct Fake {
        interactive: bool,
        answers: Vec<&'static str>,
        prompts: Vec<String>,
    }

    impl Fake {
        fn new(interactive: bool, answers: &[&'static str]) -> Self {
            Self {
                interactive,
                answers: answers.iter().rev().copied().collect(),
                prompts: vec![],
            }
        }
    }

    impl Confirm for Fake {
        fn interactive(&self) -> bool {
            self.interactive
        }
        fn ask(&mut self, prompt: &str) -> Option<String> {
            self.prompts.push(prompt.to_string());
            self.answers.pop().map(str::to_string)
        }
    }

    const NONE: Policy = Policy {
        allow_write: false,
        yes: false,
        accept: None,
    };
    const ALLOW: Policy = Policy {
        allow_write: true,
        yes: false,
        accept: None,
    };
    const BOTH: Policy = Policy {
        allow_write: true,
        yes: true,
        accept: None,
    };

    fn reason(result: Result<(), Refusal>) -> Option<(Reason, Vec<&'static str>)> {
        result.err().map(|r| (r.reason, r.missing))
    }

    #[test]
    fn reads_need_nothing_and_writes_need_allow_write() {
        for interactive in [false, true] {
            let mut tty = Fake::new(interactive, &[]);
            assert_eq!(check("read", None, NONE, &mut tty), Ok(()));
            assert_eq!(check("subscribe", None, NONE, &mut tty), Ok(()));
            for write in [
                "write",
                "wp",
                "writem",
                "file-write",
                "time-sync",
                "unregister",
            ] {
                assert_eq!(
                    reason(check(write, None, NONE, &mut tty)),
                    Some((Reason::AllowWriteRequired, vec!["--allow-write"])),
                    "{write}"
                );
                assert_eq!(check(write, None, ALLOW, &mut tty), Ok(()), "{write}");
            }
            assert!(tty.prompts.is_empty(), "a write never prompts");
        }
    }

    #[test]
    fn device_management_off_a_terminal_needs_yes() {
        let mut pipe = Fake::new(false, &["1234"]);
        for command in ["control", "dcc", "reinit"] {
            assert_eq!(
                reason(check(command, Some("1234"), NONE, &mut pipe)),
                Some((Reason::AllowWriteRequired, vec!["--allow-write", "--yes"]))
            );
            assert_eq!(
                reason(check(command, Some("1234"), ALLOW, &mut pipe)),
                Some((Reason::YesRequired, vec!["--yes"]))
            );
            assert_eq!(check(command, Some("1234"), BOTH, &mut pipe), Ok(()));
        }
        assert!(pipe.prompts.is_empty(), "nothing is asked off a terminal");
    }

    #[test]
    fn device_management_at_a_terminal_types_the_device_instance() {
        // Without --allow-write it is refused before any prompt.
        let mut tty = Fake::new(true, &["1234"]);
        assert_eq!(
            reason(check("reinit", Some("1234"), NONE, &mut tty)),
            Some((Reason::AllowWriteRequired, vec!["--allow-write"]))
        );
        assert!(tty.prompts.is_empty());
        assert_eq!(check("reinit", Some("1234"), ALLOW, &mut tty), Ok(()));
        assert_eq!(
            tty.prompts,
            [
                "reinit is a device-management command. Type the device instance (1234) and Enter to send: "
            ]
        );
        // A routed target types its instance; an address types itself.
        let mut tty = Fake::new(true, &["77\n", "10.0.0.5:47808\n"]);
        assert_eq!(check("dcc", Some("2:77"), ALLOW, &mut tty), Ok(()));
        assert_eq!(
            check("dcc", Some("10.0.0.5:47808"), ALLOW, &mut tty),
            Ok(())
        );
        // A wrong answer, or the end of input, declines.
        let mut tty = Fake::new(true, &["123"]);
        for _ in 0..2 {
            assert_eq!(
                reason(check("reinit", Some("1234"), ALLOW, &mut tty)),
                Some((Reason::NotConfirmed, vec![]))
            );
        }
        // --yes skips the prompt.
        let mut tty = Fake::new(true, &[]);
        assert_eq!(check("reinit", Some("1234"), BOTH, &mut tty), Ok(()));
        assert!(tty.prompts.is_empty());
    }

    #[test]
    fn an_unknown_command_is_refused() {
        let mut tty = Fake::new(true, &[]);
        assert_eq!(
            reason(check("frobnicate", None, BOTH, &mut tty)),
            Some((Reason::Unclassified, vec![]))
        );
    }

    /// The JSON shape scripts parse, documented in docs/CLI.md.
    #[test]
    fn the_json_refusal_shape_is_stable() {
        let mut pipe = Fake::new(false, &[]);
        let refusal = check("reinit", Some("1234"), NONE, &mut pipe).unwrap_err();
        assert_eq!(
            refusal.to_json(),
            concat!(
                r#"{"error":"refused","reason":"allow-write-required","command":"reinit","#,
                r#""class":"device-management","missing":["--allow-write","--yes"],"#,
                r#""message":"reinit is a device-management command and needs --allow-write "#,
                r#"and --yes (stdin is not a terminal, so it can't be confirmed by typing); "#,
                r#"nothing was sent"}"#
            )
        );
        let refusal = check("write", None, NONE, &mut pipe).unwrap_err();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&refusal.to_json()).unwrap(),
            serde_json::json!({
                "error": "refused",
                "reason": "allow-write-required",
                "command": "write",
                "class": "write",
                "missing": ["--allow-write"],
                "message": "write is a write command and needs --allow-write; nothing was sent",
            })
        );
        let reasons = [
            check("reinit", Some("1"), ALLOW, &mut pipe).unwrap_err(),
            check("reinit", None, ALLOW, &mut Fake::new(true, &[])).unwrap_err(),
            check("frobnicate", None, NONE, &mut pipe).unwrap_err(),
        ]
        .map(|r| serde_json::to_value(&r).unwrap());
        assert_eq!(reasons[0]["reason"], "yes-required");
        assert_eq!(reasons[1]["reason"], "not-confirmed");
        assert_eq!(reasons[2]["reason"], "unclassified");
        assert_eq!(reasons[2]["class"], serde_json::Value::Null);
    }
}

#[cfg(all(test, feature = "tui"))]
#[path = "guard_tier_tests.rs"]
pub(crate) mod tier_tests;

//! [`confirm_tier`]: a one-shot `write` or `writem` confirmed by the tier of
//! what it sends (#2979), at a terminal and off one, with and without
//! `--accept-tier`, and `--yes` never standing in for it.

use super::*;

/// A terminal, or not, with the answers typed at it and the prompts it
/// showed. The TUI's tests of a one-shot write use it too.
pub(crate) struct Typed {
    interactive: bool,
    answers: Vec<&'static str>,
    /// Every prompt shown, in order.
    pub(crate) prompts: Vec<String>,
}

impl Typed {
    /// A terminal (`interactive`) or a pipe, with `answers` to type in
    /// order; input ends after the last.
    pub(crate) fn new(interactive: bool, answers: &[&'static str]) -> Self {
        Self {
            interactive,
            answers: answers.iter().rev().copied().collect(),
            prompts: vec![],
        }
    }
}

impl Confirm for Typed {
    fn interactive(&self) -> bool {
        self.interactive
    }
    fn ask(&mut self, prompt: &str) -> Option<String> {
        self.prompts.push(prompt.to_string());
        self.answers.pop().map(|answer| format!("{answer}\n"))
    }
}

/// `--allow-write`, with `--accept-tier` at `accept` and `--yes` as given.
fn policy(accept: Option<Tier>, yes: bool) -> Policy {
    Policy {
        allow_write: true,
        yes,
        accept,
    }
}

const PREVIEW: &str = "Confirm this write to device 100";

/// [`confirm_tier`] of `writem` to device 100 at `tier`, its preview
/// [`PREVIEW`].
fn confirmed(tier: Tier, policy: Policy, typed: &mut Typed) -> Result<bool, Refusal> {
    let why = (tier > Tier::T1).then_some("a batch");
    confirm_tier("writem", (tier, why), 100, policy, typed, || {
        PREVIEW.to_string()
    })
}

/// T1 goes on `--allow-write` alone, at a terminal or not, and asks
/// nothing; so does a tier `--accept-tier` covers.
#[test]
fn t1_and_an_accepted_tier_go_without_asking() {
    for interactive in [false, true] {
        let mut typed = Typed::new(interactive, &[]);
        let cases = [
            (Tier::T1, None),
            (Tier::T1, Some(Tier::T3)),
            (Tier::T2, Some(Tier::T2)),
            (Tier::T2, Some(Tier::T3)),
            (Tier::T3, Some(Tier::T3)),
        ];
        for (tier, accept) in cases {
            let sent = confirmed(tier, policy(accept, false), &mut typed);
            assert_eq!(sent, Ok(false), "{tier:?} {accept:?} {interactive}");
        }
        assert!(typed.prompts.is_empty(), "{:?}", typed.prompts);
    }
}

/// Off a terminal a T2 or T3 change without the flag that covers it is
/// refused, naming exactly that flag and the tier; `--yes` doesn't cover
/// it, nor does `--accept-tier t2` a T3 change.
#[test]
fn off_a_terminal_each_tier_names_its_flag() {
    for (tier, accept, yes, flag) in [
        (Tier::T2, None, false, "--accept-tier t2"),
        (Tier::T2, None, true, "--accept-tier t2"),
        (Tier::T3, None, false, "--accept-tier t3"),
        (Tier::T3, None, true, "--accept-tier t3"),
        (Tier::T3, Some(Tier::T2), false, "--accept-tier t3"),
    ] {
        let mut piped = Typed::new(false, &["y", "100"]);
        let refusal = confirmed(tier, policy(accept, yes), &mut piped).unwrap_err();
        assert_eq!(refusal.reason, Reason::TierNotAccepted);
        assert_eq!(refusal.missing, [flag]);
        assert_eq!(refusal.tier, Some(format!("{tier:?}")));
        assert!(refusal.message.contains(flag), "{}", refusal.message);
        assert!(refusal.message.contains("a batch"), "{}", refusal.message);
        assert!(piped.prompts.is_empty(), "a pipe is never asked");
    }
    let mut piped = Typed::new(false, &[]);
    let refusal = confirmed(Tier::T2, policy(None, true), &mut piped).unwrap_err();
    let json: serde_json::Value = serde_json::from_str(&refusal.to_json()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "error": "refused",
            "reason": "tier-not-accepted",
            "command": "writem",
            "class": "write",
            "missing": ["--accept-tier t2"],
            "tier": "T2",
            "message": refusal.message,
        })
    );
}

/// At a terminal T2 shows the preview and asks for `y`; T3 asks for the
/// device instance. The answer sends it, read again first; anything else,
/// or the end of input, sends nothing.
#[test]
fn at_a_terminal_t2_asks_for_y_and_t3_for_the_instance() {
    for (tier, right, wrong, what) in [
        (Tier::T2, "y", "n", "Type y and Enter"),
        (
            Tier::T3,
            "100",
            "y",
            "Type the device instance (100) and Enter",
        ),
    ] {
        let mut tty = Typed::new(true, &[right]);
        assert_eq!(confirmed(tier, policy(None, true), &mut tty), Ok(true));
        let [prompt] = tty.prompts.as_slice() else {
            panic!("{:?}", tty.prompts);
        };
        assert!(prompt.starts_with(PREVIEW), "{prompt}");
        assert!(prompt.contains(what), "{prompt}");
        for answers in [&[wrong][..], &[]] {
            let mut tty = Typed::new(true, answers);
            let refusal = confirmed(
                tier,
                policy((tier == Tier::T3).then_some(Tier::T2), false),
                &mut tty,
            )
            .unwrap_err();
            assert_eq!(refusal.reason, Reason::NotConfirmed, "{tier:?} {answers:?}");
            assert_eq!(refusal.missing, Vec::<&str>::new());
        }
    }
}

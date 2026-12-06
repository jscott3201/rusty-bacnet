//! The learning rules on their own: which announcements are answers, what
//! a window's answers decide, and how often cues ask (#2826).
use super::*;

const WINDOW: Duration = Duration::from_secs(6);

fn at(start: Instant, seconds: u64) -> Instant {
    start + Duration::from_secs(seconds)
}

/// A question that went at `at`, with `losses` controls lost before it.
fn asked(at: Instant, losses: u64) -> Option<Question> {
    Some(Question { at, losses })
}

/// Hear each `(number, flag)` one second apart from `start`, all inside the
/// window of a question asked at `start`, and close the window.
fn window_of(answers: &[(u16, u8)]) -> Decision {
    let start = Instant::now();
    let mut learning = Learning::new(WINDOW);
    for (second, &(number, flag)) in (0..).zip(answers) {
        let heard = learning.heard((0, number, flag), asked(start, 0), at(start, second));
        assert_eq!(heard, Heard::Answer, "{answers:?}");
    }
    assert!(!learning.due(at(start, 5)));
    assert_eq!(learning.due(at(start, 6)), !answers.is_empty());
    learning.close(0, asked(start, 0))
}

/// The window is the APDU timeout or the longest a node that is not a
/// router may hold its answer, whichever is longer, and a margin.
#[test]
fn the_window_outlasts_a_held_answer() {
    let margin = ANSWER_MARGIN;
    assert_eq!(window_for(Duration::ZERO), ANSWER_DELAY_MAX + margin);
    assert_eq!(
        window_for(Duration::from_millis(500)),
        ANSWER_DELAY_MAX + margin
    );
    assert_eq!(
        window_for(Duration::from_secs(30)),
        Duration::from_secs(30) + margin
    );
}

/// Answers that all name one number decide it, configured when any was
/// flagged so; two numbers decide nothing, whatever their flags.
#[test]
fn a_window_takes_a_number_only_when_every_answer_names_it() {
    let agreed = |number, flag| Decision::Agreed { number, flag };
    assert_eq!(window_of(&[]), Decision::Unanswered);
    assert_eq!(window_of(&[(7, 1)]), agreed(7, 1));
    assert_eq!(window_of(&[(7, 0), (7, 0)]), agreed(7, 0));
    assert_eq!(window_of(&[(7, 0), (7, 1)]), agreed(7, 1));
    assert_eq!(window_of(&[(7, 1), (7, 0)]), agreed(7, 1));
    // Two numbers decide nothing, a configured one against learned ones
    // included.
    assert_eq!(window_of(&[(8, 0), (7, 1), (8, 0)]), Decision::Split);
    assert_eq!(window_of(&[(7, 1), (5, 1)]), Decision::Split);
    assert_eq!(window_of(&[(7, 0), (5, 0)]), Decision::Split);
    assert_eq!(window_of(&[(7, 1), (5, 0), (7, 1)]), Decision::Split);
    assert_eq!(window_of(&[(7, 0), (5, 0), (7, 1)]), Decision::Split);
}

/// A control lost after the question went may have been an answer naming
/// another number: the window decides nothing. Losses before the earliest
/// question it holds answers to don't count; two numbers heard still split.
#[test]
fn a_window_with_a_loss_decides_nothing() {
    let start = Instant::now();
    let close_with = |answers: &[u16], losses: u64| {
        let mut learning = Learning::new(WINDOW);
        for (second, &number) in (0..).zip(answers) {
            learning.heard((0, number, 1), asked(start, 3), at(start, second));
        }
        learning.close(losses, asked(start, 3))
    };
    assert_eq!(close_with(&[7], 3), Decision::Agreed { number: 7, flag: 1 });
    assert_eq!(close_with(&[7], 4), Decision::Lost);
    assert_eq!(close_with(&[7, 5], 4), Decision::Split);

    // A later question noted more losses; the earlier baseline holds.
    let mut learning = Learning::new(WINDOW);
    learning.heard((0, 7, 1), asked(start, 3), start);
    learning.heard((0, 7, 1), asked(at(start, 2), 5), at(start, 3));
    assert_eq!(learning.close(5, asked(at(start, 2), 5)), Decision::Lost);
}

/// Outside a window, an announcement naming the number held is `Same`, and
/// one naming another is a cue; past the window, answers are cues again.
#[test]
fn only_announcements_inside_a_window_are_answers() {
    let start = Instant::now();
    let mut learning = Learning::new(WINDOW);
    assert_eq!(
        learning.heard((7, 7, 1), None, start),
        Heard::Same,
        "the number held"
    );
    assert_eq!(
        learning.heard((7, 5, 1), None, start),
        Heard::Cue { ask: true }
    );
    learning.cue_asked(start);
    // A question at 10 s: the window runs to 16 s.
    let question = asked(at(start, 10), 0);
    assert_eq!(
        learning.heard((7, 5, 1), question, at(start, 15)),
        Heard::Answer
    );
    assert!(learning.due(at(start, 16)));
    assert_eq!(
        learning.close(0, question),
        Decision::Agreed { number: 5, flag: 1 }
    );
    assert_eq!(
        learning.heard((7, 5, 1), question, at(start, 16)),
        Heard::Cue { ask: false },
        "past the window, inside the hold"
    );
}

/// A question asked while a window is open stretches it, so its own
/// answers count in the same window.
#[test]
fn a_later_question_stretches_the_open_window() {
    let start = Instant::now();
    let mut learning = Learning::new(WINDOW);
    assert_eq!(
        learning.heard((0, 7, 1), asked(start, 0), start),
        Heard::Answer
    );
    let later = asked(at(start, 4), 0);
    assert_eq!(
        learning.heard((0, 5, 1), later, at(start, 5)),
        Heard::Answer
    );
    assert!(
        !learning.due(at(start, 6)),
        "stretched past the first window"
    );
    assert_eq!(
        learning.heard((0, 5, 1), later, at(start, 8)),
        Heard::Answer
    );
    assert!(!learning.due(at(start, 9)));
    assert!(learning.due(at(start, 10)));
    assert_eq!(learning.close(0, later), Decision::Split);
}

/// Cues ask at once the first time, then once per hold: a minute,
/// doubling to ten, and starting over after ten quiet minutes. Only a
/// question that went takes the hold.
#[test]
fn cues_ask_once_per_hold() {
    let start = Instant::now();
    let mut learning = Learning::new(WINDOW);
    let mut cue = |second| {
        let now = at(start, second);
        match learning.heard((7, 5, 1), None, now) {
            Heard::Cue { ask: true } => {
                learning.cue_asked(now);
                true
            }
            Heard::Cue { ask: false } => false,
            heard => panic!("{heard:?}"),
        }
    };
    assert!(cue(0));
    assert!(!cue(59));
    assert!(cue(60), "the one-minute hold is over");
    assert!(!cue(179));
    assert!(cue(180), "two minutes");
    assert!(cue(420), "four");
    assert!(cue(900), "eight");
    assert!(!cue(1499));
    assert!(cue(1500), "ten, the most");
    assert!(!cue(2099));
    assert!(cue(2100), "still ten");
    // Ten quiet minutes past the end of the hold: back to one minute.
    assert!(cue(2700 + 600));
    assert!(!cue(3300 + 59));
    assert!(cue(3300 + 60));

    // A cue whose question never went takes no hold.
    let mut learning = Learning::new(WINDOW);
    for second in [0, 1, 2] {
        assert_eq!(
            learning.heard((7, 5, 1), None, at(start, second)),
            Heard::Cue { ask: true },
            "{second}"
        );
    }
}

/// The wait for a window's end is pending while none is open, and ends
/// when the open one closes.
#[tokio::test(start_paused = true)]
async fn the_wait_ends_when_the_window_closes() {
    let mut learning = Learning::new(WINDOW);
    let idle = tokio::time::timeout(Duration::from_secs(3600), learning.closes());
    assert!(idle.await.is_err(), "no window, no end");
    let start = Instant::now();
    assert_eq!(
        learning.heard((0, 7, 1), asked(start, 0), start),
        Heard::Answer
    );
    learning.closes().await;
    assert_eq!(start.elapsed(), WINDOW);
    assert_eq!(
        learning.close(0, asked(start, 0)),
        Decision::Agreed { number: 7, flag: 1 }
    );
}

/// A window longer than the clock can hold, from the longest APDU timeout
/// or a test's own window, is cut to [`LONGEST_WINDOW`]: computing it, and
/// its close, never overflows, and it stays open as long as that.
#[test]
fn a_window_too_long_for_the_clock_is_cut() {
    assert_eq!(window_for(Duration::MAX), LONGEST_WINDOW);
    assert_eq!(window_for(Duration::from_millis(u64::MAX)), LONGEST_WINDOW);
    let start = Instant::now();
    let mut learning = Learning::new(Duration::MAX);
    assert_eq!(
        learning.heard((0, 7, 1), asked(start, 0), start),
        Heard::Answer
    );
    assert!(!learning.due(start + LONGEST_WINDOW - Duration::from_secs(1)));
    assert!(learning.due(start + LONGEST_WINDOW));
}

/// A window whose question's note went back (its send failed or was cut
/// off after an answer came) is covered by no noted question when it
/// closes: it decides nothing, whatever came.
#[test]
fn a_window_no_noted_question_covers_is_void() {
    let start = Instant::now();
    let earlier = asked(start, 0);
    let rolled_back = asked(at(start, 20), 0);
    for asked_at_close in [None, earlier] {
        let mut learning = Learning::new(WINDOW);
        assert_eq!(
            learning.heard((0, 7, 1), rolled_back, at(start, 21)),
            Heard::Answer
        );
        assert_eq!(
            learning.close(0, asked_at_close),
            Decision::Void,
            "{asked_at_close:?}"
        );
    }
}

/// A window is decided once. An answer that came before the close and is
/// heard after the window was decided is late: it opens no window, so
/// nothing is left to close, and what it names decides nothing. The next
/// question opens a window as ever.
#[test]
fn an_answer_heard_after_its_window_was_decided_is_late() {
    let start = Instant::now();
    let mut learning = Learning::new(WINDOW);
    let question = asked(start, 0);
    assert_eq!(
        learning.heard((0, 7, 1), question, at(start, 1)),
        Heard::Answer
    );
    assert!(learning.due(at(start, 6)));
    assert_eq!(
        learning.close(0, question),
        Decision::Agreed { number: 7, flag: 1 }
    );
    // Stamped a second before the close, taken after it.
    for held in [0, 7] {
        assert_eq!(
            learning.heard((held, 8, 1), question, at(start, 5)),
            Heard::Late
        );
        assert!(!learning.due(at(start, 60)), "no window was opened");
        assert_eq!(learning.close(0, question), Decision::Unanswered);
    }
    // After the window, it is an announcement nobody asked for.
    assert_eq!(
        learning.heard((7, 8, 1), question, at(start, 6)),
        Heard::Cue { ask: true }
    );
    let again = asked(at(start, 20), 0);
    assert_eq!(
        learning.heard((7, 8, 1), again, at(start, 21)),
        Heard::Answer
    );
    assert_eq!(
        learning.close(0, again),
        Decision::Agreed { number: 8, flag: 1 }
    );
}

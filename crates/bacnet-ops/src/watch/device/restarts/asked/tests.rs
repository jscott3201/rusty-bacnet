//! Where the time is asked for, by what came of it before.

use super::*;

/// A read alone for a cue is lost, or fails in the client, while the time is
/// set aside, or was just left out: that doesn't bring the hourly read
/// forward. One that was due then goes again after the wait.
#[tokio::test(start_paused = true)]
async fn a_loss_only_puts_off_a_read_that_was_due() {
    for aside in [false, true] {
        let mut answers = Answers::default();
        match aside {
            true => answers.set_aside(),
            false => answers.refused(),
        }
        assert_eq!((answers.rides(), answers.serve_cues()), (false, aside));
        let due = Instant::now() + REMEMBERED_FOR;
        answers.again(AGAIN);
        assert_eq!(answers.due(), Some(due), "aside: {aside}");
        tokio::time::advance(REMEMBERED_FOR).await;
        answers.again(AGAIN);
        assert_eq!(answers.due(), Some(due + AGAIN), "aside: {aside}");
    }
}

/// Set aside, the time isn't back in the polls for an answer to a read alone,
/// which only starts the hour anew. It is once a poll without it was answered
/// whole. Left out, it is back for the first and not for the second.
#[tokio::test(start_paused = true)]
async fn what_brings_the_time_back_is_what_kept_it_out() {
    let minute = Duration::from_secs(60);
    let mut answers = Answers::default();
    answers.set_aside();
    tokio::time::advance(minute).await;
    answers.given(false);
    assert!(!answers.rides() && answers.serve_cues());
    assert_eq!(answers.due(), Some(Instant::now() + REMEMBERED_FOR));
    answers.polls_go();
    assert!(answers.rides());
    answers.refused();
    answers.polls_go();
    assert!(!answers.rides() && !answers.serve_cues());
    answers.given(false);
    assert!(!answers.rides(), "not before the hour is over");
    tokio::time::advance(REMEMBERED_FOR).await;
    answers.given(false);
    assert!(answers.rides());
}

/// The losses count in a row, in polls and alone. Lost in a poll of the
/// device's own, the time is left out after one if no poll ever had it, and
/// after two otherwise. Lost in a poll that only a call had go, it is after two
/// either way: after the first the polls are without it, a cue may have it read,
/// and it goes alone an hour later. An answer has the count begin again.
#[tokio::test(start_paused = true)]
async fn a_poll_that_a_call_had_go_counts_as_a_read_alone() {
    use Answers as A;
    type Loss = fn(&mut Answers);
    let losses: [Loss; 3] = [A::lost_in_poll, A::lost_in_call, A::lost_alone];
    for polled in [false, true] {
        for (nth, first) in losses.into_iter().enumerate() {
            let mut answers = Answers::default();
            answers.given(polled);
            first(&mut answers);
            let what = format!("{polled}, {nth}");
            let out = nth == 0 && !polled;
            assert_eq!(answers.serve_cues(), !out, "{what}");
            assert_eq!(answers.rides(), nth != 1 && !out, "{what}");
            let due = (out || nth == 1).then(|| Instant::now() + REMEMBERED_FOR);
            assert_eq!(answers.due(), due, "{what}");
            for (then, second) in losses.into_iter().enumerate() {
                let mut again = Answers { ..answers };
                second(&mut again);
                assert!(!again.serve_cues() && !again.rides(), "{what}, {then}");
                let mut again = Answers { ..answers };
                again.given(true);
                assert!(again.rides(), "{what}");
                again.lost_in_call();
                assert!(again.serve_cues(), "{what}: the first in a row anew");
            }
        }
    }
}

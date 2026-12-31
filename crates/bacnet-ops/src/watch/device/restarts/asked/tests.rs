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
    assert!(answers.rides());
}

//! How large a request the client takes a device of a run to answer, by what
//! the device left unanswered.

use std::collections::BTreeSet;

use super::super::super::super::test_lab::{RP, RPM};
use super::drawn::{Drawn, Large, Question, Request};
use super::*;

/// The client asks the device for less at a time: two lost requests in
/// `requests` say so, or that it answers none, `unserved`.
pub(super) fn size_is_said(
    (drawn, what): (&Drawn, &str),
    requests: &[Request],
    (limit, unserved): (Option<usize>, bool),
) {
    let refuses = matches!(
        drawn.large,
        Large::Aborted(_) | Large::Failed(_) | Large::Refused(_)
    );
    if limit.is_none() || refuses || unserved {
        return;
    }
    // Neither a silent point may be why, nor the question, but for a poll or
    // where one without it was lost too.
    let ignored = matches!(drawn.question, Question::Ignored);
    let several = |ask: &&Request| ask.service == RPM && ask.lost && ask.inputs.len() > 1;
    let without = requests.iter().filter(several).any(|ask| !ask.question);
    let mut read: BTreeSet<u32> = BTreeSet::new();
    // The properties of each that tells: lost, or answered.
    let mut tell: Vec<(usize, bool)> = Vec::new();
    let mut asked: Option<&Vec<u32>> = None;
    for ask in requests {
        if ask.service == RP {
            read.extend(ask.inputs.iter().filter(|_| !ask.lost));
            continue;
        }
        let polls = ask.inputs.iter().all(|input| read.contains(input));
        let silent = ask.inputs.iter().any(|input| drawn.silent.contains(input));
        let excused = silent || (ask.question && ignored && !polls && !without);
        // A row asked for again without the question is no word of the size.
        let again = asked.replace(&ask.inputs) == Some(&ask.inputs);
        if !(ask.lost && excused || !ask.lost && again) {
            tell.push((ask.properties, ask.lost));
        }
        if !ask.lost {
            read.extend(&ask.inputs);
        }
    }
    let said = tell.iter().enumerate().any(|(at, (size, lost))| {
        // The next as large.
        let next = tell[at + 1..].iter().find(|(next, _)| next >= size);
        *lost && next.is_some_and(|(_, lost)| *lost)
    });
    assert!(said, "{what}: at most {limit:?} at a time");
}

/// The requests don't tell whether a loss counts.
struct Untold;

/// Whether the request of `requests` at `n`, which was lost, counts for its
/// size: each of its points answered alone since, and nothing as large was
/// answered before the last did, but at most what this says. `None` where it
/// doesn't.
fn counts(drawn: &Drawn, requests: &[Request], n: usize) -> Result<Option<usize>, Untold> {
    let lost = &requests[n];
    let any = |of: &BTreeSet<u32>| lost.inputs.iter().any(|input| of.contains(input));
    if any(&drawn.silent) {
        return Ok(None);
    }
    if any(&drawn.missing) {
        return Err(Untold);
    }
    // The device was silent for the hub, which then knows of no loss.
    let silent =
        |two: &[Request]| two[1].service == RP && two[1].lost && two[0].is_probed_by(&two[1]);
    if requests.windows(2).any(silent) {
        return Err(Untold);
    }
    let since = &requests[n + 1..];
    let mut settled = 0;
    for input in &lost.inputs {
        let (_, dropped) = drawn.points[input];
        let alone = |ask: &Request| ask.inputs == [*input] && !ask.lost;
        let at = since.iter().position(alone).ok_or(Untold)?;
        if dropped.is_some_and(|dropped| dropped <= since[at].end + SLACK) {
            return Err(Untold);
        }
        settled = settled.max(at);
    }
    let since = &since[..=settled];
    // A poll lost meanwhile is told first.
    let read = |input: &u32| {
        let answers = |ask: &Request| !ask.lost && ask.service == RPM && ask.inputs.contains(input);
        requests[..=n].iter().any(answers)
    };
    let polls = |ask: &Request| ask.lost && ask.inputs.len() > 1 && ask.inputs.iter().any(read);
    if since.iter().any(polls) {
        return Err(Untold);
    }
    let answers = since.iter().filter(|ask| ask.service == RPM && !ask.lost);
    let most = answers.map(|ask| ask.properties).max().unwrap_or(0);
    if most >= lost.properties {
        return Ok(None);
    }
    // The question may be why, if nothing answered it since.
    let named = |ask: &Request| !ask.lost && (ask.question || ask.inputs.is_empty());
    match !lost.question || since.iter().any(named) {
        true => Ok(Some(most)),
        false => Err(Untold),
    }
}

/// The `limit` is what the lost requests say, in the order they were lost: two
/// in a row halve the size, and under a limit one of a size not answered since
/// does. It is told only of runs in which each loss tells whether it counts.
pub(super) fn size_is_right(
    (drawn, what): (&Drawn, &str),
    requests: &[Request],
    limit: Option<usize>,
) {
    if !matches!(drawn.large, Large::Taken | Large::Dropped(_)) {
        return;
    }
    // The last that was lost, the most answered since the limit, and that.
    let (mut missed, mut answered, mut most): (Option<usize>, _, Option<usize>) = (None, 0, None);
    let mut from = None;
    for (n, ask) in requests.iter().enumerate() {
        let size = ask.properties;
        // One property is the last step's, whether the service is there.
        if ask.service != RPM || size < 2 {
            continue;
        }
        if !ask.lost {
            answered = size.max(answered);
            missed = missed.filter(|missed| size < *missed);
            continue;
        }
        if most.is_some_and(|most| size > most) {
            continue;
        }
        // A larger request tests a limit after an hour.
        if ask.at > *from.get_or_insert(ask.at) + 50 * MINUTE {
            return;
        }
        let since = match counts(drawn, requests, n) {
            Err(Untold) => return,
            Ok(None) => continue,
            Ok(Some(since)) => since,
        };
        // Answered before this one is known to count, it counts no more.
        missed = missed.filter(|missed| since < *missed);
        if missed.is_some_and(|missed| size >= missed) || most.is_some() && size > answered {
            (missed, answered, most) = (None, 0, Some(size / 2));
        } else {
            (missed, answered) = (Some(size), answered.min(size - 1));
        }
    }
    assert_eq!(limit, most, "{what}: the limit");
}

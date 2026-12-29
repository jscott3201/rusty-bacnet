//! What the tests of lost first reads share.

use super::*;

/// How large a request the client takes the device to answer.
pub(super) fn limit(watched: &Watched) -> Option<usize> {
    watched.case.lab.client.rpm_limit(&watched.case.lab.at)
}

/// All `points` become live, and none is called silent before.
pub(super) async fn all_live(watched: &Watched, points: u32, what: &str) -> Duration {
    wait(HOUR, what, || {
        let silent = |lease: &Lease| lease.snapshot().why == Some(Why::Unanswered);
        assert!(!watched.leases.iter().any(silent), "{what}");
        watched.live(1..=points)
    })
    .await;
    watched.from.elapsed()
}

/// The device loses those of its ReadPropertyMultiple requests, counted from
/// 1 with repeats aside, and nothing else.
pub(super) fn loses(which: &'static [usize]) -> impl FnOnce(&Case) {
    move |case: &Case| {
        let mut between = false;
        let mut seen: Vec<Vec<(ObjectIdentifier, usize)>> = Vec::new();
        let by = move |ask: &Noted| {
            if ask.service != RPM {
                // The same request after this is no repeat.
                between = true;
                return false;
            }

            let of = ask.objects.clone();
            if std::mem::take(&mut between) || seen.last() != Some(&of) {
                seen.push(of);
            }
            which.contains(&seen.len())
        };
        case.lab.silent(|quirk| quirk.by = Some(Box::new(by)));
    }
}

/// `reads`, but for no more than the watched property, and Object_Name with
/// it if `name`.
pub(super) fn alone(name: bool) -> Reads {
    Reads {
        name,
        ..Reads::points()
    }
}

impl Watched {
    /// `count` points of a device that `set` changes, each on Present_Value
    /// as a property of its own.
    pub(super) async fn properties(
        count: u32,
        options: WatchOptions,
        requests: Requests,
        set: impl FnOnce(&Case),
    ) -> Self {
        let mut watched = Self::among((0, count), options, (requests, 0), set).await;
        watched.add_properties(1..=count);
        watched
    }

    /// Watch Present_Value of the inputs `of` the device too.
    pub(super) fn add_properties(&mut self, of: RangeInclusive<u32>) {
        let points = of.map(|input| {
            let point = Point {
                watched: crate::watch::Watched::Property {
                    property: PropertyIdentifier::PRESENT_VALUE,
                    index: None,
                },
                ..self.case.lab.object(ai(input))
            };
            (point, PointOptions::default())
        });
        let more = self.case.lab.hub.watch_all(points.collect());
        self.leases.extend(more.unwrap());
    }
}

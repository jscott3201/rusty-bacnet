//! Several requests to one device kept together (#3231).

use std::future::Future;

use bacnet_transport::port::TransportPort;

use super::Device;
use crate::limits::TogetherOptions;

impl<T: TransportPort + 'static> Device<T> {
    /// Run `future` with the requests it makes to this device kept
    /// together, such as a read, a write that depends on it and a read back
    /// after it: no other request of this client goes to the device between
    /// them, and they go ahead of the polls, subscriptions and reads that
    /// wait. The output is `future`'s.
    ///
    /// ```no_run
    /// # async fn f(device: bacnet_ops::Device) -> Result<(), bacnet_ops::OpsError> {
    /// use bacnet_ops::limits::TogetherOptions;
    /// use bacnet_ops::{OpsError, Priority};
    ///
    /// let after = device
    ///     .together(TogetherOptions::default(), async {
    ///         let before = device.read("av:1 pv").await?;
    ///         if before.as_f64() == Some(21.0) {
    ///             return Ok::<_, OpsError>(before);
    ///         }
    ///         device.write("av:1 pv", "21.0", Some(Priority::MANUAL_OPERATOR)).await?;
    ///         device.read("av:1 pv").await
    ///     })
    ///     .await?;
    /// println!("{}", after.text);
    /// # Ok(()) }
    /// ```
    ///
    /// # What takes part
    ///
    /// Every request `future` makes to the device, through this handle,
    /// another handle, the [`Client`](crate::Client) or a
    /// [`Reader`](crate::raw::Reader), and none of a task it spawns. They
    /// go one at a time, joined ones too. Each is charged and recorded as
    /// it would be alone, and [`charged`](crate::limits::charged) goes
    /// inside or around.
    ///
    /// # How they go
    ///
    /// The first request waits for its place at the client's request rates.
    /// Until that comes the device's other requests go on as if nothing was
    /// kept together. Then the device is taken, ahead of the others that
    /// wait for it, but for the renewal of a COV subscription that waited
    /// before. If a request to it is out, the place goes to somebody else,
    /// and a second later the device is claimed: the unit, as we call these
    /// requests, goes once that one has ended. The device is held until
    /// `future` ends or is dropped.
    ///
    /// The later requests go ahead of all others at the rates. No place is
    /// kept while an answer is awaited.
    ///
    /// **Units leave half of the places to the others that wait.** A place
    /// that a unit takes while another request could have gone is owed to
    /// those, and the next unit begins once nothing is owed, or while none of
    /// them can go. After eight places of units in a row one other request
    /// goes between. So polls go on however many units follow one another.
    /// Behind a router the same holds for the time that a unit has the path
    /// to its network. None of this is for one device: two callers that keep
    /// units to the same one going, each longer than a second, let no other
    /// request to it between.
    ///
    /// # How long the first request can wait
    ///
    /// Among many units the wait is long, and the longest time below doesn't
    /// cover it. At ten requests a second units of nine requests that follow
    /// one another behind a router wait 3 to 13 s with one to five routers.
    /// They wait for longer
    ///
    /// - with 20 routers: 37 s, as each has its turn;
    /// - on a network that is limited to two requests a second: 18 s;
    /// - beside an application that reads a device there without a pause and
    ///   gets no answer for 24 s each time: 28 s. Pause between two reads of
    ///   such a device: values that a watch polls there get old as well.
    ///
    /// Units of 30 requests waited for up to 57 s. And units that want more
    /// than their half pile up, as units of nine every 10 s behind each of
    /// five routers do.
    ///
    /// Behind a router, or on a network with a rate of its own, a unit that a
    /// younger one went before takes turns with the other requests there. So
    /// it goes on beside callers that send one unit after another to local
    /// devices, and others that read behind the same router without a pause
    /// (#3290): it waited 2 to 12 s at ten requests a second. It can wait for
    /// longer
    ///
    /// - if its answers take much longer than the others' there. These then
    ///   have the path for as long as the unit before had it, and need a
    ///   place for each request: so the wait is about the time that unit had
    ///   the path, divided by the time of one of the others' answers, times
    ///   the time from one of their places to the next. Nine requests
    ///   answered in 900 ms had it for 8.1 s, which is 54 reads answered in
    ///   150 ms; beside one routine of local units of nine these have a
    ///   place a second, and the unit waited 53 s. That is an example, not a
    ///   limit: quicker reads, a lower rate or longer units make it minutes;
    /// - if many came before it, as units begin in the order they were asked
    ///   for: 200 local units of nine that came at once took 200 s, and it
    ///   went just after them. How long units ran before it came makes no
    ///   difference: it waits for about as many of the others' requests as
    ///   the longest of them made.
    ///
    /// For a limit on the whole wait put a timeout of your own around the
    /// call, one that leaves room for it. Dropped while it waits, the unit
    /// has sent nothing. The timeout alone doesn't tell whether something
    /// was sent: note inside `future`, just before its write, that it got
    /// there.
    ///
    /// Keep `future` short, and wait in it for nothing but its own
    /// requests: every other request to the device waits for it, so waiting
    /// for another task that asks the device waits until the longest time.
    ///
    /// # What a long unit costs the others
    ///
    /// Behind a router the time that a unit had the path is owed to the other
    /// requests on that network. Until it is paid, requests that wait there
    /// have the places of the next unit there, and go before those to other
    /// networks, and before a Who-Is or another request to no single device.
    /// These wait until the time is paid, longer the longer the unit was. So
    /// it is while a reader on that network goes on without a pause. At ten
    /// requests a second, with every answer after 50 ms, a reader of a local
    /// device waited so after one unit behind a router:
    ///
    /// | Requests in the unit | Longest wait of the local reader |
    /// | --- | --- |
    /// | 40 | 2.5 to 3.1 seconds |
    /// | 100 | 5.9 seconds |
    /// | 1,000 | 56.5 seconds |
    ///
    /// It is longer still if the unit's answers take longer than those of the
    /// reader there. So keep units short, and split long work into several.
    ///
    /// # The longest time
    ///
    /// [`TogetherOptions::longest`] after its device was held and its first
    /// place had come, behind a router with the path free, the device is
    /// free for the others, even while `future` runs on or isn't polled, as
    /// one left in a `select!` or a stream. A request that is out by then
    /// ends first. The requests `future` makes after it fail as
    /// [`OpsError::Together`], with nothing sent, whatever device they are
    /// for, with one exception: inside another `together`, requests to that
    /// one's device still go, as they are its own, for its longest time.
    ///
    /// What can hold a device for longer is a request of `future`, to this
    /// device or another, while `future` isn't polled, as any request that
    /// nobody polls can. One that is out keeps its device's gate, as
    /// whether its answer has come isn't known; one to another device that
    /// waits for its turn there is given that gate, and keeps it. Both last
    /// until `future` is polled on or dropped: don't keep one without
    /// polling it.
    ///
    /// # Other devices
    ///
    /// A request to another device goes in its ordinary turn, but doesn't
    /// wait for requests kept together there: it fails as
    /// [`OpsError::Together`], with nothing sent, so two calls that each
    /// ask the other's device both end. A `together` inside this one for
    /// the same device changes nothing: its requests are this one's, for
    /// this one's longest time. One for another device keeps that one's
    /// requests together as well, but fails so rather than wait for others
    /// kept together there. That device's gate is free once the inner call
    /// ends or its own longest time is over, and no later than this one's
    /// longest time, if this one had its gate already when it got that one.
    ///
    /// # What it doesn't do
    ///
    /// The device still takes the requests one by one: another client may
    /// write between them, and a request that fails doesn't take back the
    /// ones before it. Nothing is sent again that wouldn't be alone. A
    /// handle that follows an instance still moves as its reads do, and the
    /// device's new address is held from the next request on.
    ///
    /// # Panics
    ///
    /// When `future` makes its first request to the device outside a Tokio
    /// runtime with its time enabled: a task ends the longest time.
    ///
    /// [`OpsError::Together`]: crate::OpsError::Together
    pub async fn together<F: Future>(&self, options: TogetherOptions, future: F) -> F::Output {
        let longest = options
            .longest
            .unwrap_or_else(|| self.client.request_budget().saturating_mul(4));
        let device = self.clone();
        self.client
            .limits()
            .together_at(move || device.address(), longest, future)
            .await
    }
}

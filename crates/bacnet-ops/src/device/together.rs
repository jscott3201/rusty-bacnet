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
    /// The first request takes the device's gate once the request that is
    /// out has ended, ahead of the others that wait, but for the renewal of
    /// a COV subscription that waited before. The gate is then held until
    /// `future` ends or is dropped. Each request takes the next place under
    /// the client's request rates that hasn't begun, and the places booked
    /// behind it move back by one, so the rates hold and no place is kept
    /// while an answer is awaited.
    ///
    /// So calls that follow one another without a pause can take the whole
    /// rate, and leave none of it to other requests, a watch hub's polls
    /// included. A pause between them makes room for the others.
    ///
    /// Keep `future` short, and wait in it for nothing but its own
    /// requests: every other request to the device waits for it, so waiting
    /// for another task that asks the device waits until the longest time.
    ///
    /// # The longest time
    ///
    /// [`TogetherOptions::longest`] after it got the gate, the gate is free
    /// for the others, even while `future` runs on or isn't polled, as one
    /// left in a `select!` or a stream. A request that is out by then ends
    /// first. The requests `future` makes after it fail as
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

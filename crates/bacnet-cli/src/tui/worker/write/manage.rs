//! Device management in the write worker (#1799): DeviceCommunicationControl
//! and ReinitializeDevice, checked here again whatever the app decided,
//! recorded as `sending`, sent once to the device's address, and recorded
//! with their outcome. One that can't be recorded first isn't sent, as a
//! write isn't (#2969). The audit records name the service, the device, the
//! state and duration, and whether a password went with it, never the
//! password itself; the request, password and all, is dropped once it has
//! been sent. A ReinitializeDevice drops what the session knew of the
//! device's BACnet/SC port Files (#3117): an activation may change them.

use std::pin::pin;

use bacnet_client::client::BACnetClient;
use bacnet_ops::limits::RequestLimits;
use bacnet_tool::class::Class;
use bacnet_tool::safety::desk::{Caller, ENDED, Sent};
use bacnet_tool::safety::{reach, turn};
use bacnet_transport::port::TransportPort;

use super::{PASSIVE, Runner, tell};
use crate::destination::Destination;
use crate::tui::safety::manage::{Action, NEEDS_DANGEROUS, Request};
use crate::tui::safety::{Outcome, SafetyEvent};
use crate::tui::worker::EventSink;

impl Runner<'_> {
    /// Why a device management request may not be sent now, if it may not.
    fn manage_refusal(&self, sink: &EventSink) -> Option<String> {
        if self.options.passive {
            Some(PASSIVE.into())
        } else if let Some(why) = self.desk.missing() {
            Some(why.to_string())
        } else if !self.options.policy.dangerous {
            Some(NEEDS_DANGEROUS.into())
        } else if !self.caller(sink).level().permits(Class::DeviceManagement) {
            Some("read-only: press W to arm a write session".into())
        } else {
            None
        }
    }

    /// Send a confirmed request, record it, and report its outcome.
    pub(super) async fn manage<T: TransportPort + 'static>(
        &mut self,
        client: &BACnetClient<T>,
        sink: &EventSink,
        rate: &RequestLimits,
        req: u64,
        request: Request,
    ) {
        let event = request.action.command();
        if let Some(why) = self.manage_refusal(sink) {
            let fields = request.audit_json();
            return self.refuse(sink, Some(req), event, why, fields).await;
        }
        let outcome = if sink.is_cancelled() {
            Outcome::NotSent(ENDED.into())
        } else {
            let fields = request.audit_json();
            let first = (self.desk)
                .try_record(&self.caller(sink), "sending", fields)
                .await;
            match first {
                Ok(()) => send(client, rate, &request).await,
                Err(error) => {
                    tracing::error!("{error}");
                    Outcome::NotSent(format!("it could not be recorded first: {error}"))
                }
            }
        };
        if matches!(request.action, Action::Reinit { .. }) {
            self.certs.forget(request.device);
        }
        let label = request.label();
        let mut fields = request.audit_json();
        drop(request);
        fields["outcome"] = outcome.json();
        let recorded = (self.desk)
            .try_record(&self.caller(sink), event, fields)
            .await;
        if let Err(error) = &recorded {
            tracing::error!("{error}");
        }
        let outcomes = vec![Sent {
            label,
            outcome,
            entry: None,
            audit: recorded.err(),
        }];
        tell(sink, SafetyEvent::Done { req, outcomes }).await;
    }
}

/// One request on the wire, in the device's turn: its password goes out
/// as the service's CharacterString, the one place it is ever written.
async fn send<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    request: &Request,
) -> Outcome {
    let device = request.device;
    reach(client, &request.at, device).await;
    // Refused, with nothing sent, once another device is at the address.
    let held = match turn(client, rate, &request.at, device).await {
        Ok(held) => held,
        Err(error) => return Outcome::NotSent(error.to_string()),
    };
    let password = request.password.as_ref().map(|p| p.expose().to_owned());
    // To the address the turn was taken at, never back through the
    // instance (#2560).
    let to = Destination {
        address: request.at.clone(),
        instance: Some(device),
    };
    let result = match request.action {
        Action::Dcc { state, time } => {
            let minutes = time.minutes();
            let sent = to.device_communication_control(client, state, minutes, password);
            held.send(pin!(sent)).await
        }
        Action::Reinit { state } => {
            let sent = to.reinitialize_device(client, state, password);
            held.send(pin!(sent)).await
        }
    };
    drop(held);
    Outcome::of(&result)
}

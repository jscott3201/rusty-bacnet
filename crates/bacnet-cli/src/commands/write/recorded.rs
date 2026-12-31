//! A one-shot `file-write` (#3117) or `delete-object` (#3130) on a profile,
//! outside the desk's writes: judged by the Files the device's BACnet/SC
//! ports name, confirmed by a person when it must be, and recorded in the
//! profile's audit log as `sending` before it goes, and not sent when that
//! record can't be written (#2969), its outcome recorded after, as the
//! `sc-cert` steps are. Each refusal is recorded too. Nothing goes in the
//! ledger: neither request reads what it changes, so nothing could put it
//! back.

use std::error::Error;
use std::future::Future;

use bacnet_client::client::BACnetClient;
use bacnet_ops::device::{Answer, identify};
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::target::AddressStyle;
use bacnet_tool::safety::desk::Desk;
use bacnet_tool::safety::{Outcome, Tier, certs};
use bacnet_transport::port::TransportPort;
use bacnet_types::primitives::ObjectIdentifier;
use serde_json::{Value, json};

use super::desk::{OneShot, instance};
use super::profile::Workspace;
use super::sc_cert::recorded_first;
use crate::commands::cert_file::{Profile, Request, judged, person_only};
use crate::core::guard::{self, Confirm, Policy, Reason, Refusal};
use crate::destination::Destination;

/// What a recorded request came to.
#[derive(Debug)]
pub(crate) struct Done {
    /// How it ended.
    pub(crate) outcome: Outcome,
    /// Why its outcome wasn't recorded in the audit log, when it wasn't.
    pub(crate) audit: Option<String>,
}

impl Done {
    /// Why the outcome of `request` isn't in the audit log, as the end of a
    /// sentence, empty when it is; or, when the device didn't acknowledge
    /// it, the error that says how it ended.
    pub(super) fn acknowledged(&self, request: Request) -> Result<String, Box<dyn Error>> {
        let unrecorded = (self.audit.as_ref())
            .map(|why| format!("; it was not recorded in the audit log: {why}"))
            .unwrap_or_default();
        if self.outcome != Outcome::Ack {
            let (command, outcome) = (request.command(), self.outcome.describe());
            return Err(format!("{command}: {outcome}{unrecorded}").into());
        }
        Ok(unrecorded)
    }
}

/// One request to one object of the device at `to`, recorded on `desk`, the
/// profile's.
pub(super) struct Recorded<'a, T: TransportPort + 'static> {
    client: &'a BACnetClient<T>,
    desk: &'a Desk,
    to: &'a Destination,
    /// The device's instance, once it is known.
    device: Option<u32>,
    request: Request,
    object: ObjectIdentifier,
    caller: OneShot,
    /// What each of its audit records says of it.
    pub(super) fields: Value,
}

impl<'a, T: TransportPort + 'static> Recorded<'a, T> {
    /// `request` to `object`, from a person when `confirm` is one, its
    /// records holding `fields`, the target's address and, once known, the
    /// device's instance.
    pub(super) fn new(
        client: &'a BACnetClient<T>,
        (workspace, desk): (&Workspace, &'a Desk),
        to: &'a Destination,
        (request, object): (Request, ObjectIdentifier),
        mut fields: Value,
        confirm: &dyn Confirm,
    ) -> Self {
        fields["address"] = json!(to.address.to_string());
        if let Some(device) = to.instance {
            fields["device"] = json!(device);
        }
        Self {
            client,
            desk,
            to,
            device: to.instance,
            request,
            object,
            caller: OneShot {
                command: request.command(),
                dangerous: workspace.dangerous,
                person: confirm.interactive(),
                certs: Box::default(),
            },
            fields,
        }
    }

    /// Read the device's ports and judge the object: refused, and recorded,
    /// as a File they name; else why it is for a person only
    /// ([`confirm`](Self::confirm)), if it is.
    pub(super) async fn judge(&self) -> Result<Option<&'static str>, Box<dyn Error>> {
        let why = judged(self.client, &self.to.address, self.device, self.object).await;
        if why == Some(certs::CERTIFICATE_FILE) {
            return Err(self.person_only(certs::CERTIFICATE_FILE).await);
        }
        Ok(why)
    }

    /// Have a person confirm the request, which is for a person only for
    /// `why`: refused off a terminal. At one, the device is asked which it is
    /// ([`identify`]): the instance given may be a discovery table's, which
    /// any node's I-Am can fill, so nothing is sent unless the device answers
    /// as that one or has its Device object. Only when it is silent does the
    /// one given stand. Then `what` the request does is shown with the
    /// reason, and the device instance typed, which `--yes` never stands in
    /// for. The ports are then read again, by that instance, as the wait may
    /// have been long, and a File they now name is refused as in
    /// [`judge`](Self::judge). Unlearnable again, it goes: the person has
    /// just confirmed that.
    pub(super) async fn confirm(
        &mut self,
        why: &'static str,
        what: &str,
        confirm: &mut dyn Confirm,
    ) -> Result<(), Box<dyn Error>> {
        if !confirm.interactive() {
            return Err(self.person_only(why).await);
        }
        let command = self.request.command();
        let style = AddressStyle::of(self.client.transport());
        let address = &self.to.address;
        let rate = RequestLimits::new(0);
        let at = address.styled(style);
        let device = match self.device {
            Some(given) => match identify(self.client, &rate, address, given).await {
                Answer::Silent => given,
                answer if answer.confirms(given) => given,
                answer => {
                    let why = another(address.network(), &at.to_string(), given, answer);
                    return Err(self.not_sent(why).await);
                }
            },
            None => match instance(self.client, &rate, address, style).await {
                Ok(own) => own,
                Err(why) => return Err(self.not_sent(why).await),
            },
        };
        // From here on: on the records, and for the read after the prompt.
        self.device = Some(device);
        self.fields["device"] = json!(device);
        // The prompt shows the reason; `confirm_tier` shows it only off a
        // terminal.
        let shown =
            || format!("{command}: {what}, device {device} ({at})\nFor a person only: {why}");
        // Never on --yes: a person types the instance.
        let policy = Policy {
            allow_write: true,
            yes: false,
            accept: None,
        };
        let tier = (Tier::T3, Some(why));
        if let Err(refusal) = guard::confirm_tier(command, tier, device, policy, confirm, shown) {
            return Err(self.refuse(refusal).await);
        }
        self.judge().await.map(drop)
    }

    /// Record the request as `sending`, `send` it, and record its outcome.
    /// When the first record can't be written nothing is sent.
    pub(super) async fn send<F>(self, send: impl FnOnce() -> F) -> Result<Done, Box<dyn Error>>
    where
        F: Future<Output = Result<(), bacnet_types::error::Error>>,
    {
        let command = self.request.command();
        let sent = recorded_first(self.desk, &self.caller, self.fields.clone(), send).await;
        let result = sent.map_err(|why| {
            format!("{command}: it could not be recorded first, so it was not sent: {why}")
        })?;
        let outcome = Outcome::of(&result);
        let mut record = self.fields;
        record["outcome"] = outcome.json();
        let audit = (self.desk.try_record(&self.caller, command, record).await).err();
        Ok(Done { outcome, audit })
    }

    /// The refusal of the request as for a person only, for `why`, recorded.
    async fn person_only(&self, why: &str) -> Box<dyn Error> {
        self.refuse(person_only(self.request, self.object, why, Profile::Piped))
            .await
    }

    /// Record the request as not sent, saying `why`, and return `why` as the
    /// error, saying whether it was recorded.
    async fn not_sent(&self, why: String) -> Box<dyn Error> {
        let command = self.request.command();
        let mut fields = self.fields.clone();
        fields["outcome"] = Outcome::NotSent(why.clone()).json();
        let unrecorded = (self.desk.try_record(&self.caller, command, fields).await)
            .err()
            .map(|e| format!("; it was not recorded in the audit log: {e}"))
            .unwrap_or_default();
        format!("{command}: {why}{unrecorded}").into()
    }

    /// Record `refusal`: as declined when it wasn't confirmed, as refused
    /// otherwise. It comes back boxed, saying whether it was recorded.
    async fn refuse(&self, mut refusal: Refusal) -> Box<dyn Error> {
        let mut fields = self.fields.clone();
        let event = if refusal.reason == Reason::NotConfirmed {
            fields["why"] = json!("not confirmed");
            "declined"
        } else {
            fields["outcome"] = json!({ "result": "refused", "why": refusal.json() });
            self.request.command()
        };
        refusal.audit = (self.desk.try_record(&self.caller, event, fields).await).err();
        Box::new(refusal)
    }
}

/// Why nothing goes to the device at `at` on network `network` (0 for this
/// one), taken for device `given`, when its `answer` doesn't say it is that
/// one. It names the target that reaches the device it says it is: behind a
/// router, that takes its network too.
fn another(network: u16, at: &str, given: u32, answer: Answer) -> String {
    match answer.instance() {
        Some(own) => {
            let target = match network {
                0 => own.to_string(),
                network => format!("{network}:{own}"),
            };
            format!(
                "the device at {at} answers as device {own}, not as device {given}, which it was \
                 taken for; nothing was sent. If device {own} is the one meant, name it as \
                 {target}"
            )
        }
        None if answer == Answer::Not => format!(
            "the device at {at} has no Device object {given}, which it was taken for; nothing \
             was sent"
        ),
        None if matches!(answer, Answer::Failed | Answer::Together(_)) => format!(
            "asking the device at {at} whether it is device {given}, which it was taken for, \
             failed on the way (this client, its link or a router); nothing was sent"
        ),
        None => format!(
            "the device at {at} didn't say whether it is device {given}, which it was taken for; \
             nothing was sent"
        ),
    }
}

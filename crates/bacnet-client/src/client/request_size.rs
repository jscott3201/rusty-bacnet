//! Whether a confirmed request could go, asked before anything is sent
//! (#2852): the checks `confirmed_request_inner` takes before its first
//! frame, called here without a transaction, a turn or a path lease.

use super::super::segmentation::split_request;
use super::super::station::VIA_LOCAL_BROADCAST;
use super::*;

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// Check, sending nothing and taking nothing, that a confirmed request
    /// whose service data is `service_data` could go to `to` now, in one
    /// APDU or in segments. It runs the checks the request takes before
    /// its first frame: the station's form and route, the request's size
    /// against the smallest of the peer's Max APDU Length Accepted (from
    /// its row in the discovery table, or this client's own maximum with
    /// no row), the link's limit and a routed path's, and for a request
    /// too long for one APDU, whether this client sends segments, whether
    /// the peer's row says it takes them, and how many it takes.
    ///
    /// It is for a caller whose request follows one that changes the
    /// device, so that the first is not sent when the second could not go.
    /// A pass promises nothing: the discovery table, a routed path's limit
    /// or the client's seats can change before the request is sent, and
    /// the device can still refuse it.
    ///
    /// # Errors
    ///
    /// The error the request would fail with before it is sent: an address
    /// a confirmed request can't go to, or [`Error::UnknownDevice`] for a
    /// remote one with no route, as [`Self::confirmed_request`] says;
    /// [`Error::SendTooLong`] or [`Error::RoutedPathTooLong`] when the
    /// limits leave less than any device accepts; and for a request that
    /// needs segments, [`Error::Segmentation`] when this client sends none,
    /// the peer's row says it takes none, or it would take more than the
    /// peer accepts or a request can have.
    pub fn check_request_size(
        &self,
        to: &(impl ToStation + ?Sized),
        service_data: &[u8],
    ) -> Result<(), Error> {
        let station = self.with_fixed_route(to.station())?;
        let named = match &station {
            Station::Local { mac } => ConfirmedTarget::Local { mac },
            Station::Routed {
                router,
                network,
                mac,
                one_station,
            } => {
                send_checks::check_router_named(router)?;
                ConfirmedTarget::Routed {
                    router_mac: router,
                    dest_network: *network,
                    dest_mac: mac,
                    one_station: *one_station,
                }
            }
            Station::RoutedViaLocalBroadcast {
                network,
                mac,
                one_station,
            } => ConfirmedTarget::Routed {
                router_mac: VIA_LOCAL_BROADCAST,
                dest_network: *network,
                dest_mac: mac,
                one_station: *one_station,
            },
            Station::Remote { .. } => {
                unreachable!("a station with its route fixed is never named by address")
            }
        };
        let (target, routed_forwarded_npci_len) = self.send_target(named)?;
        let routed_path_max_apdu = (target.routed_path())
            .zip(routed_forwarded_npci_len)
            .map(|((router_mac, dnet), npci_len)| {
                self.routed_path_limits
                    .allowance(router_mac, dnet, npci_len)
            });
        let RequestSize {
            remote_max_apdu,
            remote_max_segments,
            peer_segmentation,
            ..
        } = self.size_request(named, target, routed_path_max_apdu)?;
        if UNSEGMENTED_REQUEST_HEADER + service_data.len() > usize::from(remote_max_apdu) {
            self.check_segmented_send(peer_segmentation)?;
            split_request(service_data, remote_max_apdu, remote_max_segments)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "request_size_tests.rs"]
mod tests;

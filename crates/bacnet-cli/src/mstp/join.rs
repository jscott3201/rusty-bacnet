//! Joining a trunk as a master station: the one-shot commands do it over
//! `--mstp` (the `serial` feature), and the terminal UI from a profile or
//! the monitor.

use bacnet_client::client::BACnetClient;
use bacnet_transport::mstp::{
    MstpConfig, MstpDiagnostics, MstpExecutionMode, MstpTransport, SerialPort,
};
use bacnet_types::error::Error;

use super::MstpArgs;

impl MstpArgs {
    /// The transport's configuration; the timing values keep their defaults.
    pub(crate) fn config(&self) -> MstpConfig {
        MstpConfig {
            this_station: self.mac,
            max_master: self.max_master,
            max_info_frames: self.max_info_frames,
            baud_rate: self.baud,
            ..MstpConfig::default()
        }
    }
}

/// Build a client that joins the trunk on `serial` as station `args.mac`,
/// its MAC loop placed by `mode`.
///
/// The CLI runs the loop on a dedicated thread ([`crate::mstp_thread::mode`]);
/// tests on paused time keep it on theirs. The diagnostics handle is taken before the client owns the
/// transport; it also carries the node's state.
pub(crate) async fn build_client_on<S: SerialPort>(
    serial: S,
    args: &MstpArgs,
    timeout_ms: u64,
    min_interval_ms: u64,
    mode: MstpExecutionMode,
) -> Result<(BACnetClient<MstpTransport<S>>, MstpDiagnostics), Error> {
    let config = args.config();
    config.validate()?;
    let max_apdu = config.max_apdu_length();
    let transport = MstpTransport::new(serial, config).with_execution_mode(mode);
    let diagnostics = transport.diagnostics();
    let client = BACnetClient::generic_builder()
        .transport(transport)
        .max_apdu_length(max_apdu)
        .apdu_timeout_ms(timeout_ms)
        .min_request_interval_ms(min_interval_ms)
        .build()
        .await?;
    Ok((client, diagnostics))
}

#[cfg(test)]
#[path = "join_tests.rs"]
mod tests;

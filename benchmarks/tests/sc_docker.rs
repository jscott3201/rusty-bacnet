//! Opt-in read-only smoke peer for an explicitly provisioned, isolated SC pair.
//! Build natively on the Docker builder; mount this test executable and the
//! peer's three credential files read-only into a transient client container.
#![allow(clippy::print_stderr)] // this opt-in peer reports its outcome on the console
#[path = "sc_binary/peer.rs"]
mod peer;
#[path = "sc_binary/support.rs"]
mod support;

#[tokio::test]
#[ignore = "requires explicit isolated Docker SC pair and caller-provided peer credentials"]
async fn docker_pair_read_property() {
    use bacnet_transport::sc_tls::ScNodeTlsConfig;
    use rustls::pki_types::{PrivateKeyDer, pem::PemObject};
    let required = |name| std::env::var(name).expect("explicit smoke environment required");
    let url = required("SC_SMOKE_URL");
    let ca = required("SC_SMOKE_CA");
    let cert = required("SC_SMOKE_CERT");
    let key = required("SC_SMOKE_KEY");
    let hex = |name| bacnet_types::hex::decode_vec(required(name)).unwrap();
    let hub_vmac = hex("SC_SMOKE_HUB_VMAC").try_into().unwrap();
    let hub_uuid = hex("SC_SMOKE_HUB_UUID").try_into().unwrap();
    let tls = ScNodeTlsConfig::from_der(
        support::pem(std::path::Path::new(&ca)),
        support::pem(std::path::Path::new(&cert)),
        PrivateKeyDer::from_pem_file(key).unwrap(),
    )
    .unwrap();
    let peer = peer::Peer::connect_identity(&url, tls, 42, hub_vmac, hub_uuid).await;
    peer.read().await;
    eprintln!(
        "Verified mutual-TLS 1.3 exact hub VMAC/UUID Connect-Accept and Device:5000 / AI:1 ReadProperty values"
    );
}

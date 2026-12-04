//! A BACnet/SC server's and endpoint's own hub connection (#2889), read
//! through the Python classes against a real `ScHub` on loopback, with a
//! site the test makes for itself.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use pyo3::prelude::*;
use pyo3::types::PyDict;
use rcgen::{CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};

use crate::endpoint::PyScEndpoint;
use crate::hub::PyScHub;
use crate::server::BACnetServer;

/// Each test's own directory, so tests running at once share no files.
static SITE: AtomicU32 = AtomicU32::new(0);

/// A site CA, a hub leaf for `localhost` and a node leaf, written as PEM
/// files to a directory the guard removes.
struct Site {
    dir: PathBuf,
}

impl Site {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rusty-bacnet-sc-peer-{}-{}",
            std::process::id(),
            SITE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "test site");
        let ca_key = KeyPair::generate().unwrap();
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = Issuer::from_params(&ca_params, &ca_key);
        let leaf = |usage| {
            let mut params = CertificateParams::new(vec!["localhost".to_string()]).unwrap();
            params.extended_key_usages = vec![usage];
            let key = KeyPair::generate().unwrap();
            let cert = params.signed_by(&key, &issuer).unwrap();
            (cert.pem(), key.serialize_pem())
        };
        let (hub, hub_key) = leaf(ExtendedKeyUsagePurpose::ServerAuth);
        let (node, node_key) = leaf(ExtendedKeyUsagePurpose::ClientAuth);
        for (name, pem) in [
            ("ca.pem", ca.pem()),
            // The hub's leaf and the CA: a chain of two.
            ("hub-chain.pem", format!("{hub}{}", ca.pem())),
            ("hub.pem", hub),
            ("hub.key", hub_key),
            ("node.pem", node),
            ("node.key", node_key),
        ] {
            std::fs::write(dir.join(name), pem).unwrap();
        }
        Self { dir }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).display().to_string()
    }

    fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Run `script` with the SC classes and `site`'s files as `ca`, `hub_cert`,
/// `hub_chain`, `hub_key`, `node_cert` and `node_key`, failing the test on
/// a Python error.
fn run(site: &Site, script: &std::ffi::CStr) {
    Python::initialize();
    Python::attach(|py| {
        let globals = PyDict::new(py);
        globals.set_item("ScHub", py.get_type::<PyScHub>()).unwrap();
        globals
            .set_item("BACnetServer", py.get_type::<BACnetServer>())
            .unwrap();
        globals
            .set_item("ScEndpoint", py.get_type::<PyScEndpoint>())
            .unwrap();
        globals
            .set_item("ScPeerInfo", py.get_type::<super::PyScPeerInfo>())
            .unwrap();
        for (key, name) in [
            ("ca", "ca.pem"),
            ("hub_cert", "hub.pem"),
            ("hub_chain", "hub-chain.pem"),
            ("hub_key", "hub.key"),
            ("node_cert", "node.pem"),
            ("node_key", "node.key"),
        ] {
            globals.set_item(key, site.path(name)).unwrap();
        }
        if let Err(error) = py.run(script, Some(&globals), None) {
            panic!("{error} (site {})", site.dir().display());
        }
    });
}

/// A started BACnet/SC server, an `ScEndpoint` and the endpoint's server
/// each read the hub connection they dialled, as `BACnetClient` does; a
/// lost link reads None, and a call before start or after stop raises.
#[test]
fn a_server_and_an_endpoint_read_their_own_hub_connection() {
    let site = Site::new();
    run(
        &site,
        pyo3::ffi::c_str!(
            r#"
import asyncio

async def refused(call):
    try:
        await call()
    except RuntimeError:
        return
    raise AssertionError(f"{call} did not raise")

async def until_none(owner):
    while await owner.sc_peer_info() is not None:
        await asyncio.sleep(0.01)

async def main():
    hub = ScHub(listen="127.0.0.1:0", cert=hub_cert, key=hub_key, vmac=b"\x02\0\0\0\0\x01",
                ca_cert=ca, device_uuid=b"\x01" * 16)
    await asyncio.wait_for(hub.start(), 5)
    url = await hub.url()
    server = BACnetServer(2889, transport="sc", sc_hub=url, sc_vmac=b"\x02\0\0\0\0\x04",
                          sc_device_uuid=b"\x04" * 16, sc_ca_cert=ca,
                          sc_client_cert=node_cert, sc_client_key=node_key)
    endpoint = ScEndpoint(device_instance=2890, sc_hub=url, sc_vmac=b"\x02\0\0\0\0\x05",
                          sc_ca_cert=ca, sc_client_cert=node_cert, sc_client_key=node_key,
                          sc_device_uuid=b"\x05" * 16)
    try:
        await refused(server.sc_peer_info)
        await refused(endpoint.sc_peer_info)
        await asyncio.wait_for(server.start(), 5)
        await asyncio.wait_for(endpoint.start(), 10)
        seated = await endpoint.server()
        peers = [await owner.sc_peer_info() for owner in (server, endpoint, seated)]
        for peer in peers:
            assert isinstance(peer, ScPeerInfo), peer
            assert peer.server_name == "localhost", peer.server_name
            assert peer.tls["side"] == "dialled", peer.tls
            assert len(peer.certificates) == 1, peer.certificates
        # The endpoint and its server share one hub connection.
        assert peers[1].connection_id == peers[2].connection_id
        assert peers[0].connection_id != peers[1].connection_id
        await asyncio.wait_for(hub.stop(), 5)
        for owner in (server, endpoint, seated):
            await asyncio.wait_for(until_none(owner), 10)
    finally:
        await asyncio.wait_for(server.stop(), 5)
        await asyncio.wait_for(endpoint.close(), 5)
        await asyncio.wait_for(hub.stop(), 5)
    for owner in (server, endpoint, seated):
        await refused(owner.sc_peer_info)

asyncio.run(main())
"#
        ),
    );
}

/// A server's and an endpoint's dial refused for the hub's chain length
/// raises with the typed refusal, `presented` and `limit` (#2889); the
/// default limit takes the same chain.
#[test]
fn a_refused_chain_reaches_python_typed() {
    let site = Site::new();
    run(
        &site,
        pyo3::ffi::c_str!(
            r#"
import asyncio

async def refusal(start):
    try:
        await asyncio.wait_for(start(), 10)
    except Exception as error:
        assert "more than this end's limit of 1" in str(error), error
        assert error.sc_key_exchange_failure is None, error
        return error.sc_peer_chain_refusal
    raise AssertionError(f"{start} was not refused")

async def main():
    hub = ScHub(listen="127.0.0.1:0", cert=hub_chain, key=hub_key, vmac=b"\x02\0\0\0\0\x01",
                ca_cert=ca, device_uuid=b"\x01" * 16)
    await asyncio.wait_for(hub.start(), 5)
    url = await hub.url()
    def server(vmac, **limit):
        return BACnetServer(2889, transport="sc", sc_hub=url, sc_vmac=vmac,
                            sc_device_uuid=vmac + bytes(10), sc_ca_cert=ca,
                            sc_client_cert=node_cert, sc_client_key=node_key, **limit)
    refused = server(b"\x02\0\0\0\0\x04", sc_peer_chain_limit=1)
    endpoint = ScEndpoint(device_instance=2890, sc_hub=url, sc_vmac=b"\x02\0\0\0\0\x05",
                          sc_ca_cert=ca, sc_client_cert=node_cert, sc_client_key=node_key,
                          sc_device_uuid=b"\x05" * 16, sc_peer_chain_limit=1)
    taken = server(b"\x02\0\0\0\0\x06")
    try:
        for start in (refused.start, endpoint.start):
            chain = await refusal(start)
            assert type(chain) is dict and chain == {"presented": 2, "limit": 1}, chain
        await asyncio.wait_for(taken.start(), 5)
        assert (await taken.sc_peer_info()) is not None
    finally:
        await asyncio.wait_for(taken.stop(), 5)
        await asyncio.wait_for(endpoint.close(), 5)
        await asyncio.wait_for(hub.stop(), 5)

asyncio.run(main())
"#
        ),
    );
}

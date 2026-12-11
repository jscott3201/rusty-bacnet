"""The BACnet/SC Network Port a Python server or endpoint registers (#2852):
its certificate File keywords and their refusals, a hosted ScHub lent as its
hub function, and, once started, the port's MAC_Address from the link, its
Network_Type below protocol revision 24 and the Device_UUID the link
connects with."""
import asyncio
import unittest

from rusty_bacnet import (
    BACnetServer, BacnetProtocolError, BacnetStateError, ObjectIdentifier, ObjectType,
    PropertyIdentifier as P, PropertyValue as V, ScEndpoint,
)
from test_sc_hub_mtls import MtlsFixture, SERVER_UUID

VMAC = b"\x02\0\0\0\0\2"
PORT = ObjectIdentifier(ObjectType.NETWORK_PORT, 2)


def endpoint(**overrides):
    # Construction reads no file and dials nothing, so these paths pass.
    settings = dict(device_instance=1, sc_hub="wss://localhost:1", sc_vmac=VMAC,
                    sc_ca_cert="/no/ca", sc_client_cert="/no/cert",
                    sc_client_key="/no/key", sc_device_uuid=b"a" * 16)
    settings.update(overrides)
    return ScEndpoint(**settings)


class CertificateFileKeywordTests(unittest.TestCase):
    def test_the_port_is_for_an_sc_server_only(self):
        with self.assertRaisesRegex(ValueError, 'requires transport="sc"'):
            BACnetServer(3000, "B/IP device").add_sc_network_port(2, "SC port")

    def test_the_port_needs_the_server_s_vmac(self):
        server = BACnetServer(3000, "SC device", transport="sc", sc_hub="wss://localhost:1",
                              sc_device_uuid=SERVER_UUID, sc_ca_cert="/no/ca",
                              sc_client_cert="/no/cert", sc_client_key="/no/key")
        with self.assertRaisesRegex(ValueError, "sc_vmac must be exactly 6 bytes"):
            server.add_sc_network_port(2, "SC port")
        self.assertEqual(server._pending_registration_count(), 0)

    def test_the_server_checks_the_instances(self):
        server = BACnetServer(3000, "SC device", transport="sc", sc_hub="wss://localhost:1",
                              sc_vmac=VMAC, sc_device_uuid=SERVER_UUID, sc_ca_cert="/no/ca",
                              sc_client_cert="/no/cert", sc_client_key="/no/key")
        with self.assertRaisesRegex(ValueError, "File instance 10 is named for two"):
            server.add_sc_network_port(2, "SC port", operational_certificate_file=10,
                                       issuer_certificate_files=(11, 10))
        with self.assertRaisesRegex(ValueError, "File instance 4194303 is not addressable"):
            server.add_sc_network_port(2, "SC port", certificate_signing_request_file=4194303)
        with self.assertRaises(BacnetProtocolError):
            server.add_sc_network_port(2, "SC port", network_number=65535)
        self.assertEqual(server._pending_registration_count(), 0)
        server.add_sc_network_port(2, "SC port", operational_certificate_file=10,
                                   issuer_certificate_files=(11, 12),
                                   certificate_signing_request_file=13)
        self.assertEqual(server._pending_registration_count(), 1)

    def test_the_endpoint_checks_the_instances(self):
        with self.assertRaisesRegex(ValueError, "File instance 4194300 is named for two"):
            endpoint(operational_certificate_file=4194300)
        endpoint(operational_certificate_file=10, issuer_certificate_files=(11, 12),
                 certificate_signing_request_file=13)

    def test_protocol_revision_24_stays_refused_on_sc(self):
        with self.assertRaisesRegex(ValueError, "23"):
            BACnetServer(3000, transport="sc", sc_hub="wss://localhost:1", sc_vmac=VMAC,
                         sc_device_uuid=SERVER_UUID, sc_ca_cert="/no/ca",
                         sc_client_cert="/no/cert", sc_client_key="/no/key",
                         protocol_revision=24)
        with self.assertRaisesRegex(ValueError, "23"):
            endpoint(protocol_revision=24)


def sc_server():
    return BACnetServer(3000, "SC device", transport="sc", sc_hub="wss://localhost:1",
                        sc_vmac=VMAC, sc_device_uuid=SERVER_UUID, sc_ca_cert="/no/ca",
                        sc_client_cert="/no/cert", sc_client_key="/no/key")


class LentHubTests(MtlsFixture):
    """A hub lent to the port: only a running one, and only its read-only
    view. Claim 24 on SC is refused, so no read reaches the rows it serves."""

    async def test_only_a_running_hub_is_lent(self):
        hub = self.hub()
        server = sc_server()
        with self.assertRaisesRegex(RuntimeError, "not started"):
            server.add_sc_network_port(2, "SC port", hub=hub)
        with self.assertRaisesRegex(ValueError, "hub_accept_uris needs a hub"):
            server.add_sc_network_port(2, "SC port", hub_accept_uris=["wss://hub.example"])
        self.assertEqual(server._pending_registration_count(), 0)
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        # A URI that would show a secret to every reader is refused.
        with self.assertRaisesRegex(ValueError, "accept URI"):
            server.add_sc_network_port(2, "SC port", hub=hub,
                                       hub_accept_uris=["wss://user:secret@hub.example"])
        self.assertEqual(server._pending_registration_count(), 0)
        server.add_sc_network_port(2, "SC port", hub=hub,
                                   hub_accept_uris=[await hub.url()])
        self.assertEqual(server._pending_registration_count(), 1)

    async def test_a_lend_does_not_wait_for_a_status_call(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        # Each status() holds the hub across an await on Tokio's threads; a
        # lend made meanwhile neither waits for it nor fails.
        calls = [asyncio.ensure_future(hub.status()) for _ in range(64)]
        for _ in range(64):
            sc_server().add_sc_network_port(2, "SC port", hub=hub)
        for status in await asyncio.wait_for(asyncio.gather(*calls), 5):
            self.assertTrue(status["listening"])

    async def test_a_stopped_hub_is_not_lent_and_a_restarted_one_is(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        await asyncio.wait_for(hub.stop(), 5)
        with self.assertRaises(BacnetStateError) as refused:
            sc_server().add_sc_network_port(2, "SC port", hub=hub)
        self.assertEqual(refused.exception.state, "not_running")
        await asyncio.wait_for(hub.start(), 3)
        server = sc_server()
        server.add_sc_network_port(2, "SC port", hub=hub)
        self.assertEqual(server._pending_registration_count(), 1)


class StartedScPortTests(MtlsFixture):
    async def test_the_started_port_reports_the_link(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        server = BACnetServer(
            3000, "SC device", transport="sc", sc_hub=await hub.url(), sc_vmac=VMAC,
            sc_device_uuid=SERVER_UUID, sc_ca_cert=self.path("site.pem"),
            sc_client_cert=self.path("server.pem"), sc_client_key=self.path("server.key"),
            protocol_revision=23)
        self.addAsyncCleanup(self.stop_server, server)
        server.add_sc_network_port(2, "SC port", network_number=7)
        await asyncio.wait_for(server.start(), 5)

        async def read(prop, oid=PORT):
            return await asyncio.wait_for(server.read_property(oid, prop), 3)

        # Our proprietary type below 24, and the VMAC the link connected with.
        self.assertEqual(await read(P.NETWORK_TYPE), V.enumerated(64))
        self.assertEqual(await read(P.MAC_ADDRESS), V.octet_string(VMAC))
        self.assertEqual(await read(P.NETWORK_NUMBER), V.unsigned(7))
        uuid = await read(P.DEVICE_UUID, ObjectIdentifier(ObjectType.DEVICE, 3000))
        self.assertEqual(bytes(uuid.value), SERVER_UUID)
        # The rows addendum cc adds stay out below 24.
        for prop in (P.SC_HUB_CONNECTOR_STATE, P.SC_PRIMARY_HUB_URI,
                     P.OPERATIONAL_CERTIFICATE_FILE):
            with self.subTest(absent=prop), self.assertRaises(BacnetProtocolError):
                await read(prop)
        # No certificate File below 24.
        with self.assertRaises(BacnetProtocolError):
            await read(P.OBJECT_NAME, ObjectIdentifier(ObjectType.FILE, 4194299))


if __name__ == "__main__":
    unittest.main()

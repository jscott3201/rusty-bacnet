"""Installed-native Python hub/node authentication; no system trust or persistent keys.

OpenSSL CLI creates a site CA and distinct operational certificates once per
session (openssl_fixture.py); each class gets copies in its own temporary root.
TLS negatives use independent stdlib TLS peers, not SC reconnect timeouts.
"""
import asyncio
import base64
import hashlib
import inspect
import itertools
import os
import socket
import ssl
import tempfile
import threading
import unittest
from pathlib import Path

from rusty_bacnet import (
    BACnetClient, BACnetServer, BacnetError, BacnetStateError, ObjectIdentifier, ObjectType,
    PropertyIdentifier, ScHub,
)

from openssl_fixture import site_authority
from port_retry import rerun_on_lost_port

# Deterministic test provisioning only, not defaults for deployed devices.
SERVER_UUID = bytes.fromhex("8e62ac46d7084226913776a32b619315")
CLIENT_UUID = bytes.fromhex("95dfe4ef97f6490d9a2cf2b4b0c0e682")
HUB_UUID = bytes.fromhex("9a21f1641a15454d9ed7e3a2710d7001")
HUB_VMAC = b"\x02\0\0\0\0\1"


class MtlsFixture(unittest.IsolatedAsyncioTestCase):
    """Shared fixture only: no inherited test methods or duplicate discovery."""
    @staticmethod
    async def close_raw(writer):
        """Close a raw test socket. The hub may already have reset it after its Close frame."""
        writer.close()
        try:
            await asyncio.wait_for(writer.wait_closed(), 3)
        except ConnectionResetError:
            pass  # Terminal cleanup only, never a protocol-read failure.

    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="bacnet-hub-mtls-")
        cls.addClassCleanup(cls.temp.cleanup)
        cls.root = Path(cls.temp.name)

        # Made once per session and copied, so each class still has its own root.
        site_authority().provide(cls.root, "foreign", "hub", "server", "client",
                                 "wrong", "expired", "future")

    def path(self, name):
        return str(self.root / name)

    def hub(self, **overrides):
        return ScHub(listen=overrides.get("listen", "127.0.0.1:0"),
                     cert=overrides.get("cert", self.path("hub.pem")),
                     key=overrides.get("key", self.path("hub.key")),
                     vmac=overrides.get("vmac", HUB_VMAC),
                     ca_cert=overrides.get("ca_cert", self.path("site.pem")),
                     device_uuid=overrides.get("device_uuid", HUB_UUID))

    def websocket(self, address, peer=None, ca="site", version=ssl.TLSVersion.TLSv1_3,
                  read_property=False, serve_ready=None, serve_done=None):
        """Bounded independent TLS + WebSocket handshake, including TLS 1.3 alerts.

        The post-handshake read matters: TLS 1.3 may report missing-client-cert
        rejection only after wrap_socket has returned on the initiating side.
        This synchronous call is always joined, not abandoned on asyncio timeout.
        """
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        ctx.minimum_version = ctx.maximum_version = version
        ctx.load_verify_locations(self.path(f"{ca}.pem"))
        if peer:
            ctx.load_cert_chain(self.path(f"{peer}.pem"), self.path(f"{peer}.key"))
        port = int(address.rsplit(":", 1)[1])
        with socket.create_connection(("127.0.0.1", port), timeout=3) as tcp:
            with ctx.wrap_socket(tcp, server_hostname="localhost") as tls:
                tls.sendall(
                    b"GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
                    b"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
                    b"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
                    b"Sec-WebSocket-Protocol: hub.bsc.bacnet.org\r\n\r\n")
                response = tls.recv(4096)
                self.assertTrue(response.startswith(b"HTTP/1.1 101"), response)
                if read_property or serve_ready is not None:
                    self.exchange_read_property(tls, serve_ready, serve_done)
                return tls.version()

    def exchange_read_property(self, tls, serve_ready=None, serve_done=None):
        # Literal SC Connect-Request/Accept, modeled on sc_frame's independent
        # connect_test_support vectors. This peer has its own provisioned UUID.
        def send(payload):
            self.assertLess(len(payload), 126)
            mask = os.urandom(4)
            tls.sendall(bytes([0x82, 0x80 | len(payload)]) + mask +
                        bytes(byte ^ mask[i % 4] for i, byte in enumerate(payload)))

        def exact(size):
            data = b""
            while len(data) < size:
                part = tls.recv(size - len(data))
                self.assertTrue(part, "peer closed during frame")
                data += part
            return data

        def receive():
            header = exact(2)
            self.assertEqual(header[0], 0x82)
            self.assertFalse(header[1] & 0x80)
            length = header[1] & 0x7f
            if length == 126:
                length = int.from_bytes(exact(2), "big")
            self.assertLess(length, 4096)
            return exact(length)

        vmac = b"\x02\0\0\0\0\3"
        send(b"\x06\x00\x22\x33" + vmac + CLIENT_UUID + b"\x05\xc4\x05\xc4")
        try:
            accepted = receive()
        except TimeoutError as error:
            raise AssertionError("timed out waiting for SC ConnectAccept") from error
        self.assertEqual(accepted[:4], b"\x07\x00\x22\x33")
        self.assertEqual(len(accepted), 30)
        self.assertEqual(accepted[4:10], HUB_VMAC)
        self.assertEqual(accepted[10:26], HUB_UUID)
        if serve_ready is not None:
            assert serve_done is not None
            serve_ready.set()
            # Independently respond to a native client's ReadProperty AI0/PV.
            for _ in range(8):
                request = receive()
                if request.endswith(b"\x0c\x0c\0\0\0\0\x19\x55"):
                    self.assertEqual(request[:2], b"\x01\x08")
                    self.assertEqual(request[4:10], b"\x02\0\0\0\0\2")
                    self.assertEqual(request[10:13], b"\x01\x04\x02")
                    invoke = request[14:15]
                    send(b"\x01\x04\x22\x35" + b"\x02\0\0\0\0\2" + b"\x01\x00" +
                         b"\x30" + invoke + b"\x0c\x0c\0\0\0\0\x19\x55\x3e\x44\x42\x91\0\0\x3f")
                    self.assertTrue(serve_done.wait(3), "native client did not finish reading")
                    return
            self.fail("no ReadProperty request within bounded incoming frames")
        self.invoke = getattr(self, "invoke", 0) + 1
        invoke = bytes([self.invoke])
        # Encapsulated-NPDU to destination; hub supplies the originating VMAC.
        send(b"\x01\x04\x22\x34" + b"\x02\0\0\0\0\2" +
             b"\x01\x04\x00\x03" + invoke + b"\x0c\x0c\0\0\0\0\x19\x55")
        # Ignore a bounded number of unsolicited I-Am packets; the reply is
        # independently asserted through exact APDU bytes (REAL 72.5).
        seen = []
        for _ in range(8):
            try:
                reply = receive()
            except TimeoutError as error:
                raise AssertionError(f"timed out waiting for ReadProperty ACK; frames={seen}") from error
            seen.append(reply.hex())
            if b"\x30" + invoke + b"\x0c" in reply:
                self.assertTrue(reply.endswith(
                    b"\x30" + invoke + b"\x0c\x0c\0\0\0\0\x19\x55\x3e\x44\x42\x91\0\0\x3f"), reply)
                return
        self.fail("no ReadProperty ACK within bounded incoming frames")

    async def stop_hub(self, hub):
        await asyncio.wait_for(hub.stop(), 5)

    async def stop_server(self, server):
        await asyncio.wait_for(server.stop(), 5)


class HubMtlsTests(MtlsFixture):
    async def test_absent_ca_cannot_admit_certificate_less_peer(self):
        # Baseline behavioral RED: the old constructor starts, then permits an
        # unauthenticated TLS/WebSocket upgrade. New early validation is valid.
        try:
            hub = self.hub(ca_cert=None)
        except ValueError as error:
            self.assertIn("ca_cert", str(error))
            return
        try:
            await asyncio.wait_for(hub.start(), 3)
            with self.assertRaises(ssl.SSLError):
                await asyncio.to_thread(self.websocket, await hub.address())
        finally:
            await asyncio.wait_for(hub.stop(), 3)

    async def test_constructor_signature_and_required_ca(self):
        parameters = inspect.signature(ScHub).parameters
        self.assertEqual(list(parameters), ["listen", "cert", "key", "vmac", "ca_cert", "device_uuid",
                                            "max_clients", "max_handshakes", "max_handshakes_per_source",
                                            "admission_policy",
                                            "graceful_disconnect_ack_ms", "graceful_ws_close_ms",
                                            "graceful_overall_ms", "handshake_tls_ms",
                                            "handshake_websocket_upgrade_ms",
                                            "handshake_connect_request_ms",
                  'probe_scan_interval_ms', 'probe_idle_age_ms', 'probe_ack_age_ms', 'probe_send_budget_ms', 'probe_liveness_bound_ms', 'broadcast_sender_burst', 'broadcast_sender_per_second', 'broadcast_global_burst', 'broadcast_global_per_second', 'control_rate_limit', 'relay_send_budget_ms', 'certificate_bindings', 'key_exchange', 'peer_chain_limit', 'authentication'])
        self.assertIsNone(parameters["ca_cert"].default)
        self.assertEqual(parameters["ca_cert"].kind, inspect.Parameter.POSITIONAL_OR_KEYWORD)
        self.assertIsNone(parameters["device_uuid"].default)
        self.assertEqual(parameters["device_uuid"].kind, inspect.Parameter.KEYWORD_ONLY)
        for name, default in [("max_clients", 256), ("max_handshakes", 256),
                              ("max_handshakes_per_source", 8),
                              ("admission_policy", "allow_all"),
                              ("graceful_disconnect_ack_ms", 5000),
                              ("graceful_ws_close_ms", 5000), ("graceful_overall_ms", 15000),
                              ("handshake_tls_ms", 10000),
                              ("handshake_websocket_upgrade_ms", 10000),
                              ("handshake_connect_request_ms", 10000),
                              ('probe_scan_interval_ms', 30000), ('probe_idle_age_ms', 60000), ('probe_ack_age_ms', 5000), ('probe_send_budget_ms', 5000), ('probe_liveness_bound_ms', 360000), ('broadcast_sender_burst', 1024), ('broadcast_sender_per_second', 128), ('broadcast_global_burst', 4096), ('broadcast_global_per_second', 512), ('control_rate_limit', None), ('relay_send_budget_ms', 5000), ('certificate_bindings', None)]:
            with self.subTest(name=name):
                self.assertEqual(parameters[name].default, default)
                self.assertEqual(parameters[name].kind, inspect.Parameter.KEYWORD_ONLY)
        args = ("127.0.0.1:0", self.path("hub.pem"), self.path("hub.key"), b"\x02\0\0\0\0\1")
        for extra in [(), (None,), ("",)]:
            with self.subTest(extra=extra), self.assertRaisesRegex(ValueError, "ca_cert"):
                ScHub(*args, *extra)
        hub = ScHub(*args, self.path("site.pem"), device_uuid=HUB_UUID)
        self.assertIsNone(await hub.address())
        try:
            await asyncio.wait_for(hub.start(), 3)
            self.assertEqual(await asyncio.to_thread(self.websocket, await hub.address(), "client"),
                             "TLSv1.3")
        finally:
            await asyncio.wait_for(hub.stop(), 3)

    async def test_invalid_files_fail_before_bind(self):
        for name, content in [("empty.pem", ""), ("garbage.pem", "not a certificate"),
                              ("invalid.pem", "-----BEGIN CERTIFICATE-----\nYQ==\n-----END CERTIFICATE-----\n")]:
            (self.root / name).write_text(content)
        cases = [({"ca_cert": self.path(name)}, message) for name, message in [
            ("empty.pem", "the CA bundle holds no certificate"),
            ("garbage.pem", "the CA bundle holds no certificate"),
            ("invalid.pem", "certificate 0 of the CA bundle can't be used"),
            ("missing.pem", "can't read the CA bundle file")]]
        cases += [({"ca_cert": str(self.root)}, "can't read the CA bundle file"),
                  ({"cert": self.path("empty.pem")}, "the certificate chain holds no certificate"),
                  ({"cert": self.path("missing.pem")}, "can't read the certificate chain file"),
                  ({"key": self.path("garbage.pem")}, "no PKCS#8, SEC1 or PKCS#1 private key found"),
                  ({"key": self.path("missing.pem")}, "can't read the private key file"),
                  ({"key": self.path("client.key")},
                   "the private key doesn't belong to the chain's leaf certificate")]
        for overrides, message in cases:
            with self.subTest(overrides=overrides):
                # Holding an already-bound port proves TLS validation precedes
                # bind: otherwise AddressInUse would replace the expected error.
                with socket.socket() as reservation:
                    reservation.bind(("127.0.0.1", 0))
                    reservation.listen()
                    address = f"127.0.0.1:{reservation.getsockname()[1]}"
                    hub = self.hub(listen=address, **overrides)
                    try:
                        with self.assertRaisesRegex(BacnetError, message):
                            await asyncio.wait_for(hub.start(), 3)
                        self.assertIsNone(await hub.address())
                    finally:
                        await asyncio.wait_for(hub.stop(), 3)

    async def test_rejected_peers_leave_trusted_read_property_usable(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        url, address = await hub.url(), await hub.address()
        server = BACnetServer(3000, "MTLS server", transport="sc", sc_hub=url,
                              sc_device_uuid=SERVER_UUID,
                              sc_vmac=b"\x02\0\0\0\0\2", sc_ca_cert=self.path("site.pem"),
                              sc_client_cert=self.path("server.pem"), sc_client_key=self.path("server.key"))
        self.addAsyncCleanup(self.stop_server, server)
        server.add_analog_input(0, "AI-0", 64, 72.5)
        await asyncio.wait_for(server.start(), 5)
        async def barrier():
            self.assertEqual(await asyncio.to_thread(
                self.websocket, address, "client", read_property=True), "TLSv1.3")

        await barrier()
        for peer, ca, version in [(None, "site", ssl.TLSVersion.TLSv1_3),
                                  ("wrong", "site", ssl.TLSVersion.TLSv1_3),
                                  ("expired", "site", ssl.TLSVersion.TLSv1_3),
                                  ("future", "site", ssl.TLSVersion.TLSv1_3),
                                  ("client", "foreign", ssl.TLSVersion.TLSv1_3),
                                  ("client", "site", ssl.TLSVersion.TLSv1_2)]:
            with self.subTest(peer=peer, ca=ca, version=version):
                # Timeout, refused TCP, EOF, or a WebSocket error is NOT a TLS
                # rejection oracle. Only a completed SSL protocol error passes.
                with self.assertRaises(ssl.SSLError) as rejected:
                    await asyncio.to_thread(self.websocket, address, peer, ca, version)
                self.assertNotIsInstance(rejected.exception, ssl.SSLEOFError)
                self.assertRegex(rejected.exception.reason, "ALERT|CERTIFICATE_VERIFY_FAILED")
                await barrier()
        self.assertEqual(await asyncio.to_thread(self.websocket, address, "client"), "TLSv1.3")
        await barrier()

class NodeCredentialTests(unittest.TestCase):
    def test_sc_constructor_requires_each_credential(self):
        # Genuine baseline RED: both existing APIs accepted missing credentials.
        # This does not claim a bypass of the now-mandatory hub verification.
        fields = ("sc_ca_cert", "sc_client_cert", "sc_client_key")
        omitted = object()
        for api, args in [(BACnetClient, ()), (BACnetServer, (3000,))]:
            for values in itertools.product((omitted, None, "", "placeholder.pem"), repeat=3):
                kwargs = {name: value for name, value in zip(fields, values) if value is not omitted}
                with self.subTest(api=api.__name__, credentials=kwargs):
                    if all(value == "placeholder.pem" for value in values):
                        api(*args, transport="sc", sc_device_uuid=SERVER_UUID, **kwargs)
                    else:
                        with self.assertRaisesRegex(ValueError, "sc_.*(cert|key)"):
                            api(*args, transport="sc", **kwargs)

    def test_non_sc_credentials_remain_optional_and_unread(self):
        for api, args in [(BACnetClient, ()), (BACnetServer, (3000,))]:
            for transport in ("bip", "ipv6", "mstp"):
                for value in (None, "", "not-a-real-file.pem"):
                    with self.subTest(api=api.__name__, transport=transport, value=value):
                        api(*args, transport=transport, sc_ca_cert=value,
                            sc_client_cert=value, sc_client_key=value)

    def test_sc_positional_defaults_and_following_slots(self):
        for api in (BACnetClient, BACnetServer):
            params = inspect.signature(api).parameters
            for name in ("sc_ca_cert", "sc_client_cert", "sc_client_key",
                         "sc_heartbeat_interval_ms", "sc_heartbeat_timeout_ms", "ipv6_interface"):
                self.assertIsNone(params[name].default)
                self.assertEqual(params[name].kind, inspect.Parameter.POSITIONAL_OR_KEYWORD)
        # Nonexistent paths are allowed until startup, including positional SC use.
        BACnetClient("0.0.0.0", 0, "255.255.255.255", 6000, "sc", "wss://localhost:1",
                     b"\x02\0\0\0\0\2", "ca.pem", "cert.pem", "key.pem", 30000, 60000, "::1",
                     sc_device_uuid=CLIENT_UUID)
        BACnetServer(3000, "SC", "0.0.0.0", 0, "255.255.255.255", "sc", "wss://localhost:1",
                     b"\x02\0\0\0\0\2", "ca.pem", "cert.pem", "key.pem", 30000, 60000, "::1",
                     "dcc-password", "reinit-password", sc_device_uuid=SERVER_UUID)


class NodeMtlsTests(MtlsFixture):
    def node(self, api, url, **overrides):
        kwargs = dict(transport="sc", sc_hub=url, sc_vmac=b"\x02\0\0\0\0\2",
                      sc_device_uuid=SERVER_UUID,
                      sc_ca_cert=self.path("site.pem"), sc_client_cert=self.path("server.pem"),
                      sc_client_key=self.path("server.key"))
        kwargs.update(overrides)
        return api(*((3000,) if api is BACnetServer else ()), **kwargs)

    async def start_node(self, node):
        if isinstance(node, BACnetServer):
            await asyncio.wait_for(node.start(), 5)
        else:
            self.assertIs(await asyncio.wait_for(node.__aenter__(), 5), node)

    async def test_invalid_local_files_do_not_dial_or_drain(self):
        cases = []
        for field, label, read_error in [
            ("sc_ca_cert", "CERTIFICATE", "the CA bundle"),
            ("sc_client_cert", "CERTIFICATE", "the certificate chain"),
            ("sc_client_key", "PRIVATE KEY", "the private key"),
        ]:
            for kind, contents in [("empty", ""), ("garbage", "not PEM"),
                                   ("bad-base64", f"-----BEGIN {label}-----\n%%%\n-----END {label}-----\n"),
                                   ("bad-der", f"-----BEGIN {label}-----\nYQ==\n-----END {label}-----\n")]:
                name = f"{field}-{kind}.pem"
                (self.root / name).write_text(contents)
                cases.append(({field: self.path(name)}, "TLS config error:"))
            cases.extend([({field: self.path("does-not-exist.pem")}, f"can't read {read_error} file"),
                          ({field: str(self.root)}, f"can't read {read_error} file")])
        cases.append(({"sc_client_key": self.path("client.key")},
                      "the private key doesn't belong to the chain's leaf certificate"))
        for api in (BACnetClient, BACnetServer):
            for overrides, message in cases:
                with self.subTest(api=api.__name__, overrides=overrides), socket.socket() as listener:
                    listener.bind(("127.0.0.1", 0))
                    listener.listen()
                    listener.setblocking(False)
                    address = listener.getsockname()
                    node = self.node(api, f"wss://127.0.0.1:{address[1]}", **overrides)
                    if isinstance(node, BACnetServer):
                        node.add_analog_input(0, "Pending AI", 64, 72.5)
                    try:
                        with self.assertRaisesRegex(RuntimeError, message) as rejected:
                            await self.start_node(node)
                        self.assertTrue(str(rejected.exception).startswith("TLS config error:"))
                        # A completed TCP dial would be queued even if immediately
                        # closed. Check the live accept queue, not a dial timeout.
                        with self.assertRaises(BlockingIOError):
                            listener.accept()
                        if isinstance(node, BACnetServer):
                            self.assertEqual(getattr(node, "_pending_registration_count")(), 1)
                    finally:
                        await self.stop_server(node)
                    # Qualify that this exact listener observes an actual dial.
                    listener.settimeout(3)
                    with socket.create_connection(address, timeout=3):
                        accepted, _ = listener.accept()
                        accepted.close()

    async def test_server_repairs_files_and_serves_preserved_registration(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        paths = {name: self.path(f"retry-{name}.pem") for name in
                 ("sc_ca_cert", "sc_client_cert", "sc_client_key")}
        node = self.node(BACnetServer, await hub.url(), **paths)
        self.addAsyncCleanup(self.stop_server, node)
        pending_count = getattr(node, "_pending_registration_count")
        node.add_analog_input(0, "Preserved AI", 64, 72.5)
        # Construction did not read these still-missing files. Repeated failures
        # cannot consume registrations; each start reloads repaired credentials.
        for field, source in [("sc_ca_cert", "site.pem"), ("sc_client_cert", "server.pem"),
                              ("sc_client_key", "client.key")]:
            with self.assertRaisesRegex(RuntimeError, "TLS config error:"):
                await self.start_node(node)
            self.assertEqual(pending_count(), 1)
            Path(paths[field]).write_bytes((self.root / source).read_bytes())
        with self.assertRaisesRegex(RuntimeError, "private key doesn't belong"):
            await self.start_node(node)
        self.assertEqual(pending_count(), 1)
        node.add_binary_input(1, "Added after failure")
        Path(paths["sc_client_key"]).write_bytes((self.root / "server.key").read_bytes())
        await self.start_node(node)
        self.assertEqual(pending_count(), 0)
        self.assertEqual(await asyncio.to_thread(self.websocket, await hub.address(), "client",
                                                read_property=True), "TLSv1.3")

    REPORTER = {"instance": 0, "audit_level": "audit_all", "auditable_operations": 2,
                "issue_confirmed_notifications": False}

    def kept_node(self, port):
        """A server aimed at 127.0.0.1:`port` with two registrations, a
        Reporter and an Audit recipient, all of which a refused start must
        leave for the next one (#2748)."""
        node = self.node(BACnetServer, f"wss://127.0.0.1:{port}")
        self.addAsyncCleanup(self.stop_server, node)
        node.add_analog_input(0, "Kept AI", 64, 72.5)
        node.add_file(7, "Kept file")
        node.add_audit_reporter(1, "Kept reporter")
        node.configure_audit_recipient({
            "kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)})
        node.configure_audit_reporters([{**self.REPORTER, "instance": 1}])
        return node

    async def serves_after_the_hub_arrives(self, node, port):
        """Bring a hub up where the node dials, start it, read it."""
        hub = self.hub(listen=f"127.0.0.1:{port}")
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        await self.start_node(node)
        self.assertEqual(getattr(node, "_pending_registration_count")(), 0)
        self.assertEqual(await asyncio.to_thread(self.websocket, await hub.address(), "client",
                                                read_property=True), "TLSv1.3")

    def free_port(self):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            return probe.getsockname()[1]

    async def test_a_refused_dial_keeps_the_registrations_for_the_next_start(self):
        # The hub is not there yet: the dial is refused after the Device is
        # built, and every registration, the Audit recipient and the
        # forwarding configuration are still there for the start that follows.
        async def run():
            port = self.free_port()
            node = self.kept_node(port)
            pending_count = getattr(node, "_pending_registration_count")
            self.assertEqual(pending_count(), 3)
            for _ in range(2):
                with self.assertRaises(Exception) as refused:
                    await self.start_node(node)
                self.assertNotIsInstance(refused.exception, asyncio.TimeoutError)
                self.assertEqual(pending_count(), 3)
                # Not frozen: a Reporter is selected again without error.
                node.configure_audit_reporters([{**self.REPORTER, "instance": 1}])
            # The registrations came back whole, so their names are taken.
            with self.assertRaisesRegex(ValueError, "duplicate object name: Kept AI"):
                node.add_binary_input(5, "Kept AI")
            node.add_binary_input(1, "Added after failure")
            await self.serves_after_the_hub_arrives(node, port)
        await rerun_on_lost_port(run)

    async def test_a_cancelled_start_in_flight_gives_back_what_it_took(self):
        async def hold(_reader, writer):
            held.append(writer)  # Accepted and never answered.

        async def settled(count, node):
            for _ in range(200):
                if getattr(node, "_pending_registration_count")() == count:
                    return
                await asyncio.sleep(0.05)
            self.fail("the registrations did not come back")

        async def run():
            held.clear()
            listener = await asyncio.start_server(hold, "127.0.0.1", 0)
            self.addAsyncCleanup(self.close_listener, listener, held)
            port = listener.sockets[0].getsockname()[1]
            node = self.kept_node(port)
            starting = asyncio.ensure_future(node.start())
            try:
                for call, text in (
                    (lambda: node.add_file(2, "Late"), "in progress"),
                    (node.start, "already in progress"),
                    (lambda: node.set_file_data(7, b"x"), "in progress"),
                    (lambda: node.configure_audit_notification_sink(1, policy="deny_all"),
                     "in progress"),
                    (lambda: node.configure_audit_reporters([{**self.REPORTER, "instance": 1}]),
                     "cannot configure"),
                ):
                    with self.assertRaisesRegex(RuntimeError, text) as caught:
                        call()
                    # A start under way refuses what only an unstarted
                    # server takes (#2819).
                    self.assertIsInstance(caught.exception, BacnetStateError)
                    self.assertEqual(caught.exception.state, "already_started")
            finally:
                starting.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await starting
            await settled(3, node)
            # Given back whole: the forwarding freeze is lifted and the
            # Audit recipient is there, so a start passes its own checks.
            node.configure_audit_reporters([{**self.REPORTER, "instance": 1}])
            again = asyncio.ensure_future(node.start())
            again.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await again
            await settled(3, node)
            # The fault is corrected (the hub is there): the same server
            # starts and serves.
            listener.close()
            for writer in held:
                writer.close()
            await self.serves_after_the_hub_arrives(node, port)
        held = []
        await rerun_on_lost_port(run)

    @staticmethod
    async def close_listener(listener, writers):
        listener.close()
        for writer in writers:
            writer.close()

    async def test_client_repairs_files_and_reads_through_trusted_hub(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        key = self.root / "retry-client.key"
        key.write_text("not a key")
        node = self.node(BACnetClient, await hub.url(), sc_client_key=str(key))
        self.addAsyncCleanup(self.stop_server, node)
        with self.assertRaisesRegex(RuntimeError, "TLS config error:"):
            await self.start_node(node)
        key.write_bytes((self.root / "server.key").read_bytes())
        await self.start_node(node)
        ready = threading.Event()
        done = threading.Event()
        peer = asyncio.create_task(asyncio.to_thread(
            self.websocket, await hub.address(), "client", serve_ready=ready, serve_done=done))
        try:
            self.assertTrue(await asyncio.to_thread(ready.wait, 3), "raw peer did not connect")
            value = await asyncio.wait_for(node.read_property(
                "02:00:00:00:00:03", ObjectIdentifier(ObjectType.ANALOG_INPUT, 0),
                PropertyIdentifier.PRESENT_VALUE), 3)
            self.assertEqual(value.value, 72.5)
        finally:
            # Socket operations have their own bounds; always join the worker.
            done.set()
            self.assertEqual(await peer, "TLSv1.3")

    def rejected_tls_peer(self, listener, cert, trust, version):
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.minimum_version = ctx.maximum_version = version
        ctx.load_cert_chain(self.path(f"{cert}.pem"), self.path(f"{cert}.key"))
        ctx.load_verify_locations(self.path(f"{trust}.pem"))
        ctx.verify_mode = ssl.CERT_REQUIRED
        listener.settimeout(3)
        tcp, _ = listener.accept()
        with tcp:
            tcp.settimeout(3)
            with self.assertRaises(ssl.SSLError) as rejected:
                with ctx.wrap_socket(tcp, server_side=True) as tls:
                    # TLS 1.3 rejection may arrive after handshake completion.
                    tls.recv(4096)
            self.assertNotIsInstance(rejected.exception, ssl.SSLEOFError)
            self.assertRegex(rejected.exception.reason, "ALERT|CERTIFICATE_VERIFY_FAILED|UNSUPPORTED_PROTOCOL")

    async def test_nodes_reject_untrusted_or_inactive_peers_and_tls12(self):
        # Independent TLS acceptor proves actual alerts, not SC timeout behavior.
        cases = [(cert, "site", "server", ssl.TLSVersion.TLSv1_3)
                 for cert in ("wrong", "expired", "future")]
        cases += [("hub", "site", cert, ssl.TLSVersion.TLSv1_3)
                  for cert in ("wrong", "expired", "future")]
        cases += [("hub", "foreign", "server", ssl.TLSVersion.TLSv1_3),
                  ("hub", "site", "server", ssl.TLSVersion.TLSv1_2)]
        for api in (BACnetClient, BACnetServer):
            for cert, trust, local, version in cases:
                with self.subTest(api=api.__name__, cert=cert, trust=trust, local=local, version=version):
                    with socket.socket() as listener:
                        listener.bind(("127.0.0.1", 0))
                        listener.listen()
                        node = self.node(api, f"wss://localhost:{listener.getsockname()[1]}",
                                         sc_client_cert=self.path(f"{local}.pem"),
                                         sc_client_key=self.path(f"{local}.key"))
                        peer = asyncio.create_task(asyncio.to_thread(
                            self.rejected_tls_peer, listener, cert, trust, version))
                        try:
                            with self.assertRaises(BacnetError):
                                await self.start_node(node)
                        finally:
                            try:
                                await peer
                            finally:
                                await self.stop_server(node)


class NodeIdentityMtlsTests(MtlsFixture):
    """Real native nodes, independent wire bytes, and intended hub replacement."""
    def node(self, api, url, uuid, vmac=None):
        server = api is BACnetServer
        node = api(*((3000,) if server else ()), transport="sc", sc_hub=url,
                   sc_vmac=vmac or b"\x02\0\0\0\0" + bytes([4 if server else 2]),
                   sc_device_uuid=uuid, sc_ca_cert=self.path("site.pem"),
                   sc_client_cert=self.path("server.pem" if server else "client.pem"),
                   sc_client_key=self.path("server.key" if server else "client.key"))
        self.addAsyncCleanup(self.stop_server, node)
        if server:
            node.add_analog_input(0, "Identity AI", 64, 72.5)
        return node

    async def start_node(self, node):
        await asyncio.wait_for(node.start() if isinstance(node, BACnetServer)
                               else node.__aenter__(), 5)

    async def read_value(self, client):
        value = await asyncio.wait_for(client.read_property(
            "02:00:00:00:00:04", ObjectIdentifier(ObjectType.ANALOG_INPUT, 0),
            PropertyIdentifier.PRESENT_VALUE), 3)
        self.assertEqual(value.value, 72.5)

    async def frame(self, reader, masked):
        header = await asyncio.wait_for(reader.readexactly(2), 3)
        self.assertTrue(header[0] & 0x80, "expected final frame")
        self.assertEqual(bool(header[1] & 0x80), masked)
        size = header[1] & 0x7f
        if size == 126:
            size = int.from_bytes(await asyncio.wait_for(reader.readexactly(2), 3), "big")
        self.assertLess(size, 4096)
        mask = await asyncio.wait_for(reader.readexactly(4), 3) if masked else None
        payload = await asyncio.wait_for(reader.readexactly(size), 3)
        if mask:
            payload = bytes(value ^ mask[i % 4] for i, value in enumerate(payload))
        return header[0] & 0x0f, payload

    async def send_frame(self, writer, payload, masked=False, opcode=2):
        self.assertLess(len(payload), 126)
        mask = b"\x12\x34\x56\x78" if masked else b""
        wire = bytes(value ^ mask[i % 4] for i, value in enumerate(payload)) if mask else payload
        writer.write(bytes([0x80 | opcode, len(payload) | (0x80 if masked else 0)]) + mask + wire)
        await asyncio.wait_for(writer.drain(), 3)

    async def test_uuid_owned_wire_bytes_across_stop_start_and_recreation(self):
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_3
        context.load_cert_chain(self.path("hub.pem"), self.path("hub.key"))
        context.load_verify_locations(self.path("site.pem"))
        context.verify_mode = ssl.CERT_REQUIRED
        for api, uuid, vmac in [(BACnetClient, CLIENT_UUID, b"\x02\0\0\0\0\2"),
                                (BACnetServer, SERVER_UUID, b"\x02\0\0\0\0\4")]:
            tasks, observed = [], []

            async def peer(reader, writer):
                tasks.append(asyncio.current_task())
                try:
                    request = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 3)
                    headers = dict(line.split(b":", 1) for line in request.split(b"\r\n")[1:] if b":" in line)
                    key = next(value.strip() for name, value in headers.items()
                               if name.lower() == b"sec-websocket-key")
                    accept = base64.b64encode(hashlib.sha1(
                        key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest())
                    writer.write(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n"
                                 b"Connection: Upgrade\r\nSec-WebSocket-Accept: " + accept +
                                 b"\r\nSec-WebSocket-Protocol: hub.bsc.bacnet.org\r\n\r\n")
                    await asyncio.wait_for(writer.drain(), 3)
                    opcode, connect = await self.frame(reader, True)
                    # Independent base-2020 AB.2.10 offsets, not a product decoder.
                    self.assertEqual(opcode, 2)
                    self.assertEqual(len(connect), 30)
                    self.assertEqual(connect[:4], b"\x06\0\0\1")
                    self.assertEqual(connect[4:10], vmac)
                    self.assertEqual(connect[10:26], uuid)
                    self.assertEqual(connect[26:], b"\x16\x49\x05\xc6")
                    observed.append(connect[10:26])
                    await self.send_frame(writer, b"\x07\0\0\1" + b"\x02\0\0\0\0\x09" +
                                          bytes.fromhex("4a015cf2ec394d58ac2d11e1761ce86d") + b"\x05\xc4\x05\xc4")
                    # Identity is established above. Drain until owned shutdown;
                    # server stop/drop does not promise a graceful SC exchange.
                    async def drain_until_closed():
                        while await reader.read(4096):
                            pass
                    await asyncio.wait_for(drain_until_closed(), 3)
                finally:
                    await self.close_raw(writer)

            listener = await asyncio.start_server(peer, "127.0.0.1", 0, ssl=context)
            url = f"wss://localhost:{listener.sockets[0].getsockname()[1]}"
            source = bytearray(uuid)
            node = self.node(api, url, source)
            source[:] = bytes(16)  # Cannot change retained configuration.
            try:
                for lifecycle in range(3):
                    if lifecycle == 2:
                        node = self.node(api, url, uuid)  # Fresh application object, same stored UUID.
                    await self.start_node(node)
                    await self.stop_server(node)
                self.assertEqual(observed, [uuid] * 3)
            finally:
                await self.stop_server(node)
                listener.close()
                await listener.wait_closed()
                # Bound every socket operation and join all owned peer tasks.
                await asyncio.gather(*tasks)

    async def incumbent(self, address, uuid, hub_vmac=HUB_VMAC, hub_uuid=HUB_UUID):
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_3
        context.load_verify_locations(self.path("site.pem"))
        context.load_cert_chain(self.path("client.pem"), self.path("client.key"))
        reader, writer = await asyncio.wait_for(asyncio.open_connection(
            "127.0.0.1", int(address.rsplit(":", 1)[1]), ssl=context, server_hostname="localhost"), 3)
        try:
            writer.write(b"GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
                         b"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
                         b"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
                         b"Sec-WebSocket-Protocol: hub.bsc.bacnet.org\r\n\r\n")
            await asyncio.wait_for(writer.drain(), 3)
            response = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 3)
            self.assertTrue(response.startswith(b"HTTP/1.1 101"), response)
            await self.send_frame(writer, b"\x06\0\x22\x33" + b"\x02\0\0\0\0\3" + uuid +
                                  b"\x05\xc4\x05\xc4", masked=True)
            opcode, accepted = await self.frame(reader, False)
            self.assertEqual(opcode, 2)
            self.assertEqual(accepted[:4], b"\x07\0\x22\x33")
            self.assertEqual(len(accepted), 30)
            self.assertEqual(accepted[4:10], hub_vmac)
            self.assertEqual(accepted[10:26], hub_uuid)
            return reader, writer
        except BaseException:
            await self.close_raw(writer)
            raise

    async def test_hub_owned_identity_survives_stop_start_and_fresh_object(self):
        # The fresh object rebinds the stopped hub's port, which another
        # process can take in between (#1419).
        await rerun_on_lost_port(self.identity_survives_stop_start_and_fresh_object)

    async def identity_survives_stop_start_and_fresh_object(self):
        # Sparse/non-RFC-shaped input proves only whole-zero is rejected. These
        # are caller-provisioned test identities, not deployment defaults.
        uuid = bytes.fromhex("000102030405000700090a0b0c0d0e0f")
        vmac = b"\xff\0\0\0\0\x51"
        source = bytearray(uuid)
        hub = self.hub(device_uuid=source, vmac=vmac)
        source[:] = bytes(16)
        address = None
        for lifecycle in range(3):
            if lifecycle == 2:
                hub = self.hub(listen=address, device_uuid=uuid, vmac=vmac)
            try:
                await asyncio.wait_for(hub.start(), 3)
                address = await hub.address()
                reader, writer = await self.incumbent(address, CLIENT_UUID, vmac, uuid)
                try:
                    # Exact Accept bytes are checked above. Observe actual worker
                    # teardown while the peer is still connected, not timeout.
                    await self.stop_hub(hub)
                    self.assertEqual(await asyncio.wait_for(reader.read(1), 3), b"")
                finally:
                    await self.close_raw(writer)
            finally:
                await self.stop_hub(hub)
            # No separate probe: the fresh object's start on the last
            # lifecycle's address rebinds that port itself, and fails if the
            # stopped hub kept it.

    async def test_distinct_nodes_and_same_uuid_replacement_leave_other_node_usable(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        url, address = await hub.url(), await hub.address()
        for api, uuid, other_api, other_uuid in [
                (BACnetClient, CLIENT_UUID, BACnetServer, SERVER_UUID),
                (BACnetServer, SERVER_UUID, BACnetClient, CLIENT_UUID)]:
            other = self.node(other_api, url, other_uuid)
            await self.start_node(other)
            node = self.node(api, url, uuid)
            try:
                await self.start_node(node)
                await self.read_value(node if api is BACnetClient else other)
                await self.stop_server(node)
                for lifecycle in range(2):
                    reader, writer = await self.incumbent(address, uuid)
                    try:
                        # A fresh client resets its invoke IDs. Give it a fresh
                        # VMAC so the surviving server's exact-request duplicate
                        # cache is not this identity test's accidental subject.
                        vmac = b"\x02\0\0\0\0" + bytes([5 + lifecycle]) if api is BACnetClient else None
                        node = self.node(api, url, uuid, vmac)
                        await self.start_node(node)
                        # Same UUID with a different VMAC replaces the incumbent;
                        # observe actual WebSocket Close, not a timeout/failed read.
                        for _ in range(8):
                            opcode, data = await self.frame(reader, False)
                            if opcode == 8:
                                # The replacement close says 1000 (#2463).
                                self.assertEqual(data, b"\x03\xe8")
                                break
                            self.assertEqual(opcode, 2)
                            self.assertEqual(data[0], 1)
                        else:
                            self.fail("same-identity incumbent did not close")
                        await self.read_value(node if api is BACnetClient else other)
                    finally:
                        await self.close_raw(writer)
                        await self.stop_server(node)
            finally:
                await self.stop_server(node)
                await self.stop_server(other)

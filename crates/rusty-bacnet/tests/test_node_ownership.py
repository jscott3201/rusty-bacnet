"""``BACnetNode`` as one owner of one link (#2617, installed extension):

- one B/IP node receives and initiates through one socket (a bind conflict
  shows it, beside reads both ways);
- its I-Am and Device agree on its identity;
- its client and server work at the same time (asyncio.gather, no callbacks);
- a cancelled read leaves it usable, and ``close()`` is idempotent;
- its client and server refuse calls after the close, naming the node;
- a protocol error keeps its attributes;
- each constructor checks its keywords before any I/O;
- a refused or cancelled start gives the objects back.

Missing openssl or serial hardware is reported apart from protocol failures,
by skips and explicit asserts.
"""

from __future__ import annotations

import asyncio
import errno
import socket
import tempfile
import unittest
from pathlib import Path
from typing import Any

from rusty_bacnet import (
    BacnetAbortError,
    BacnetError,
    BacnetProtocolError,
    BacnetStateError,
    BacnetTransportError,
    BACnetClient,
    BACnetNode,
    BACnetServer,
    ScHub,
    ObjectIdentifier,
    ObjectType,
    PropertyIdentifier,
)

from openssl_fixture import require_openssl, site_authority
from port_retry import rerun_on_lost_port


def address_port(address: str) -> int:
    """The port of a started node's "host:port" local address.

    Nodes here bind port 0 and report the port they got: B/IP binds the
    wildcard address, so a port probed free beforehand can be taken by the
    time it binds (#993).
    """
    return int(address.rsplit(":", 1)[1])


def bip_kwargs(**overrides):
    args = {
        "device_instance": 1001,
        "vendor_id": 42,
        "interface": "127.0.0.1",
        "broadcast_address": "127.255.255.255",
    }
    args.update(overrides)
    return args


class NodeSurfaceTests(unittest.TestCase):
    def test_no_python_callback_registry(self):
        names = [name for name in dir(BACnetNode)
                 if "callback" in name.lower() or name.startswith("on_")]
        self.assertEqual(names, [])


class BipConstructorTests(unittest.TestCase):
    """Builder-time validation only; no I/O here."""

    def test_queue_capacity_zero_rejected(self):
        with self.assertRaisesRegex(ValueError, "queue_capacity"):
            BACnetNode.bip(**bip_kwargs(port=0, queue_capacity=0))

    def test_invalid_interface_rejected_before_bind(self):
        with self.assertRaises(ValueError):
            BACnetNode.bip(**bip_kwargs(port=0, interface="not-an-ip"))

    def test_invalid_broadcast_rejected_before_bind(self):
        with self.assertRaises(ValueError):
            BACnetNode.bip(**bip_kwargs(port=0, broadcast_address="bogus"))

    def test_invalid_instance_rejected(self):
        with self.assertRaises(ValueError):
            BACnetNode.bip(**bip_kwargs(port=0, device_instance=4_194_304))

    def test_invalid_max_apdu_rejected(self):
        with self.assertRaisesRegex(ValueError, "max-APDU|APDU|apdu|invalid"):
            BACnetNode.bip(**bip_kwargs(port=0, max_apdu=49))

    def test_non_table_max_apdu_declarations_accepted(self):
        for raw in (999, 1474):
            with self.subTest(max_apdu=raw):
                endpoint = BACnetNode.bip(**bip_kwargs(port=0, max_apdu=raw))
                self.assertEqual(endpoint.device_instance, 1001)

    def test_bad_uuid_length_rejected(self):
        with self.assertRaisesRegex(ValueError, "16 bytes"):
            BACnetNode.bip(**bip_kwargs(port=0, device_uuid=b"\x01\x02"))

    def test_negative_vendor_raises_overflow(self):
        with self.assertRaises(OverflowError):
            BACnetNode.bip(**bip_kwargs(port=0, vendor_id=-1))

    def test_the_default_vendor_is_the_servers(self):
        # BACnetServer's vendor, through the one DeviceIdentity.
        endpoint = BACnetNode.bip(device_instance=1234, port=0)
        self.assertEqual(endpoint.vendor_id, 555)
        self.assertEqual(endpoint.device_instance, 1234)

    def test_pending_registrations_available_before_start(self):
        endpoint = BACnetNode.bip(**bip_kwargs(port=0))
        pending = getattr(endpoint.server, "_pending_registration_count")
        self.assertEqual(pending(), 0)
        endpoint.server.add_analog_input(instance=1, name="Zone", present_value=1.0)
        endpoint.server.add_binary_value(instance=1, name="Override")
        self.assertEqual(pending(), 2)


class MstpConstructorTests(unittest.TestCase):
    """MS/TP validation mirrors the current wrappers (no serial open here)."""

    def test_missing_serial_rejected(self):
        with self.assertRaises(TypeError):
            BACnetNode.mstp(device_instance=1)  # type: ignore[call-arg]

    def test_bad_baud_rejected(self):
        with self.assertRaisesRegex(ValueError, "baud"):
            BACnetNode.mstp(device_instance=1, serial_port="/tmp/nonexistent", baud=12345)

    def test_bad_mac_rejected(self):
        with self.assertRaisesRegex(ValueError, "mac"):
            BACnetNode.mstp(device_instance=1, serial_port="/tmp/nonexistent", mac=128)

    def test_mac_above_max_master_rejected(self):
        with self.assertRaisesRegex(ValueError, "mac"):
            BACnetNode.mstp(
                device_instance=1,
                serial_port="/tmp/nonexistent",
                mac=4,
                max_master=3,
            )

    def test_apdu_above_mstp_bound_rejected(self):
        with self.assertRaisesRegex(ValueError, "480"):
            BACnetNode.mstp(
                device_instance=1, serial_port="/tmp/nonexistent", max_apdu=1476
            )

    def test_extended_frames_lift_the_apdu_bound(self):
        # #1663: extended frames carry APDUs of up to 1476; the default is
        # unchanged.
        with self.assertRaisesRegex(ValueError, "extended_frames=True"):
            BACnetNode.mstp(
                device_instance=1, serial_port="/tmp/nonexistent", max_apdu=1476
            )
        endpoint = BACnetNode.mstp(
            device_instance=1,
            serial_port="/tmp/nonexistent",
            max_apdu=1476,
            extended_frames=True,
        )
        self.assertEqual(endpoint.device_instance, 1)
        with self.assertRaises(TypeError):
            # Everything after device_instance is a keyword.
            BACnetNode.mstp(1, "/tmp/nonexistent")  # type: ignore[misc]

    def test_echo_keywords_follow_the_client_rules(self):
        # #1663: as BACnetClient's echo and echo_grace_ms (#1653).
        for kwargs in ({}, {"echo": True}, {"echo": True, "echo_grace_ms": 60}):
            with self.subTest(**kwargs):
                BACnetNode.mstp(device_instance=1, serial_port="/tmp/nonexistent", **kwargs)
        for kwargs, message in (
            ({"echo": True, "echo_grace_ms": 0}, "at least 1"),
            ({"echo_grace_ms": 25}, "needs echo=True"),
            ({"echo_grace_ms": 0}, "needs echo=True"),
        ):
            with self.subTest(**kwargs):
                with self.assertRaisesRegex(ValueError, message):
                    BACnetNode.mstp(device_instance=1, serial_port="/tmp/nonexistent", **kwargs)
        for grace in (-1, 4_294_967_296):
            with self.subTest(grace=grace):
                with self.assertRaises(OverflowError):
                    BACnetNode.mstp(
                        device_instance=1,
                        serial_port="/tmp/nonexistent",
                        echo=True,
                        echo_grace_ms=grace,
                    )

    def test_timing_keywords_are_checked_at_construction(self):
        # #1654, #1655: the pad and the two timeouts, as for BACnetClient.
        for kwargs in (
            {"transmit_latency_pad_ms": 0},
            {"transmit_latency_pad_ms": 15},
            {"usage_timeout_ms": 20, "reply_timeout_ms": 255},
            {"usage_timeout_ms": 35, "reply_timeout_ms": 300},
        ):
            with self.subTest(**kwargs):
                BACnetNode.mstp(device_instance=1, serial_port="/tmp/nonexistent", **kwargs)
        for kwargs, field in (
            ({"transmit_latency_pad_ms": 16}, "transmit_latency_pad"),
            ({"usage_timeout_ms": 19}, "usage_timeout"),
            ({"usage_timeout_ms": 36}, "usage_timeout"),
            ({"reply_timeout_ms": 254}, "reply_timeout"),
            ({"reply_timeout_ms": 301}, "reply_timeout"),
        ):
            with self.subTest(**kwargs):
                with self.assertRaisesRegex(ValueError, field):
                    BACnetNode.mstp(device_instance=1, serial_port="/tmp/nonexistent", **kwargs)
        with self.assertRaises(OverflowError):
            BACnetNode.mstp(
                device_instance=1, serial_port="/tmp/nonexistent", usage_timeout_ms=-1
            )

    def test_queue_zero_rejected(self):
        with self.assertRaisesRegex(ValueError, "queue_capacity"):
            BACnetNode.mstp(
                device_instance=1, serial_port="/tmp/nonexistent", queue_capacity=0
            )


class ScConstructorTests(unittest.TestCase):
    """SC validation: single UUID source, hub parity for VMAC/heartbeat."""

    def sc_kwargs(self, **overrides):
        args = {
            "device_instance": 1001,
            "hub": "wss://localhost:1",
            "vmac": b"\x02\x00\x00\x00\x00\x01",
            "ca_cert": "absent-ca.pem",
            "client_cert": "absent-cert.pem",
            "client_key": "absent-key.pem",
            "device_uuid": bytes.fromhex("8e62ac46d7084226913776a32b619315"),
        }
        args.update(overrides)
        return args

    def test_missing_uuid_rejected(self):
        kwargs = self.sc_kwargs()
        del kwargs["device_uuid"]
        with self.assertRaises(TypeError):
            BACnetNode.sc(**kwargs)  # type: ignore[call-arg]

    def test_zero_uuid_rejected(self):
        with self.assertRaisesRegex(ValueError, "all zero"):
            BACnetNode.sc(**self.sc_kwargs(device_uuid=bytes(16)))

    def test_short_uuid_rejected(self):
        with self.assertRaisesRegex(ValueError, "16 bytes"):
            BACnetNode.sc(**self.sc_kwargs(device_uuid=b"\x01\x02"))

    def test_vmac_length_is_runtime_error(self):
        with self.assertRaises(RuntimeError):
            BACnetNode.sc(**self.sc_kwargs(vmac=b"\x01\x02"))

    def test_reserved_vmac_rejected(self):
        with self.assertRaises(ValueError):
            BACnetNode.sc(**self.sc_kwargs(vmac=bytes(6)))

    def test_missing_credentials_rejected(self):
        with self.assertRaises(ValueError):
            BACnetNode.sc(**self.sc_kwargs(ca_cert=""))

    def test_heartbeat_range_rejected(self):
        with self.assertRaises(ValueError):
            BACnetNode.sc(**self.sc_kwargs(heartbeat_interval_ms=999))
        with self.assertRaises(ValueError):
            BACnetNode.sc(
                **self.sc_kwargs(
                    heartbeat_interval_ms=30000, heartbeat_timeout_ms=30000
                )
            )


class BipLifecycleTests(unittest.IsolatedAsyncioTestCase):
    async def test_concurrent_start_context_and_none_cleanup(self):
        # The release probe can lose the freed port to another process (#1419).
        await rerun_on_lost_port(self.concurrent_start_context_and_none_cleanup)

    async def concurrent_start_context_and_none_cleanup(self):
        endpoint = BACnetNode.bip(**bip_kwargs(port=0))

        async def start():
            await endpoint.start()

        results = await asyncio.gather(start(), start(), return_exceptions=True)
        self.assertEqual(sum(result is None for result in results), 1)
        self.assertEqual(sum(isinstance(result, BacnetError) for result in results), 1)
        # The second start is a lifecycle refusal (#1833): BacnetStateError,
        # still a BacnetError and a RuntimeError.
        refused = next(result for result in results if result is not None)
        self.assertIsInstance(refused, BacnetStateError)
        self.assertIsInstance(refused, RuntimeError)
        self.assertEqual(refused.state, "already_started")
        try:
            port = address_port(await endpoint.local_address())
            self.assertIs(await endpoint.__aenter__(), endpoint)
            self.assertTrue((await endpoint.status())["is_running"])
        finally:
            self.assertIsNone(await endpoint.__aexit__(None, None, None))
        self.assertIsNone(await endpoint.close())
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.bind(("0.0.0.0", port))
        endpoint.server.add_analog_input(instance=9, name="Restart")
        self.assertIsNone(await endpoint.start())
        self.assertIsNone(await endpoint.close())

    async def test_context_exit_preserves_body_exception(self):
        endpoint = BACnetNode.bip(**bip_kwargs(port=0))
        with self.assertRaisesRegex(ValueError, "body failure"):
            async with endpoint:
                raise ValueError("body failure")
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await endpoint.status()

    async def test_pre_start_accessors_fail_and_close_idempotent(self):
        endpoint = BACnetNode.bip(**bip_kwargs(port=0))
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await endpoint.status()
        with self.assertRaisesRegex(RuntimeError, "the node is not running"):
            await endpoint.client.discovered_devices()
        with self.assertRaisesRegex(RuntimeError, "the node is not running"):
            await endpoint.server.local_address()
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await endpoint.broadcast_i_am()
        # Close before start is a safe no-op.
        await asyncio.wait_for(endpoint.close(), 5)
        await asyncio.wait_for(endpoint.close(), 5)

    async def test_second_start_raises_without_rebinding(self):
        endpoint = BACnetNode.bip(**bip_kwargs(port=0))
        await asyncio.wait_for(endpoint.start(), 10)
        try:
            with self.assertRaises(BacnetError):
                await asyncio.wait_for(endpoint.start(), 10)
        finally:
            await asyncio.wait_for(endpoint.close(), 5)

    async def test_add_after_start_rejected_and_pending_drained(self):
        endpoint = BACnetNode.bip(**bip_kwargs(port=0))
        endpoint.server.add_analog_input(instance=1, name="Zone", present_value=1.0)
        pending = getattr(endpoint.server, "_pending_registration_count")
        self.assertEqual(pending(), 1)
        await asyncio.wait_for(endpoint.start(), 10)
        try:
            self.assertEqual(pending(), 0)
            with self.assertRaisesRegex(RuntimeError, "while the node runs"):
                endpoint.server.add_analog_input(instance=2, name="Late")
        finally:
            await asyncio.wait_for(endpoint.close(), 5)

    async def test_context_manager_double_exit_safe(self):
        endpoint = BACnetNode.bip(**bip_kwargs(port=0))
        async with endpoint:
            status = await endpoint.status()
            self.assertTrue(status["is_running"])
            await asyncio.wait_for(endpoint.close(), 5)
        await asyncio.wait_for(endpoint.close(), 5)
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await endpoint.status()

    async def test_status_snapshot_keys_and_redaction(self):
        endpoint = BACnetNode.bip(
            **bip_kwargs(port=0, device_instance=5555, vendor_id=99)
        )
        endpoint.server.add_analog_input(instance=1, name="Zone", present_value=3.0)
        await asyncio.wait_for(endpoint.start(), 10)
        try:
            status = await endpoint.status()
            self.assertEqual(
                set(status),
                {
                    "is_running",
                    "device_instance",
                    "vendor_id",
                    "max_apdu",
                    "transport",
                    "local_address",
                    "active_leases",
                    "ingress_policy",
                    "no_server_role",
                    "no_client_role",
                    "unclaimed_terminal",
                    "unconfirmed_full_drops",
                    "confirmed_full_drops",
                    "answer_full_drops",
                    "policy_full_drops",
                    "number_control_full_drops",
                    "client_seat_apdus",
                    "client_seat_full_drops",
                    "client_seat_control_full_drops",
                    "server_seat_apdus",
                    "server_seat_full_drops",
                    "server_seat_unclaimed_cov_notifications",
                },
            )
            self.assertTrue(status["is_running"])
            self.assertEqual(status["device_instance"], 5555)
            self.assertEqual(status["vendor_id"], 99)
            self.assertEqual(status["transport"], "bip")
            self.assertIn("127.0.0.1", status["local_address"])
            blob = repr(status).lower()
            for token in ("key", "cert", "pem", "uuid", "begin"):
                self.assertNotIn(token, blob)
        finally:
            await asyncio.wait_for(endpoint.close(), 5)


class BipFunctionalTests(unittest.IsolatedAsyncioTestCase):
    """One node receives + initiates; single-bind assertion via conflict."""

    async def test_single_transport_receives_and_initiates(self):
        first = BACnetNode.bip(
            **bip_kwargs(port=0, device_instance=1001, device_name="Endpoint A")
        )
        first.server.add_analog_input(instance=1, name="A-Temp", units=62, present_value=21.5)
        second = BACnetNode.bip(
            **bip_kwargs(port=0, device_instance=1002, device_name="Endpoint B")
        )
        second.server.add_analog_input(instance=1, name="B-Temp", units=62, present_value=99.0)
        async with first:
            async with second:
                addr_a = await first.local_address()
                addr_b = await second.local_address()
                self.assertNotEqual(addr_a, addr_b)
                self.assertIsNone(await first.broadcast_i_am())
                first_client = first.client
                second_client = second.client
                oid = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
                a_reads_b, b_reads_a = await asyncio.gather(
                    asyncio.wait_for(
                        first_client.read_property(
                            addr_b,
                            oid,
                            PropertyIdentifier.PRESENT_VALUE,
                        ),
                        10,
                    ),
                    asyncio.wait_for(
                        second_client.read_property(
                            addr_a,
                            oid,
                            PropertyIdentifier.PRESENT_VALUE,
                        ),
                        10,
                    ),
                )
                # Each single socket handled one direction out + the other in.
                self.assertEqual(a_reads_b.value, 99.0)
                self.assertEqual(b_reads_a.value, 21.5)

    async def test_single_bind_conflict_proves_one_socket(self):
        # A cancelled request's invoke ID is held for one APDU timeout
        # (#3037): a short one lets the probe's come back within the wait.
        first = BACnetNode.bip(**bip_kwargs(port=0, device_instance=2001, apdu_timeout_ms=500))
        second = None
        try:
            await asyncio.wait_for(first.start(), 10)
            # Observe the actual source independently while the first socket
            # remains bound, and compare it with the active address projection.
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
                peer.bind(("127.0.0.1", 0))
                peer.setblocking(False)
                client = first.client
                probe = asyncio.ensure_future(client.read_property(
                    f"127.0.0.1:{peer.getsockname()[1]}",
                    ObjectIdentifier(ObjectType.DEVICE, 2001),
                    PropertyIdentifier.DESCRIPTION,
                ))
                try:
                    wire, source = await asyncio.wait_for(
                        asyncio.get_running_loop().sock_recvfrom(peer, 2048), 5
                    )
                    self.assertEqual(await first.local_address(), f"{source[0]}:{source[1]}")
                    self.assertEqual(wire[:2], b"\x81\x0a")
                    self.assertEqual(wire[9], 12)  # ReadProperty
                    expected = b"\x0c" + ((8 << 22) | 2001).to_bytes(4, "big") + b"\x19\x1c"
                    self.assertEqual(wire[10:], expected)
                    self.assertEqual(source[0], "127.0.0.1")
                    port = source[1]
                    self.assertGreater(port, 0)
                finally:
                    probe.cancel()
                    drained = await asyncio.gather(probe, return_exceptions=True)
                self.assertIsInstance(drained[0], asyncio.CancelledError)

            async def wait_for_probe_release():
                while (await first.status())["active_leases"]:
                    await asyncio.sleep(0)

            await asyncio.wait_for(wait_for_probe_release(), 5)
            second = BACnetNode.bip(**bip_kwargs(port=port, device_instance=2002))
            # Rust-side single-bind assertion: the first node holds the
            # one UDP bind, so a second bind on the same port must fail
            # (BacnetError via the transport mapping, never silent sharing).
            with self.assertRaises(BacnetError):
                await asyncio.wait_for(second.start(), 10)
        finally:
            try:
                if second is not None:
                    await asyncio.wait_for(second.close(), 5)
            finally:
                self.assertIsNone(await asyncio.wait_for(first.__aexit__(None, None, None), 5))
                self.assertIsNone(await first.close())

    async def test_identity_agreement_iam_device(self):
        first = BACnetNode.bip(
            **bip_kwargs(port=0, device_instance=3001, vendor_id=77)
        )
        first.server.add_analog_input(instance=1, name="A", present_value=1.0)
        second = BACnetNode.bip(
            **bip_kwargs(
                port=0,
                device_instance=3002,
                device_name="Identity B",
                vendor_id=78,
            )
        )
        second.server.add_analog_input(instance=7, name="B-Point", units=62, present_value=42.0)
        async with first:
            async with second:
                addr_b = await second.local_address()
                client = first.client
                device_b = ObjectIdentifier(ObjectType.DEVICE, 3002)
                name = await asyncio.wait_for(
                    client.read_property(
                        addr_b, device_b, PropertyIdentifier.OBJECT_NAME
                    ),
                    10,
                )
                vendor = await asyncio.wait_for(
                    client.read_property(
                        addr_b,
                        device_b,
                        PropertyIdentifier.VENDOR_IDENTIFIER,
                    ),
                    10,
                )
                self.assertEqual(name.value, "Identity B")
                self.assertEqual(vendor.value, 78)
                point = ObjectIdentifier(ObjectType.ANALOG_INPUT, 7)
                present = await asyncio.wait_for(
                    client.read_property(
                        addr_b,
                        point,
                        PropertyIdentifier.PRESENT_VALUE,
                    ),
                    10,
                )
                self.assertEqual(present.value, 42.0)
                # I-Am broadcast path is consistent with the identity (no send error).
                await asyncio.wait_for(second.broadcast_i_am(), 10)

    async def test_concurrent_client_server_use(self):
        first = BACnetNode.bip(**bip_kwargs(port=0, device_instance=4001))
        first.server.add_analog_input(instance=1, name="A", present_value=5.0)
        second = BACnetNode.bip(**bip_kwargs(port=0, device_instance=4002))
        second.server.add_analog_input(instance=1, name="B", present_value=6.0)
        async with first:
            async with second:
                addr_a = await first.local_address()
                addr_b = await second.local_address()
                self.assertIsNone(await first.broadcast_i_am())
                first_client = first.client
                second_client = second.client
                first_server = first.server
                oid = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)

                async def read_a_to_b():
                    return await first_client.read_property(
                        addr_b, oid, PropertyIdentifier.PRESENT_VALUE
                    )

                async def read_b_to_a():
                    return await second_client.read_property(
                        addr_a, oid, PropertyIdentifier.PRESENT_VALUE
                    )

                async def read_own():
                    # The node's server reads its own objects beside
                    # the two network reads (#2617).
                    for _ in range(10):
                        value = await first_server.read_property(
                            oid, PropertyIdentifier.PRESENT_VALUE
                        )
                        self.assertEqual(value.value, 5.0)
                        await asyncio.sleep(0.01)
                    return True

                a_val, b_val, own = await asyncio.gather(
                    asyncio.wait_for(asyncio.ensure_future(read_a_to_b()), 10),
                    asyncio.wait_for(asyncio.ensure_future(read_b_to_a()), 10),
                    read_own(),
                )
                self.assertEqual(a_val.value, 6.0)
                self.assertEqual(b_val.value, 5.0)
                self.assertTrue(own)

    async def test_owner_close_with_live_handles_fails_closed(self):
        first = BACnetNode.bip(**bip_kwargs(port=0, device_instance=5001))
        first.server.add_analog_input(instance=1, name="A", present_value=1.0)
        second = BACnetNode.bip(**bip_kwargs(port=0, device_instance=5002))
        second.server.add_analog_input(instance=1, name="B", present_value=2.0)
        await asyncio.wait_for(first.start(), 10)
        await asyncio.wait_for(second.start(), 10)
        try:
            addr_b = await second.local_address()
            live_client = first.client
            self.assertIsInstance(live_client, BACnetClient)
            live_server = first.server
            self.assertIsInstance(live_server, BACnetServer)
            oid = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
            self.assertEqual(
                (await live_server.read_property(oid, PropertyIdentifier.PRESENT_VALUE)).value,
                1.0,
            )
            await asyncio.wait_for(first.close(), 5)
            # The close stopped the client on its link first (#2617).
            with self.assertRaisesRegex(RuntimeError, "the node is not running"):
                await asyncio.wait_for(
                    live_client.read_property(
                        addr_b, oid, PropertyIdentifier.PRESENT_VALUE
                    ),
                    10,
                )
            # The close stopped the server too: its calls raise at once.
            with self.assertRaisesRegex(RuntimeError, "the node is not running"):
                await asyncio.wait_for(
                    live_server.read_property(oid, PropertyIdentifier.PRESENT_VALUE), 5
                )
            # They are the same two objects for the node's life.
            self.assertIs(first.client, live_client)
            self.assertIs(first.server, live_server)
        finally:
            await asyncio.wait_for(first.close(), 5)
            await asyncio.wait_for(second.close(), 5)

    async def test_in_flight_cancellation_leaves_node_usable(self):
        first = BACnetNode.bip(
            **bip_kwargs(port=0, device_instance=6001, apdu_timeout_ms=5000)
        )
        first.server.add_analog_input(instance=1, name="A", present_value=1.0)
        second = BACnetNode.bip(**bip_kwargs(port=0, device_instance=6002))
        second.server.add_analog_input(instance=1, name="B", present_value=2.0)
        async with first:
            async with second:
                addr_b = await second.local_address()
                client = first.client
                oid = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
                # A port this test holds, so the read reaches no one. A port
                # number written here could be another test module's socket.
                silent = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                self.addCleanup(silent.close)
                silent.bind(("127.0.0.1", 0))
                blackhole = f"127.0.0.1:{silent.getsockname()[1]}"

                async def blackhole_read():
                    return await client.read_property(
                        blackhole, oid, PropertyIdentifier.PRESENT_VALUE
                    )

                pending = asyncio.ensure_future(blackhole_read())
                await asyncio.sleep(0.2)
                pending.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await pending
                # Lease released via RAII; the node is still usable.
                value = await asyncio.wait_for(
                    client.read_property(
                        addr_b, oid, PropertyIdentifier.PRESENT_VALUE
                    ),
                    10,
                )
                self.assertEqual(value.value, 2.0)

    async def test_error_propagation_protocol_attributes(self):
        first = BACnetNode.bip(**bip_kwargs(port=0, device_instance=7001))
        first.server.add_analog_input(instance=1, name="A", present_value=1.0)
        second = BACnetNode.bip(**bip_kwargs(port=0, device_instance=7002))
        second.server.add_analog_input(instance=1, name="B", present_value=2.0)
        async with first:
            async with second:
                addr_b = await second.local_address()
                client = first.client
                missing = ObjectIdentifier(ObjectType.ANALOG_INPUT, 999)
                with self.assertRaises(BacnetProtocolError) as ctx:
                    await asyncio.wait_for(
                        client.read_property(
                            addr_b,
                            missing,
                            PropertyIdentifier.PRESENT_VALUE,
                        ),
                        10,
                    )
                # Structured attributes survive the boundary (no string parsing).
                self.assertIsInstance(ctx.exception.error_class, int)
                self.assertIsInstance(ctx.exception.error_code, int)


class FailedStartPreservationTests(unittest.IsolatedAsyncioTestCase):
    """RUN-1: failed/cancelled starts restore pending for retry.

    DATA-1: duplicate object names fail with ValueError (server parity),
    never BacnetProtocolError.
    """

    async def test_bind_conflict_preserves_pending_and_retry_serves(self):
        holder = BACnetNode.bip(**bip_kwargs(port=0, device_instance=9101))
        await asyncio.wait_for(holder.start(), 10)
        port = address_port(await holder.local_address())
        try:
            endpoint = BACnetNode.bip(**bip_kwargs(port=port, device_instance=9102))
            endpoint.server.add_analog_output(
                instance=1, name="Retry", units=62, present_value=7.5
            )
            endpoint.server.add_analog_input(
                instance=1, name="Retry input", units=62, present_value=6.5
            )
            pending = getattr(endpoint.server, "_pending_registration_count")
            self.assertEqual(pending(), 2)
            with self.assertRaises(BacnetError):
                await asyncio.wait_for(endpoint.start(), 10)
            # Failed start drops nothing: retry after the fix serves the objects.
            self.assertEqual(pending(), 2)
            await asyncio.wait_for(holder.close(), 5)
            await asyncio.wait_for(endpoint.start(), 10)
            try:
                self.assertEqual(pending(), 0)
                reader = BACnetNode.bip(
                    **bip_kwargs(port=0, device_instance=9103)
                )
                await asyncio.wait_for(reader.start(), 10)
                try:
                    rc = reader.client
                    for object_type, expected in (
                        (ObjectType.ANALOG_OUTPUT, 7.5),
                        (ObjectType.ANALOG_INPUT, 6.5),
                    ):
                        value = await asyncio.wait_for(
                            rc.read_property(
                                f"127.0.0.1:{port}",
                                ObjectIdentifier(object_type, 1),
                                PropertyIdentifier.PRESENT_VALUE,
                            ),
                            10,
                        )
                        self.assertEqual(value.value, expected)
                finally:
                    await asyncio.wait_for(reader.close(), 5)
            finally:
                await asyncio.wait_for(endpoint.close(), 5)
        finally:
            await asyncio.wait_for(holder.close(), 5)

    async def test_duplicate_name_raises_value_error_and_preserves_pending(self):
        endpoint = BACnetNode.bip(**bip_kwargs(port=0, device_instance=9201))
        endpoint.server.add_analog_input(instance=1, name="Dupe", present_value=1.0)
        with self.assertRaisesRegex(ValueError, "duplicate object name"):
            endpoint.server.add_analog_value(instance=2, name="Dupe")
        pending = getattr(endpoint.server, "_pending_registration_count")
        self.assertEqual(pending(), 1)
        await asyncio.wait_for(endpoint.start(), 10)
        self.assertEqual(pending(), 0)
        await asyncio.wait_for(endpoint.close(), 5)

    async def test_cancelled_start_preserves_pending_and_retry_works(self):
        # The bridge may park a cancelled future instead of dropping it
        # promptly, so a lone cancel is timing-dependent. Anchor the cancel
        # on a held port: the start fails at the pre-drain bind pre-check
        # (or the cancel lands first) — either outcome must preserve pending
        # without depending on future-drop timing.
        holder = BACnetNode.bip(**bip_kwargs(port=0, device_instance=9300))
        await asyncio.wait_for(holder.start(), 10)
        port = address_port(await holder.local_address())
        try:
            endpoint = BACnetNode.bip(**bip_kwargs(port=port, device_instance=9301))
            endpoint.server.add_analog_input(
                instance=1, name="Cancel", units=62, present_value=3.25
            )
            pending = getattr(endpoint.server, "_pending_registration_count")
            self.assertEqual(pending(), 1)
            # Cancel immediately: either the cancel lands first (parked
            # future, never drained) or the bind pre-check fails first —
            # both must preserve pending.
            task = asyncio.ensure_future(endpoint.start())
            task.cancel()
            try:
                await asyncio.wait_for(task, 10)
                self.fail("held-port start must fail or cancel")
            except (asyncio.CancelledError, BacnetError):
                pass
            # Cancellation alone is not a cleanup barrier for admitted work.
            await asyncio.wait_for(endpoint.close(), 5)
            self.assertEqual(pending(), 1)
            await asyncio.wait_for(holder.close(), 5)
            await asyncio.wait_for(endpoint.start(), 10)
            try:
                self.assertEqual(pending(), 0)
                reader = BACnetNode.bip(
                    **bip_kwargs(port=0, device_instance=9302)
                )
                await asyncio.wait_for(reader.start(), 10)
                try:
                    rc = reader.client
                    oid = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
                    value = await asyncio.wait_for(
                        rc.read_property(
                            f"127.0.0.1:{port}",
                            oid,
                            PropertyIdentifier.PRESENT_VALUE,
                        ),
                        10,
                    )
                    self.assertEqual(value.value, 3.25)
                finally:
                    await asyncio.wait_for(reader.close(), 5)
            finally:
                await asyncio.wait_for(endpoint.close(), 5)
        finally:
            await asyncio.wait_for(holder.close(), 5)


class MstpStartupTests(unittest.IsolatedAsyncioTestCase):
    async def test_nonexistent_serial_fails_as_setup_not_protocol(self):
        # In a directory that isn't there, on every platform.
        path = str(
            Path(tempfile.gettempdir()) / "rusty-bacnet-nonexistent" / "serial"
        )
        endpoint = BACnetNode.mstp(device_instance=8001, serial_port=path, mac=3)
        # A serial port that fails to open is a transport error (#1833):
        # BacnetTransportError, an OSError naming the port, not a protocol
        # failure. Pending preserved.
        endpoint.server.add_analog_input(instance=1, name="Pending serial")
        startup = endpoint.start()
        self.assertTrue(asyncio.isfuture(startup))
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(startup, 10)
        self.assertEqual(caught.exception.errno, errno.ENOENT)
        self.assertTrue(
            caught.exception.strerror.startswith(f"Serial open failed for {path}: "),
            caught.exception.strerror,
        )
        self.assertEqual(endpoint.server._pending_registration_count(), 1)
        self.assertIsNone(await asyncio.wait_for(endpoint.close(), 5))


HUB_UUID = bytes.fromhex("9a21f1641a15454d9ed7e3a2710d7001")
SC_A_UUID = bytes.fromhex("8e62ac46d7084226913776a32b619315")
SC_B_UUID = bytes.fromhex("7c31d9e2b4f84a2d9c1e5f6a7b8c9d0e")
HUB_VMAC = b"\x02\x00\x00\x00\x00\x01"
SC_A_VMAC = b"\x02\x00\x00\x00\x00\x0a"
SC_B_VMAC = b"\x02\x00\x00\x00\x00\x0b"


def vmac_hex(vmac: bytes) -> str:
    return ":".join(f"{b:02x}" for b in vmac)


class ScNodeHubTests(unittest.IsolatedAsyncioTestCase):
    """One SC hub connection per node handles both roles (real TLS hub)."""

    @classmethod
    def setUpClass(cls):
        require_openssl()
        cls.temp = tempfile.TemporaryDirectory(prefix="bacnet-endpoint-sc-")
        cls.addClassCleanup(cls.temp.cleanup)
        cls.root = Path(cls.temp.name)
        site_authority().provide(cls.root, "hub", "a", "b")

    def path(self, name: str) -> str:
        return str(self.root / name)

    def make_endpoint(self, vmac: bytes, uuid: bytes, instance: int, **overrides: Any):
        args = {
            "device_instance": instance,
            "hub": self.hub_url,
            "vmac": vmac,
            "ca_cert": self.path("site.pem"),
            "client_cert": self.path(overrides.pop("cert", "a.pem")),
            "client_key": self.path(overrides.pop("key", "a.key")),
            "device_uuid": uuid,
        }
        args.update(overrides)
        return BACnetNode.sc(**args)

    async def test_tls_setup_error_is_awaited_and_preserves_pending(self):
        self.hub_url = "wss://127.0.0.1:9"
        endpoint = self.make_endpoint(SC_A_VMAC, SC_A_UUID, 9050, cert="missing.pem")
        endpoint.server.add_analog_input(instance=1, name="Pending TLS")
        startup = endpoint.start()
        self.assertTrue(asyncio.isfuture(startup))
        with self.assertRaisesRegex(RuntimeError, "TLS config error"):
            await startup
        self.assertEqual(endpoint.server._pending_registration_count(), 1)
        self.assertIsNone(await endpoint.close())

    async def test_close_joins_start_waiting_for_tls(self):
        await self.held_tls_start(cancel_waiter=False)

    async def test_cancelled_tls_start_then_close_restores_registrations(self):
        await self.held_tls_start(cancel_waiter=True)

    async def held_tls_start(self, cancel_waiter):
        """Hold the real TLS handshake after TCP admission, then overlap close."""
        from urllib.parse import urlsplit

        hub = ScHub(
            listen="127.0.0.1:0", cert=self.path("hub.pem"),
            key=self.path("hub.key"), vmac=HUB_VMAC,
            ca_cert=self.path("site.pem"), device_uuid=HUB_UUID,
        )
        await asyncio.wait_for(hub.start(), 10)
        target = urlsplit(await hub.url())
        admitted, release = asyncio.Event(), asyncio.Event()
        connections = set()

        async def proxy(reader, writer):
            connections.add(asyncio.current_task())
            upstream = None
            try:
                admitted.set()
                await release.wait()
                other, upstream = await asyncio.open_connection(target.hostname, target.port)

                async def copy(source, destination):
                    while data := await source.read(65536):
                        destination.write(data)
                        await destination.drain()
                    destination.close()

                await asyncio.gather(copy(reader, upstream), copy(other, writer))
            finally:
                writer.close()
                if upstream is not None:
                    upstream.close()
                connections.discard(asyncio.current_task())

        server = await asyncio.start_server(proxy, "127.0.0.1", 0)
        self.hub_url = f"wss://127.0.0.1:{server.sockets[0].getsockname()[1]}"
        endpoint = self.make_endpoint(SC_A_VMAC, SC_A_UUID, 9051)
        endpoint.server.add_analog_input(instance=1, name="Held TLS")
        starting = asyncio.ensure_future(endpoint.start())
        closing = None
        try:
            await asyncio.wait_for(admitted.wait(), 5)
            with self.assertRaisesRegex(RuntimeError, r"start\(\) is in progress"):
                endpoint.server.add_analog_input(instance=2, name="Too late")
            if cancel_waiter:
                starting.cancel()
            closing = asyncio.ensure_future(endpoint.close())
            # Close cancels and joins preparation, without waiting for a peer
            # to finish TLS. It cannot retract a later session-start completion.
            self.assertIsNone(await asyncio.wait_for(closing, 5))
            if cancel_waiter:
                with self.assertRaises(asyncio.CancelledError):
                    await starting
            else:
                with self.assertRaisesRegex(RuntimeError, "startup cancelled by close"):
                    await asyncio.wait_for(starting, 5)
            self.assertEqual(endpoint.server._pending_registration_count(), 1)
            with self.assertRaisesRegex(RuntimeError, "not started"):
                await endpoint.status()
        finally:
            release.set()
            await asyncio.gather(starting, *([closing] if closing else []), return_exceptions=True)
            await endpoint.close()
            server.close()
            await server.wait_closed()
            for task in list(connections):
                task.cancel()
            await asyncio.gather(*connections, return_exceptions=True)
            await hub.stop()

    async def test_sc_nodes_exchange_both_directions(self):
        hub = ScHub(
            listen="127.0.0.1:0",
            cert=self.path("hub.pem"),
            key=self.path("hub.key"),
            vmac=HUB_VMAC,
            ca_cert=self.path("site.pem"),
            device_uuid=HUB_UUID,
        )
        await asyncio.wait_for(hub.start(), 10)
        try:
            self.hub_url = await hub.url()
            first = self.make_endpoint(
                SC_A_VMAC, SC_A_UUID, 9001, cert="a.pem", key="a.key"
            )
            first.server.add_analog_input(instance=1, name="SC-A", present_value=11.0)
            second = self.make_endpoint(
                SC_B_VMAC, SC_B_UUID, 9002, cert="b.pem", key="b.key"
            )
            second.server.add_analog_input(instance=1, name="SC-B", present_value=22.0)

            async def start():
                await first.start()

            # The second of two overlapping starts is refused.
            results = await asyncio.gather(start(), start(), return_exceptions=True)
            self.assertEqual(sum(result is None for result in results), 1, results)
            self.assertEqual(sum(isinstance(result, BacnetError) for result in results), 1, results)
            self.assertIs(await first.__aenter__(), first)
            await asyncio.wait_for(second.start(), 15)
            try:
                self.assertIsNone(await first.broadcast_i_am())
                first_client = first.client
                second_client = second.client
                oid = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
                a_reads_b, b_reads_a = await asyncio.gather(
                    asyncio.wait_for(
                        first_client.read_property(
                            vmac_hex(SC_B_VMAC), oid, PropertyIdentifier.PRESENT_VALUE
                        ),
                        15,
                    ),
                    asyncio.wait_for(
                        second_client.read_property(
                            vmac_hex(SC_A_VMAC), oid, PropertyIdentifier.PRESENT_VALUE
                        ),
                        15,
                    ),
                )
                self.assertEqual(a_reads_b.value, 22.0)
                self.assertEqual(b_reads_a.value, 11.0)
                # Single-UUID identity: DEVICE_UUID readback equals the one
                # durable UUID (no split transport/identity values).
                device_b = ObjectIdentifier(ObjectType.DEVICE, 9002)
                uuid_value = await asyncio.wait_for(
                    first_client.read_property(
                        vmac_hex(SC_B_VMAC),
                        device_b,
                        PropertyIdentifier.DEVICE_UUID,
                    ),
                    15,
                )
                self.assertEqual(uuid_value.tag, "octet_string")
                self.assertEqual(bytes(uuid_value.value), SC_B_UUID)
                # The node's client is a BACnetClient on the hub link
                # (#2617): its SC calls read that link, and the B/IP ones
                # refuse plainly.
                self.assertIsInstance(first_client, BACnetClient)
                status = await first_client.connection_status()
                self.assertEqual(status.state, (await first.client.connection_status()).state)
                with self.assertRaises(BacnetError):
                    await first_client.read_bdt("127.0.0.1:47808")
                self.assertIn("client_seat_apdus", await first.status())
            finally:
                self.assertIsNone(await asyncio.wait_for(first.__aexit__(None, None, None), 5))
                self.assertIsNone(await first.close())
                await asyncio.wait_for(second.close(), 5)
        finally:
            await asyncio.wait_for(hub.stop(), 5)

    async def test_sc_node_applies_its_read_work_limit(self):
        """The SC constructor passes rpm_max_result_elements to its session (#1250)."""
        hub = ScHub(
            listen="127.0.0.1:0",
            cert=self.path("hub.pem"),
            key=self.path("hub.key"),
            vmac=HUB_VMAC,
            ca_cert=self.path("site.pem"),
            device_uuid=HUB_UUID,
        )
        await asyncio.wait_for(hub.start(), 10)
        try:
            self.hub_url = await hub.url()
            server = self.make_endpoint(
                SC_A_VMAC, SC_A_UUID, 9011, cert="a.pem", key="a.key", rpm_max_result_elements=2
            )
            server.server.add_analog_input(instance=1, name="SC-AI")
            ai = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
            pv = PropertyIdentifier.PRESENT_VALUE
            # Three rows, then two, against a limit of two.
            server.server.add_group(1, "Three", [(ai, [(pv, None), (PropertyIdentifier.OBJECT_NAME, None)])])
            server.server.add_group(2, "Two", [(ai, [(pv, None)])])
            reader = self.make_endpoint(
                SC_B_VMAC, SC_B_UUID, 9012, cert="b.pem", key="b.key"
            )
            await asyncio.wait_for(server.start(), 15)
            await asyncio.wait_for(reader.start(), 15)
            try:
                client = reader.client
                with self.assertRaises(BacnetAbortError) as aborted:
                    await asyncio.wait_for(
                        client.read_property(
                            vmac_hex(SC_A_VMAC), ObjectIdentifier(ObjectType.GROUP, 1), pv
                        ),
                        15,
                    )
                self.assertEqual(aborted.exception.reason, 9)  # OUT_OF_RESOURCES
                await asyncio.wait_for(
                    client.read_property(
                        vmac_hex(SC_A_VMAC), ObjectIdentifier(ObjectType.GROUP, 2), pv
                    ),
                    15,
                )
            finally:
                await asyncio.wait_for(reader.close(), 5)
                await asyncio.wait_for(server.close(), 5)
        finally:
            await asyncio.wait_for(hub.stop(), 5)


if __name__ == "__main__":
    unittest.main()

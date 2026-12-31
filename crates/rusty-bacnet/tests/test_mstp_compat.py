"""Artifact tests for MS/TP on ``BACnetClient`` and ``BACnetServer``."""

from __future__ import annotations

import ast
import asyncio
import errno
import os
import re
import sys
import tempfile
import unittest
import uuid
from pathlib import Path
from typing import Any

import rusty_bacnet
from rusty_bacnet import (
    BACnetClient,
    BACnetServer,
    BacnetTransportError,
    ObjectIdentifier,
    ObjectType,
    PropertyIdentifier,
)


SUPPORTED_BAUD_RATES = (9_600, 19_200, 38_400, 57_600, 76_800, 115_200)
SUPPORTED_BAUD_ERROR = (
    "baud must be one of 9600, 19200, 38400, 57600, 76800, or 115200"
)


def nonexistent_serial_path() -> str:
    return str(
        Path(tempfile.gettempdir())
        / f"rusty-bacnet-missing-{uuid.uuid4()}"
        / "serial"
    )


def assert_serial_open_failed(
    test: unittest.TestCase, error: BaseException, path: str
) -> None:
    """A serial port that fails to open is a transport error (#1833): an
    OSError whose errno is the failure's kind and whose message names the
    port, then the operating system's reason."""
    test.assertIsInstance(error, OSError)
    test.assertEqual(error.errno, errno.ENOENT)
    test.assertTrue(
        error.strerror.startswith(f"Serial open failed for {path}: "), error.strerror
    )


def make_server(path: str, **overrides: Any) -> BACnetServer:
    config: dict[str, Any] = {
        "device_instance": 123001,
        "serial_port": path,
        "baud": 38_400,
        "mac": 1,
        "max_master": 127,
        "max_info_frames": 1,
    }
    config.update(overrides)
    return BACnetServer.mstp(**config)


def make_client(path: str, **overrides: Any) -> BACnetClient:
    config: dict[str, Any] = {
        "serial_port": path,
        "baud": 38_400,
        "mac": 1,
        "max_master": 127,
        "max_info_frames": 1,
    }
    config.update(overrides)
    return BACnetClient.mstp(**config)


class ConstructionTests(unittest.TestCase):
    def test_mstp_construction_does_not_open_serial(self) -> None:
        path = nonexistent_serial_path()
        self.assertIsInstance(make_client(path), BACnetClient)
        self.assertIsInstance(make_server(path), BACnetServer)

    def test_list_serial_ports_returns_port_names(self) -> None:
        # The runners have no serial hardware, so the list may be empty; the
        # call still goes through the OS's port listing (IOKit on macOS).
        ports = rusty_bacnet.list_serial_ports()
        self.assertIsInstance(ports, list)
        for name in ports:
            self.assertIsInstance(name, str)
            self.assertTrue(name)
            if sys.platform != "win32":
                self.assertTrue(name.startswith("/dev/"), name)
        stub = ast.parse(Path(rusty_bacnet.__file__).with_suffix(".pyi").read_text(encoding="utf-8"))
        function = next(
            node for node in stub.body
            if isinstance(node, ast.FunctionDef) and node.name == "list_serial_ports"
        )
        self.assertEqual(function.args.args, [])
        self.assertEqual(ast.unparse(function.returns), "list[str]")


class MstpRuntimeTests(unittest.IsolatedAsyncioTestCase):
    async def test_supported_baud_rates_reach_serial_open_for_client_and_server(
        self,
    ) -> None:
        path = nonexistent_serial_path()
        for baud in SUPPORTED_BAUD_RATES:
            client = make_client(path, baud=baud)
            with self.subTest(kind="client", baud=baud), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await client.__aenter__()
            assert_serial_open_failed(self, caught.exception, path)

            server = make_server(path, baud=baud)
            with self.subTest(kind="server", baud=baud), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await server.start()
            assert_serial_open_failed(self, caught.exception, path)

    async def test_extended_frames_reach_serial_open_for_client_and_server(
        self,
    ) -> None:
        # Extended frames (#1611) need nothing the standard ones don't
        # before the port opens, at the slowest and fastest rates alike.
        path = nonexistent_serial_path()
        for baud in (9_600, 115_200):
            client = make_client(path, baud=baud, extended_frames=True)
            with self.subTest(kind="client", baud=baud), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await client.__aenter__()
            assert_serial_open_failed(self, caught.exception, path)

            server = make_server(path, baud=baud, extended_frames=True)
            with self.subTest(kind="server", baud=baud), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await server.start()
            assert_serial_open_failed(self, caught.exception, path)

    async def test_echo_options_reach_serial_open_for_client_and_server(
        self,
    ) -> None:
        # An echoing adapter (#1653), with the default grace or one given,
        # needs nothing more before the port opens.
        path = nonexistent_serial_path()
        for grace in (None, 1, 60):
            options = {"echo": True, "echo_grace_ms": grace}
            client = make_client(path, **options)
            with self.subTest(kind="client", grace=grace), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await client.__aenter__()
            assert_serial_open_failed(self, caught.exception, path)

            server = make_server(path, **options)
            with self.subTest(kind="server", grace=grace), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await server.start()
            assert_serial_open_failed(self, caught.exception, path)

    def assert_refused(self, cases: list[tuple[dict[str, Any], str]]) -> None:
        """Each class refuses each setting when it is made: no port opens."""
        path = nonexistent_serial_path()
        for overrides, message in cases:
            for make in (make_client, make_server):
                with self.subTest(make=make.__name__, **overrides), \
                        self.assertRaisesRegex(ValueError, message):
                    make(path, **overrides)

    def test_an_invalid_echo_grace_is_refused_at_construction(self) -> None:
        self.assert_refused([
            ({"echo": True, "echo_grace_ms": 0}, "^echo_grace_ms must be at least 1$"),
            ({"echo_grace_ms": 40}, "^echo_grace_ms needs echo=True$"),
            ({"echo": False, "echo_grace_ms": 0}, "^echo_grace_ms needs echo=True$"),
        ])

    async def test_timing_options_reach_serial_open_for_client_and_server(
        self,
    ) -> None:
        # The pad and the two timeouts (#1654, #1655) at the ends of their
        # ranges need nothing more before the port opens.
        path = nonexistent_serial_path()
        for options in (
            {"transmit_latency_pad_ms": 0, "usage_timeout_ms": 20, "reply_timeout_ms": 255},
            {"transmit_latency_pad_ms": 15, "usage_timeout_ms": 35, "reply_timeout_ms": 300},
        ):
            client = make_client(path, **options)
            with self.subTest(kind="client", **options), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await client.__aenter__()
            assert_serial_open_failed(self, caught.exception, path)

            server = make_server(path, **options)
            with self.subTest(kind="server", **options), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await server.start()
            assert_serial_open_failed(self, caught.exception, path)

    def test_out_of_range_timing_is_refused_at_construction(self) -> None:
        self.assert_refused([
            ({"transmit_latency_pad_ms": 16}, "transmit_latency_pad"),
            ({"usage_timeout_ms": 19}, "usage_timeout"),
            ({"usage_timeout_ms": 36}, "usage_timeout"),
            ({"reply_timeout_ms": 254}, "reply_timeout"),
            ({"reply_timeout_ms": 301}, "reply_timeout"),
        ])

    def test_negative_timing_is_refused_at_construction(self) -> None:
        path = nonexistent_serial_path()
        for keyword in (
            "transmit_latency_pad_ms",
            "usage_timeout_ms",
            "reply_timeout_ms",
        ):
            with self.subTest(keyword=keyword):
                with self.assertRaises(OverflowError):
                    make_client(path, **{keyword: -1})
                with self.assertRaises(OverflowError):
                    make_server(path, **{keyword: -1})

    def test_negative_echo_grace_is_refused_at_construction(self) -> None:
        path = nonexistent_serial_path()
        with self.assertRaises(OverflowError):
            make_client(path, echo=True, echo_grace_ms=-1)
        with self.assertRaises(OverflowError):
            make_server(path, echo=True, echo_grace_ms=-1)

    def test_an_unsupported_baud_rate_is_refused_at_construction(self) -> None:
        self.assert_refused([({"baud": baud}, f"^{re.escape(SUPPORTED_BAUD_ERROR)}$")
                             for baud in (0, 12_345)])

    async def test_peer_boundaries_in_both_syntaxes_and_legacy_addresses(self) -> None:
        client = BACnetClient.bip()
        oid = ObjectIdentifier(ObjectType.DEVICE, 1)
        for mac in (0, 127, 128, 254):
            for address in (str(mac), f"mstp:{mac}"):
                with self.subTest(address=address), self.assertRaisesRegex(
                    RuntimeError, "client not started"
                ):
                    await client.read_property(
                        address, oid, PropertyIdentifier.OBJECT_NAME
                    )
        for address in (
            "192.168.1.100:47808",
            "00:04:d2",
            "01:02:03:04:05:06",
        ):
            with self.subTest(address=address), self.assertRaisesRegex(
                RuntimeError, "client not started"
            ):
                await client.read_property(address, oid, PropertyIdentifier.OBJECT_NAME)

    async def test_invalid_mstp_peers_have_explicit_value_errors(self) -> None:
        client = BACnetClient.bip()
        oid = ObjectIdentifier(ObjectType.DEVICE, 1)
        cases = {
            "255": "MS/TP peer address 255 is broadcast, not a unicast peer",
            "mstp:255": "MS/TP peer address 255 is broadcast, not a unicast peer",
            "256": "MS/TP peer address must be in 0..=254",
            "mstp:256": "MS/TP peer address must be in 0..=254",
            "-1": "MS/TP peer address must be in 0..=254",
            "mstp:-1": "MS/TP peer address must be in 0..=254",
            "mstp:": "MS/TP peer address must be a decimal integer in 0..=254",
            "mstp:not-a-number": (
                "MS/TP peer address must be a decimal integer in 0..=254"
            ),
        }
        for address, message in cases.items():
            with self.subTest(address=address), self.assertRaisesRegex(
                ValueError, f"^{re.escape(message)}$"
            ):
                await client.read_property(address, oid, PropertyIdentifier.OBJECT_NAME)

    def test_a_station_out_of_range_is_refused_at_construction(self) -> None:
        self.assert_refused([
            ({"max_info_frames": 0}, r"^max_info_frames must be in 1\.\.=255$"),
            ({"mac": 128}, r"^mac must be in 0\.\.=127$"),
            ({"max_master": 128}, r"^max_master must be in 0\.\.=127$"),
            ({"mac": 4, "max_master": 3}, "^mac must be <= max_master$"),
        ])

    # Linux alone: a port's baud rate can't be set on macOS's
    # pseudo-terminals, and Windows has none.
    @unittest.skipUnless(sys.platform == "linux", "needs a Linux pseudo-terminal")
    async def test_a_server_starts_and_stops_on_a_port_that_opens(self) -> None:
        """It opened the port outside the runtime its reads need, and
        panicked there (#2930). The ports above don't exist, so they never
        came that far."""
        line, port = os.openpty()
        self.addCleanup(os.close, line)
        self.addCleanup(os.close, port)
        server = make_server(os.ttyname(port))
        await asyncio.wait_for(server.start(), 10)
        await asyncio.wait_for(server.stop(), 10)

    async def test_serial_open_failure_keeps_server_retryable(self) -> None:
        path = nonexistent_serial_path()
        server = make_server(path)
        pending_count = getattr(server, "_pending_registration_count")
        server.add_binary_value(77, "Pending registration")
        self.assertEqual(pending_count(), 1)

        for attempt in range(2):
            with self.subTest(attempt=attempt), self.assertRaises(
                BacnetTransportError
            ) as caught:
                await server.start()
            assert_serial_open_failed(self, caught.exception, path)
            self.assertEqual(caught.exception.strerror.count("Serial open failed"), 1)
            self.assertEqual(pending_count(), 1)

        # A failed open must also leave the registration phase usable.
        server.add_binary_input(78, "Registered after retry")
        self.assertEqual(pending_count(), 2)


if __name__ == "__main__":
    unittest.main()

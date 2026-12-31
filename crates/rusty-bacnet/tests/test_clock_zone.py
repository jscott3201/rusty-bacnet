"""BACnetServer.set_clock_zone (#2395).

A host changes the Device clock's zone while the server runs. The Device's
UTC_Offset and Daylight_Savings_Status read the new pair, Local_Date and
Local_Time move by the difference, and a clock a UTCTimeSynchronization set
keeps the instant it was given. An offset the clock doesn't take is refused
when the method is called, and changes nothing. The constructor's
utc_offset_minutes and daylight_savings keywords give the zone every start
begins in. Its clock_zone_writable keyword lets a peer write both properties
(off by default), which moves the clock the same way.
"""

from __future__ import annotations

import ast
import asyncio
import datetime
import importlib.util
import inspect
import socket
import unittest
from pathlib import Path

from rusty_bacnet import (
    BACnetClient,
    BacnetProtocolError,
    BACnetServer,
    ErrorCode,
    ObjectIdentifier,
    ObjectType,
    PropertyIdentifier,
    PropertyValue,
)

DEVICE = 2395
UTC_TIME_SYNCHRONIZATION = 9
UTC = datetime.timezone.utc
P = PropertyIdentifier


def utc_sync_frame(when: datetime.datetime) -> bytes:
    """An unconfirmed UTCTimeSynchronization carrying `when` as Date, Time."""
    date = bytes([0xA4, when.year - 1900, when.month, when.day, when.isoweekday()])
    time = bytes([0xB4, when.hour, when.minute, when.second, when.microsecond // 10_000])
    npdu = b"\x01\x00" + bytes([0x10, UTC_TIME_SYNCHRONIZATION]) + date + time
    return b"\x81\x0a" + (len(npdu) + 4).to_bytes(2, "big") + npdu


class ClockZoneTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.server = BACnetServer.bip(DEVICE, interface="127.0.0.1", port=0,
                                       broadcast_address="127.0.0.1")
        self.device = ObjectIdentifier(ObjectType.DEVICE, DEVICE)

    async def start(self) -> None:
        await self.server.start()

        async def stop() -> None:
            await self.server.stop()

        self.addAsyncCleanup(stop)
        self.address = await self.server.local_address()

    async def zone(self) -> tuple[int, bool]:
        """The Device's UTC_Offset and Daylight_Savings_Status."""
        offset = (await self.server.read_property(self.device, P.UTC_OFFSET)).value
        summer = (await self.server.read_property(self.device, P.DAYLIGHT_SAVINGS_STATUS)).value
        return offset, summer

    async def local(self) -> datetime.datetime:
        """The Device's Local_Date and Local_Time, as a naive datetime."""
        date = (await self.server.read_property(self.device, P.LOCAL_DATE)).value
        time = (await self.server.read_property(self.device, P.LOCAL_TIME)).value
        return datetime.datetime(date[0], date[1], date[2], time[0], time[1], time[2],
                                 time[3] * 10_000)

    async def synchronize(self, when: datetime.datetime) -> None:
        """Send a UTCTimeSynchronization and wait until the server ran it."""
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.bind(("127.0.0.1", 0))
        sock.setblocking(False)
        self.addCleanup(sock.close)
        before = (await self.server.request_admission_counters())["unconfirmed_admitted_total"]
        ip, port = self.address.rsplit(":", 1)
        await asyncio.get_running_loop().sock_sendto(sock, utc_sync_frame(when), (ip, int(port)))
        async with asyncio.timeout(3):
            while True:
                counters = await self.server.request_admission_counters()
                if (counters["unconfirmed_admitted_total"] > before
                        and counters["unconfirmed_active"] == 0):
                    return
                await asyncio.sleep(0.01)

    async def test_a_zone_change_moves_local_time_and_keeps_the_sync(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "^server not started$"):
            await self.server.set_clock_zone(300, False)
        await self.start()
        self.assertEqual(await self.zone(), (0, False))
        # Thursday 2024-07-04, 13:15 UTC, a date the system clock isn't near.
        synced = datetime.datetime(2024, 7, 4, 13, 15, tzinfo=UTC)
        await self.synchronize(synced)
        tolerance = datetime.timedelta(seconds=30)
        utc = synced.replace(tzinfo=None)
        self.assertLess(abs(await self.local() - utc), tolerance)

        # Minutes west, daylight saving, and local time's distance from UTC:
        # five hours west; an hour ahead of that in daylight saving; an hour
        # east in daylight saving; 10:45 east, which is Friday there.
        for offset, summer, hours in ((300, False, -5), (300, True, -4), (-60, True, 2),
                                      (-645, False, 10.75)):
            with self.subTest(offset=offset, summer=summer):
                self.assertIsNone(await self.server.set_clock_zone(offset, summer))
                self.assertEqual(await self.zone(), (offset, summer))
                expected = utc + datetime.timedelta(hours=hours)
                self.assertLess(abs(await self.local() - expected), tolerance)
        self.assertEqual((await self.local()).date(), datetime.date(2024, 7, 5))

        # A peer reads the same pair.
        async with BACnetClient.bip(interface="127.0.0.1", port=0) as client:
            offset = await client.read_property(self.address, self.device, P.UTC_OFFSET)
            summer = await client.read_property(self.address, self.device,
                                                P.DAYLIGHT_SAVINGS_STATUS)
            self.assertEqual((offset.value, summer.value), (-645, False))

    async def test_a_server_starts_in_its_constructors_zone(self) -> None:
        # Four hours behind UTC: five hours west, in daylight saving.
        self.server = BACnetServer.bip(DEVICE, interface="127.0.0.1", port=0,
                                       broadcast_address="127.0.0.1",
                                       utc_offset_minutes=300, daylight_savings=True)
        await self.start()
        self.assertEqual(await self.zone(), (300, True))
        tolerance = datetime.timedelta(seconds=30)
        behind = datetime.timedelta(hours=4)
        now = datetime.datetime.now(UTC).replace(tzinfo=None)
        self.assertLess(abs(await self.local() - (now - behind)), tolerance)
        # A change lasts until stop; the next start is in the keywords' zone.
        await self.server.set_clock_zone(0, False)
        self.assertEqual(await self.zone(), (0, False))
        await self.server.stop()
        await self.server.start()
        self.assertEqual(await self.zone(), (300, True))

    async def test_without_the_opt_in_a_peer_cannot_write_the_zone(self) -> None:
        await self.start()
        async with BACnetClient.bip(interface="127.0.0.1", port=0) as client:
            for prop, value in ((P.UTC_OFFSET, PropertyValue.signed(300)),
                                (P.DAYLIGHT_SAVINGS_STATUS, PropertyValue.boolean(True))):
                with self.subTest(prop=prop), self.assertRaises(BacnetProtocolError) as raised:
                    await client.write_property(self.address, self.device, prop, value)
                self.assertEqual(raised.exception.error_code,
                                 ErrorCode.WRITE_ACCESS_DENIED.to_raw())
        self.assertEqual(await self.zone(), (0, False))

    async def test_a_peer_write_moves_the_clock_and_keeps_the_sync(self) -> None:
        self.server = BACnetServer.bip(DEVICE, interface="127.0.0.1", port=0,
                                       broadcast_address="127.0.0.1", clock_zone_writable=True)
        await self.start()
        synced = datetime.datetime(2024, 7, 4, 13, 15, tzinfo=UTC)
        await self.synchronize(synced)
        tolerance = datetime.timedelta(seconds=30)
        async with BACnetClient.bip(interface="127.0.0.1", port=0) as client:
            await client.write_property(self.address, self.device, P.UTC_OFFSET,
                                        PropertyValue.signed(300))
            await client.write_property(self.address, self.device, P.DAYLIGHT_SAVINGS_STATUS,
                                        PropertyValue.boolean(True))
            self.assertEqual(await self.zone(), (300, True))
            # Four hours behind the synchronized UTC: the sync is kept.
            expected = synced.replace(tzinfo=None) - datetime.timedelta(hours=4)
            self.assertLess(abs(await self.local() - expected), tolerance)
            # Off the 15-minute grid: refused, and nothing changes.
            with self.assertRaises(BacnetProtocolError) as raised:
                await client.write_property(self.address, self.device, P.UTC_OFFSET,
                                            PropertyValue.signed(7))
            self.assertEqual(raised.exception.error_code, ErrorCode.VALUE_OUT_OF_RANGE.to_raw())
        self.assertEqual(await self.zone(), (300, True))
        # The written zone lasts until stop; the next start is in the
        # constructor's zone.
        await self.server.stop()
        await self.server.start()
        self.assertEqual(await self.zone(), (0, False))

    def test_the_constructor_checks_its_zone(self) -> None:
        def build(**zone: object) -> BACnetServer:
            return BACnetServer.bip(DEVICE, interface="127.0.0.1", port=0,
                                    broadcast_address="127.0.0.1", **zone)

        for offset in (14, -1, 1441, -1455):
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                build(utc_offset_minutes=offset)
        with self.assertRaises(OverflowError):
            build(utc_offset_minutes=1 << 20)
        with self.assertRaises(TypeError):
            build(daylight_savings="yes")
        with self.assertRaises(TypeError):
            build(clock_zone_writable="yes")
        for name in ("utc_offset_minutes", "daylight_savings", "clock_zone_writable"):
            parameter = inspect.signature(BACnetServer.bip).parameters[name]
            self.assertIs(parameter.kind, inspect.Parameter.KEYWORD_ONLY)
        build(utc_offset_minutes=-1440, daylight_savings=True)

    async def test_a_refused_zone_changes_nothing(self) -> None:
        await self.start()
        await self.server.set_clock_zone(-345, True)
        # Off the 15-minute grid, or more than a day: refused when called.
        for offset in (14, -1, 1441, -1455):
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                self.server.set_clock_zone(offset, False)
        # Past 16 bits the integer doesn't convert.
        with self.assertRaises(OverflowError):
            self.server.set_clock_zone(1 << 20, False)
        with self.assertRaises(TypeError):
            self.server.set_clock_zone("300", False)
        self.assertEqual(await self.zone(), (-345, True))

    def test_installed_stub_shape(self) -> None:
        spec = importlib.util.find_spec("rusty_bacnet")
        assert spec is not None and spec.origin is not None
        origin = Path(spec.origin)
        candidates = [origin.with_suffix(".pyi"), origin.parent / "rusty_bacnet.pyi"]
        stub = next(path for path in candidates if path.exists())
        classes = {node.name: node for node in ast.parse(stub.read_text()).body
                   if isinstance(node, ast.ClassDef)}
        method = next(node for node in classes["BACnetServer"].body
                      if isinstance(node, ast.FunctionDef) and node.name == "set_clock_zone")
        self.assertEqual([arg.arg for arg in method.args.args],
                         ["self", "utc_offset_minutes", "daylight_savings"])
        self.assertEqual([ast.unparse(arg.annotation) for arg in method.args.args[1:]],
                         ["int", "bool"])
        assert method.returns is not None
        self.assertEqual(ast.unparse(method.returns), "Awaitable[None]")
        init = next(node for node in classes["BACnetServer"].body
                    if isinstance(node, ast.FunctionDef) and node.name == "bip")
        keywords = {arg.arg: (ast.unparse(arg.annotation), ast.unparse(default))
                    for arg, default in zip(init.args.kwonlyargs, init.args.kw_defaults)
                    if default is not None}
        self.assertEqual(keywords["utc_offset_minutes"], ("int", "0"))
        self.assertEqual(keywords["daylight_savings"], ("bool", "False"))
        self.assertEqual(keywords["clock_zone_writable"], ("bool", "False"))


if __name__ == "__main__":
    unittest.main()

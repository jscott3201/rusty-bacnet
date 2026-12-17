"""A BACnet/SC port's certificates changed from Python (#2852): the
``Device`` steps against a device that claims protocol revision 24, over
real TLS; each step's faults as their own exceptions; and the application's
own calls on its port.

Each device dials a relay whose address stays while the hub behind it
changes. The site CA issued the device's certificate and the first hub's;
the foreign CA is the one the steps move the device to. Certificates are
compared as PEM label and DER, never as PEM text.
"""
import asyncio
import base64
import hashlib
import logging
import os
import re
import socket
import sys
import threading
import unittest
from urllib.parse import urlsplit

import rusty_bacnet as rb
from openssl_fixture import LEAF_EXTENSIONS, run
from rusty_bacnet import (
    BACnetNode, BACnetServer, ObjectIdentifier, ObjectType, PropertyIdentifier, PropertyValue,
    ScReconnect, Segmentation, inspect_sc_pem,
)
from sc_client_fixture import ClientScFixture, mtls

P = PropertyIdentifier
VMAC = b"\x02\0\0\0\0\x06"
VMAC_TEXT = "02:00:00:00:00:06"
ELSEWHERE = "02:00:00:00:00:07"
PEER = b"\x02\0\0\0\0\x09"
PORT = ObjectIdentifier(ObjectType.NETWORK_PORT, 1)
OPERATIONAL, ISSUER_1, ISSUER_2, REQUEST = (
    ObjectIdentifier(ObjectType.FILE, instance) for instance in range(4194299, 4194303))
PASSWORD = "open sesame"
MOVED = "moved-device.example"
RECONNECT = ScReconnect(initial_delay_ms=1000, max_delay_ms=1000, max_retries=60)
# The lowest level the logging bridge forwards: TRACE.
TRACE = 5
# A B/IP Original-Unicast-NPDU whose NPDU claims version 2, which the
# network layer drops and logs (DEBUG, or WARNING at most once a while).
BAD_VERSION = bytes([0x81, 0x0A, 0x00, 0x06, 0x02, 0x00])
DROPPED = "Dropping an inbound NPDU"

# A device that claims 24 starts only on storage that can make a save
# durable, which the certificate file can't be on Windows yet (#3078).
needs_durable_storage = unittest.skipIf(
    sys.platform == "win32", "a start at 24 is refused on Windows (#3078)")

PEM_BLOCK = re.compile(rb"-----BEGIN ([A-Z0-9 ]+)-----(.*?)-----END \1-----", re.S)


def certificates(octets):
    """Each PEM block in `octets` as its label and DER."""
    return [(label, base64.b64decode(re.sub(rb"\s+", b"", body), validate=True))
            for label, body in PEM_BLOCK.findall(octets)]


def accept(_request):
    return True


class HeldRelay:
    """A TCP relay from a client to a hub, whose client-to-hub direction can
    be held from any thread: what the client sends then waits here until
    `release`."""

    def __init__(self, url):
        self.target = urlsplit(url)
        self.open = threading.Event()
        self.open.set()
        self.tasks = set()
        self.writers = []

    async def start(self):
        self.listener = await asyncio.start_server(self._serve, "127.0.0.1", 0)
        # The address it listens on: "localhost" tries ::1 first, and on
        # Windows a refused ::1 connect can cost about two seconds.
        self.url = f"wss://127.0.0.1:{self.listener.sockets[0].getsockname()[1]}"
        return self

    def hold(self):
        self.open.clear()

    def release(self):
        self.open.set()

    async def close(self):
        self.release()
        self.listener.close()
        for writer in self.writers:
            writer.transport.abort()
        for task in list(self.tasks):
            task.cancel()
        await asyncio.gather(*self.tasks, return_exceptions=True)
        await asyncio.wait_for(self.listener.wait_closed(), 3)

    async def _serve(self, reader, writer):
        self.tasks.add(asyncio.current_task())
        self.writers.append(writer)
        other, upstream = await asyncio.open_connection("127.0.0.1", self.target.port)
        self.writers.append(upstream)

        async def copy(source, destination, gate):
            while data := await source.read(65536):
                while gate is not None and not gate.is_set():
                    await asyncio.sleep(0.005)
                destination.write(data)
                await destination.drain()
        pumps = [asyncio.create_task(copy(reader, upstream, self.open)),
                 asyncio.create_task(copy(other, writer, None))]
        self.tasks.update(pumps)
        try:
            await asyncio.wait(pumps, return_when=asyncio.FIRST_COMPLETED)
        except (ConnectionError, OSError):
            pass


class Fixture(ClientScFixture):
    """A device at 24 on a hub behind a relay, and the clients that change
    its certificates."""

    async def asyncSetUp(self):
        self.storage = self.path(f"{self._testMethodName}.port")
        (self.root / "both.pem").write_bytes(self.pem("site.pem") + self.pem("foreign.pem"))
        self.first = await self.started_hub(ca_cert=self.path("both.pem"))
        self.link = await self.relay(await self.first.url())
        self.asked = []

    def pem(self, name):
        return (self.root / name).read_bytes()

    async def started_hub(self, **overrides):
        hub = self.hub(**overrides)
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 5)
        return hub

    async def second_hub(self):
        """A hub of the foreign CA, which takes that CA's clients alone."""
        return await self.started_hub(cert=self.path("wrong.pem"), key=self.path("wrong.key"),
                                      ca_cert=self.path("foreign.pem"))

    def policy(self, context):
        """Records each ask and lets the peer's changes through."""
        self.asked.append(context.kind)
        return context.source_mac == PEER

    def device(self, **overrides):
        settings = {"transport": "sc", "sc_hub": self.link.url, "sc_vmac": VMAC,
                    "sc_device_uuid": mtls.SERVER_UUID, "sc_ca_cert": self.path("site.pem"),
                    "sc_client_cert": self.path("server.pem"),
                    "sc_client_key": self.path("server.key"), "protocol_revision": 24,
                    "reconnect": RECONNECT, "on_reinitialize": accept,
                    "reinit_password": PASSWORD, "sc_certificate_storage": self.storage,
                    "sc_port_change_policy": self.policy}
        server = BACnetServer(24, **(settings | overrides))
        self.addAsyncCleanup(self.stop_server, server)
        server.add_sc_network_port(1, "SC port")
        return server

    async def started(self, **overrides):
        server = self.device(**overrides)
        await asyncio.wait_for(server.start(), 10)
        return server

    async def peer(self, url, **overrides):
        """A client of the foreign CA."""
        settings = {"sc_vmac": PEER, "apdu_timeout_ms": 3000,
                    "sc_ca_cert": self.path("both.pem"), "sc_client_cert": self.path("wrong.pem"),
                    "sc_client_key": self.path("wrong.key")}
        client = self.client(url, **(settings | overrides))
        await asyncio.wait_for(client.__aenter__(), 10)
        return client

    async def handle(self, url=None, **overrides):
        """A client on the first hub, or at `url`, and its handle on the
        device."""
        client = await self.peer(url or await self.first.url(), **overrides)
        return client, await client.device(VMAC_TEXT)

    async def holds(self, client, file):
        read = await client.atomic_read_file(VMAC_TEXT, file, "stream", 0, 8192)
        self.assertTrue(read["end_of_file"])
        return read["data"]

    async def eventually(self, what, check):
        async def poll():
            while not await check():
                await asyncio.sleep(0.02)
        try:
            await asyncio.wait_for(poll(), 15)
        except TimeoutError:
            self.fail(f"never: {what}")

    async def logged_so_far(self, said):
        """Wait until every record the stack queued before this call has
        reached `said`, a list of messages. The bridge forwards its records
        in order from one queue, so once a record queued now arrives the
        earlier ones have too: a throwaway B/IP server is sent a datagram
        it drops and logs, again until that record is in."""
        server = BACnetServer(4194, interface="127.0.0.1", port=0,
                              broadcast_address="127.0.0.1")
        await asyncio.wait_for(server.start(), 10)
        try:
            host, port = (await server.local_address()).rsplit(":", 1)
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sender:
                async def arrived():
                    sender.sendto(BAD_VERSION, (host, int(port)))
                    await asyncio.sleep(0.05)
                    return any(DROPPED in text for text in said)
                await self.eventually("the bridge's record of the dropped datagram", arrived)
        finally:
            await asyncio.wait_for(server.stop(), 10)

    async def connected_from(self, hub):
        return next((session["peer_address"] for session in await hub.sessions()
                     if session["vmac"] == VMAC_TEXT), None)

    def leaf(self, names, out):
        """A foreign-CA certificate for the device's key, naming `names`."""
        extensions = LEAF_EXTENSIONS.replace(
            "DNS:localhost", ",".join(["DNS:localhost"] + [f"DNS:{name}" for name in names]))
        (self.root / f"{out}.cnf").write_text(extensions)
        run(self.root, "req", "-new", "-key", "server.key", "-subj", "/CN=renewed",
            "-out", f"{out}.csr")
        run(self.root, "x509", "-req", "-in", f"{out}.csr", "-CA", "foreign.pem",
            "-CAkey", "foreign.key", "-CAcreateserial", "-days", "1",
            "-extfile", f"{out}.cnf", "-extensions", "leaf", "-out", f"{out}.pem")
        return self.pem(f"{out}.pem")


@needs_durable_storage
class DeviceStepsTests(Fixture):
    """The three steps on a client's handle."""

    async def test_three_steps_move_a_device_to_another_ca(self):
        await self.started()
        client, device = await self.handle()
        files = await device.sc_port("network-port:1")
        self.assertEqual((files.address, files.port, files.certificates, files.signing_request,
                          files.changes_pending),
                         (VMAC_TEXT, PORT, (OPERATIONAL, ISSUER_1, ISSUER_2), REQUEST, False))
        self.assertEqual(files.file("issuer-2"), ISSUER_2)
        self.assertEqual(repr(files), "ScPortFiles(address='02:00:00:00:00:06', "
                                      "port='network-port 1', changes_pending=False)")

        renewed = self.leaf([MOVED], "renewed")
        staged = await device.stage_sc_certificate(files, "operational", renewed)
        (_, der), = certificates(renewed)
        self.assertEqual((staged.address, staged.port, staged.slot, staged.file, staged.octets),
                         (VMAC_TEXT, PORT, "operational", OPERATIONAL, len(renewed)))
        self.assertEqual(staged.sha256, hashlib.sha256(der).digest())
        # The CA as str: the PEM text either way.
        issuer = await device.stage_sc_certificate(
            files, "issuer-2", self.pem("foreign.pem").decode())
        self.assertEqual(issuer.slot, "issuer-2")
        self.assertTrue((await device.sc_port(PORT)).changes_pending)

        validation = await device.validate_sc_port(PORT)
        verdict = validation.verdict
        self.assertEqual((validation.address, validation.port, verdict.passed, verdict.octets),
                         (VMAC_TEXT, PORT, True, None))
        self.assertEqual(verdict.health["result"], (rb.ErrorClass.OBJECT, rb.ErrorCode.SUCCESS))
        self.assertTrue(str(verdict).startswith("passed"), str(verdict))
        self.assertIn("verdict=ScPortVerdict('passed: ", repr(validation))
        self.assertEqual(repr(verdict), f"ScPortVerdict({str(verdict)!r})")

        before = await self.connected_from(self.first)
        self.assertEqual(await device.activate_changes(password=PASSWORD), VMAC_TEXT)

        async def again():
            return await self.connected_from(self.first) not in (None, before)
        await self.eventually("the device connects again", again)
        self.assertEqual(self.asked.count("operational_certificate"), 2)
        self.assertEqual(set(self.asked), {"operational_certificate", "issuer_certificate_2",
                                           "command", "activate"})

        # The link runs the new set: a hub of the foreign CA takes it.
        second = await self.second_hub()
        self.link.resume(await second.url())
        await self.link.disconnect()

        async def moved():
            return await self.connected_from(second) is not None
        await self.eventually("the device is on the second hub", moved)
        there = await self.peer(await second.url())
        self.assertEqual(certificates(await self.holds(there, OPERATIONAL)),
                         certificates(renewed))
        self.assertEqual(certificates(await self.holds(there, ISSUER_2)),
                         certificates(self.pem("foreign.pem")))

    async def test_nothing_is_sent_for_a_bad_argument_or_another_device(self):
        await self.started()
        client, device = await self.handle()
        files = await device.sc_port(PORT)
        given = await self.holds(client, ISSUER_1)
        self.asked.clear()
        for slot, pem, error in (
                ("issuer-1", self.pem("server.pem"), ValueError),  # not a CA's
                ("operational", self.pem("foreign.pem"), ValueError),  # a CA's
                ("operational", b"not a certificate", ValueError),
                ("issuer-3", self.pem("foreign.pem"), ValueError),
                (1, self.pem("foreign.pem"), TypeError),
                ("issuer-1", None, TypeError)):
            with self.subTest(slot=slot, pem=pem[:12] if pem else pem):
                with self.assertRaises(error):
                    device.stage_sc_certificate(files, slot, pem)
        with self.assertRaises(TypeError):
            device.stage_sc_certificate("files", "operational", self.pem("server.pem"))

        with self.assertRaises(rb.BacnetNotScPortError) as raised:
            await device.sc_port("analog-input:1")
        self.assertEqual((raised.exception.port, raised.exception.network_type),
                         (ObjectIdentifier(ObjectType.ANALOG_INPUT, 1), None))
        with self.assertRaises(rb.BacnetNotScPortError):
            await device.validate_sc_port("analog-input:1")

        elsewhere = await client.device(ELSEWHERE)
        with self.assertRaises(rb.BacnetOtherDeviceError) as raised:
            await elsewhere.stage_sc_certificate(files, "issuer-1", self.pem("foreign.pem"))
        self.assertEqual((raised.exception.read_at, raised.exception.sends_to),
                         (VMAC_TEXT, ELSEWHERE))
        self.assertIsNone(raised.exception.__cause__)
        self.assertIn("not sent", str(raised.exception))
        self.assertNotIsInstance(raised.exception, rb.BacnetFileMayBeEmptyError)

        self.assertEqual(self.asked, [])
        self.assertEqual(await self.holds(client, ISSUER_1), given)

    async def test_a_certificate_too_long_for_the_device_is_not_sent(self):
        await self.started(segmentation_supported=Segmentation.NO_SEGMENTATION)
        client, device = await self.handle()
        # The client learns from the device's I-Am that it takes no
        # segments; a certificate naming many hosts needs them.
        await client.who_is(scope=VMAC_TEXT)

        async def heard():
            return any(found.mac_address == VMAC
                       for found in await client.discovered_devices())
        await self.eventually("the device's I-Am", heard)
        files = await device.sc_port(PORT)
        long = self.leaf([f"host-{n:03}.long-name.example" for n in range(80)], "long")
        self.assertGreater(len(long), 2000)
        self.asked.clear()
        with self.assertRaises(rb.BacnetCertificateUnsendableError) as raised:
            await device.stage_sc_certificate(files, "operational", long)
        self.assertEqual((raised.exception.slot, raised.exception.file),
                         ("operational", OPERATIONAL))
        self.assertIsNotNone(raised.exception.__cause__)
        self.assertEqual(self.asked, [])
        self.assertEqual(certificates(await self.holds(client, OPERATIONAL)),
                         certificates(self.pem("server.pem")))

    async def test_a_refusal_at_each_write_says_what_the_file_holds(self):
        answers = []

        def policy(context):
            self.asked.append(context.kind)
            return answers.pop(0) if answers else True
        await self.started(sc_port_change_policy=policy)
        client, device = await self.handle()
        files = await device.sc_port(PORT)
        renewed = self.leaf([MOVED], "renewed")

        # File_Size 0 refused: a write's refusal, the File as it was.
        answers[:] = [False]
        with self.assertRaises(rb.BacnetProtocolError) as raised:
            await device.stage_sc_certificate(files, "operational", renewed)
        self.assertNotIsInstance(raised.exception, rb.BacnetScPortError)
        self.assertEqual(certificates(await self.holds(client, OPERATIONAL)),
                         certificates(self.pem("server.pem")))

        # The certificate refused after File_Size 0: the File is empty.
        answers[:] = [True, False]
        with self.assertRaises(rb.BacnetFileEmptiedError) as raised:
            await device.stage_sc_certificate(files, "operational", renewed)
        self.assertEqual((raised.exception.slot, raised.exception.file),
                         ("operational", OPERATIONAL))
        self.assertIsInstance(raised.exception.__cause__, rb.BacnetProtocolError)
        self.assertEqual(await self.holds(client, OPERATIONAL), b"")

    async def test_an_abort_of_the_certificate_may_have_emptied_the_file(self):
        # A budget below the certificate's length: the device aborts its
        # write, OUT_OF_RESOURCES, after taking File_Size 0.
        await self.started(atomic_write_file_max_stream_payload_octets=64)
        client, device = await self.handle()
        files = await device.sc_port(PORT)
        with self.assertRaises(rb.BacnetFileMayBeEmptyError) as raised:
            await device.stage_sc_certificate(files, "operational", self.leaf([MOVED], "renewed"))
        self.assertTrue(raised.exception.emptied)
        self.assertNotIsInstance(raised.exception, rb.BacnetFileEmptiedError)
        self.assertNotIsInstance(raised.exception, rb.BacnetTimeoutError)
        cause = raised.exception.__cause__
        self.assertIsInstance(cause, rb.BacnetAbortError)
        self.assertEqual(cause.reason, rb.AbortReason.OUT_OF_RESOURCES)
        self.assertEqual(await self.holds(client, OPERATIONAL), b"")

    async def test_an_abort_of_file_size_zero_leaves_the_file_as_it_was(self):
        # One confirmed request at a time: while the policy holds another
        # write, the device aborts File_Size 0, OUT_OF_RESOURCES.
        entered, release = threading.Event(), threading.Event()

        def policy(context):
            self.asked.append(context.kind)
            if context.kind == "issuer_certificate_1":
                entered.set()
                release.wait(60)
                return False
            return True
        await self.started(sc_port_change_policy=policy, max_confirmed_in_flight=1,
                           confirmed_recovery_reserve=0)
        client, device = await self.handle()
        files = await device.sc_port(PORT)
        renewed = self.leaf([MOVED], "renewed")
        held = asyncio.ensure_future(client.write_property(
            VMAC_TEXT, ISSUER_1, P.FILE_SIZE, PropertyValue.unsigned(0)))
        try:
            loop = asyncio.get_running_loop()
            self.assertTrue(await loop.run_in_executor(None, entered.wait, 30))
            with self.assertRaises(rb.BacnetFileMayBeEmptyError) as raised:
                await device.stage_sc_certificate(files, "operational", renewed)
        finally:
            release.set()
            await asyncio.gather(held, return_exceptions=True)
        self.assertFalse(raised.exception.emptied)
        self.assertIsInstance(raised.exception.__cause__, rb.BacnetAbortError)
        self.assertNotIn("operational_certificate", self.asked)
        self.assertEqual(certificates(await self.holds(client, OPERATIONAL)),
                         certificates(self.pem("server.pem")))

    async def test_a_stage_cancelled_between_its_writes_leaves_what_sc_port_reads(self):
        # The policy holds the certificate's write, after File_Size 0: a
        # task cancelled then sees CancelledError, and only the device says
        # what its File holds.
        entered, release = threading.Event(), threading.Event()

        def policy(context):
            self.asked.append(context.kind)
            # Each ask after File_Size 0's waits, and is refused, until the
            # File has been read.
            if self.asked.count("operational_certificate") > 1 and not release.is_set():
                entered.set()
                release.wait(60)
                return False
            return True
        await self.started(sc_port_change_policy=policy)
        client, device = await self.handle()
        files = await device.sc_port(PORT)
        self.assertFalse(files.changes_pending)
        renewed = self.leaf([MOVED], "renewed")
        stage = asyncio.ensure_future(device.stage_sc_certificate(files, "operational", renewed))
        try:
            loop = asyncio.get_running_loop()
            self.assertTrue(await loop.run_in_executor(None, entered.wait, 30))
            stage.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await stage
            # As the docs say: read the port, then stage again.
            self.assertTrue((await device.sc_port(PORT)).changes_pending)
            self.assertEqual(await self.holds(client, OPERATIONAL), b"")
        finally:
            release.set()
            if not stage.done():
                stage.cancel()
                await asyncio.gather(stage, return_exceptions=True)
        staged = await device.stage_sc_certificate(files, "operational", renewed)
        self.assertEqual(staged.octets, len(renewed))
        self.assertEqual(certificates(await self.holds(client, OPERATIONAL)),
                         certificates(renewed))
        self.assertEqual(set(self.asked), {"operational_certificate"})

    @unittest.skipIf(sys.platform == "win32" or os.geteuid() == 0,
                     "a directory's mode doesn't stop the save")
    async def test_a_roll_back_save_that_fails_is_counted(self):
        # The handler refuses an activation after storage kept it, and has
        # made the storage's directory read-only first: the save that was
        # to put storage back fails.
        directory = os.path.dirname(self.storage)
        mode = os.stat(directory).st_mode
        self.addCleanup(os.chmod, directory, mode)

        def refuse(request):
            if request.state == rb.ReinitializedState.ACTIVATE_CHANGES:
                os.chmod(directory, 0o500)
                return False
            return True
        server = await self.started(on_reinitialize=refuse)
        self.assertEqual((await server.sc_port_activation())["storage_rollback_failures"], 0)
        client, device = await self.handle()
        files = await device.sc_port(PORT)
        await device.stage_sc_certificate(files, "issuer-2", self.pem("foreign.pem"))
        foreign = self.pem("foreign.pem").splitlines()[1]
        with open(self.storage, "rb") as stored:
            self.assertNotIn(foreign, stored.read())
        with self.assertRaises(rb.BacnetProtocolError) as raised:
            await device.activate_changes(password=PASSWORD)
        self.assertEqual(raised.exception.error_code, rb.ErrorCode.SERVICE_REQUEST_DENIED)
        status = await server.sc_port_activation()
        self.assertEqual((status["activates"], status["storage_rollback_failures"]), (True, 1))
        # Storage keeps the refused set, which the next start would run; the
        # device runs what it ran, with the set still waiting.
        with open(self.storage, "rb") as stored:
            self.assertIn(foreign, stored.read())
        self.assertTrue((await device.sc_port(PORT)).changes_pending)

    async def test_a_verdict_unread_after_the_device_took_the_command(self):
        # The client's requests pass a relay that the policy holds, on its
        # own thread, once the device has the Command and before it
        # answers: the answer arrives, the read after it never reaches the
        # hub. The client waits a second for each answer, so a Command it
        # sends again before the hold only asks the policy again.
        relay = await HeldRelay(await self.first.url()).start()
        self.addAsyncCleanup(relay.close)

        def policy(context):
            self.asked.append(context.kind)
            if context.kind == "command":
                relay.hold()
            return True
        await self.started(sc_port_change_policy=policy)
        client, device = await self.handle(relay.url, apdu_timeout_ms=1000)
        with self.assertRaises(rb.BacnetVerdictUnreadError) as raised:
            await device.validate_sc_port(PORT)
        self.assertEqual(raised.exception.port, PORT)
        self.assertNotIsInstance(raised.exception, rb.BacnetTimeoutError)
        self.assertIsInstance(raised.exception.__cause__, rb.BacnetTimeoutError)
        self.assertEqual(set(self.asked), {"command"})
        relay.release()
        verdict = await client.read_property(VMAC_TEXT, PORT, P.COMMAND_VALIDATION_RESULT)
        self.assertEqual(verdict.value["result"], (rb.ErrorClass.OBJECT, rb.ErrorCode.SUCCESS))

    async def test_an_activation_keeps_its_password_to_itself(self):
        said = []

        class Said(logging.Handler):
            def emit(self, record):
                said.append(record.getMessage())
        log = logging.getLogger("rusty_bacnet")
        handler, level = Said(), log.level
        log.addHandler(handler)
        log.setLevel(TRACE)
        rb.refresh_logging()

        def restore():
            log.removeHandler(handler)
            log.setLevel(level)
            rb.refresh_logging()
        self.addCleanup(restore)
        await self.started()
        client, device = await self.handle()
        for password in ("", "x" * 21):
            with self.subTest(length=len(password)):
                with self.assertRaises(ValueError) as raised:
                    device.activate_changes(password=password)
                self.assertNotIn("x" * 21, str(raised.exception))
        with self.assertRaises(TypeError):
            device.activate_changes(PASSWORD)  # keyword only
        with self.assertRaises(TypeError) as raised:
            device.activate_changes(password=PASSWORD.encode())
        self.assertNotIn(PASSWORD, str(raised.exception))

        wrong = "not the password"
        with self.assertRaises(rb.BacnetProtocolError) as raised:
            await device.activate_changes(password=wrong)
        self.assertEqual(raised.exception.error_code, rb.ErrorCode.PASSWORD_FAILURE)
        # Nothing waits: the device takes the activation and keeps its
        # connections.
        before = await self.connected_from(self.first)
        self.assertEqual(await device.activate_changes(password=PASSWORD), VMAC_TEXT)
        self.assertNotIn("activate", self.asked)

        shown = [str(raised.exception), repr(raised.exception), repr(device), repr(client)]
        await self.logged_so_far(said)
        self.assertEqual(await self.connected_from(self.first), before)
        self.assertGreater(len(said), 1)
        # The bridge has no count of dropped records to read. It reports a
        # drop with a warning on "rusty_bacnet", delivered ahead of the
        # records queued after it, so the barrier above would have seen one.
        self.assertEqual([text for text in said if "log records were dropped" in text], [])
        for text in shown + said:
            # Octets as hex ("0a 1b", "[0a, 1b]", "0x0a, 0x1b") or as a byte
            # slice's Debug, in decimal ("[10, 27]").
            hex_digits = re.sub(r"[^0-9a-f]", "", text.lower().replace("0x", ""))
            decimal = re.sub(r"\s", "", text)
            for secret in (PASSWORD, wrong):
                octets = secret.encode()
                self.assertNotIn(secret, text)
                self.assertNotIn(octets.hex(), hex_digits)
                self.assertNotIn(",".join(map(str, octets)), decimal)


@needs_durable_storage
class OwnPortTests(Fixture):
    """The application's calls on its own port."""

    async def test_the_application_moves_its_own_port(self):
        server = await self.started()
        renewed = self.leaf([MOVED], "renewed")
        self.assertIsNone(await server.stage_sc_certificate(1, "operational", renewed))
        await server.stage_sc_certificate(1, "issuer-2", self.pem("foreign.pem").decode())
        verdict = await server.validate_sc_port(1)
        self.assertTrue(verdict.passed, str(verdict))
        self.assertTrue(str(verdict).startswith("passed"))
        client, device = await self.handle()
        self.assertTrue((await device.sc_port(PORT)).changes_pending)
        read = await client.read_property(VMAC_TEXT, PORT, P.COMMAND_VALIDATION_RESULT)
        self.assertEqual(read.value["result"], verdict.health["result"])

        before = await self.connected_from(self.first)
        self.assertIsNone(await server.activate_sc_port(1))

        async def again():
            return await self.connected_from(self.first) not in (None, before)
        await self.eventually("the device connects again", again)
        # The policy is the peers': the application's own calls ask nothing.
        self.assertEqual(self.asked, [])
        second = await self.second_hub()
        self.link.resume(await second.url())
        await self.link.disconnect()

        async def moved():
            return await self.connected_from(second) is not None
        await self.eventually("the device is on the second hub", moved)
        there = await self.peer(await second.url())
        self.assertEqual(certificates(await self.holds(there, OPERATIONAL)),
                         certificates(renewed))

        with self.assertRaises(rb.BacnetScPortRefusedError) as raised:
            await server.activate_sc_port(1)
        self.assertEqual((raised.exception.instance, raised.exception.reason),
                         (1, "nothing_waits"))

    async def test_what_the_own_port_calls_refuse(self):
        server = self.device()
        with self.assertRaises(rb.BacnetStateError):
            await server.validate_sc_port(1)
        await asyncio.wait_for(server.start(), 10)
        with self.assertRaises(ValueError):
            await server.validate_sc_port(7)
        for settings in ({}, {"initiate": True, "accept": False}):
            with self.assertRaises(ValueError):
                server.stage_sc_direct_connect(1, **settings)
        with self.assertRaises(ValueError):
            server.stage_sc_certificate(1, "issuer-3", b"")
        with self.assertRaises(rb.BacnetProtocolError) as raised:
            await server.stage_sc_certificate(1, "issuer-1", b"not a certificate")
        self.assertEqual(raised.exception.error_code, rb.ErrorCode.CERTIFICATE_MALFORMED)
        # An empty certificate empties the slot, and waits. With no issuer
        # left the link refuses the set, which keeps waiting.
        await server.stage_sc_certificate(1, "issuer-1", b"")
        verdict = await server.validate_sc_port(1)
        self.assertFalse(verdict.passed)
        self.assertTrue(str(verdict).startswith("failed"), str(verdict))
        with self.assertRaises(rb.BacnetProtocolError) as raised:
            await server.activate_sc_port(1)
        self.assertEqual(raised.exception.error_code, rb.ErrorCode.INVALID_CONFIGURATION_DATA)
        client, device = await self.handle()
        self.assertTrue((await device.sc_port(PORT)).changes_pending)

    async def test_a_node_has_the_same_calls(self):
        settings = {"hub": self.link.url, "vmac": VMAC, "device_uuid": mtls.SERVER_UUID,
                    "ca_cert": self.path("site.pem"), "client_cert": self.path("server.pem"),
                    "client_key": self.path("server.key"), "protocol_revision": 24,
                    "reconnect": RECONNECT, "certificate_storage": self.storage,
                    "on_reinitialize": accept, "reinit_password": PASSWORD}
        node = BACnetNode.sc(24, **settings)

        async def close():
            await asyncio.wait_for(node.close(), 10)
        self.addAsyncCleanup(close)
        await asyncio.wait_for(node.start(), 10)
        self.assertTrue((await node.server.validate_sc_port(1)).passed)
        with self.assertRaises(rb.BacnetScPortRefusedError) as raised:
            await node.server.activate_sc_port(1)
        self.assertEqual(raised.exception.reason, "nothing_waits")


class InspectionTests(unittest.TestCase):
    """What a certificate's basic constraints say, from its inspection."""

    def test_a_certificate_says_whether_it_is_a_cas(self):
        root = mtls.MtlsFixture
        root.setUpClass()
        self.addCleanup(root.doClassCleanups)
        for name, ca in (("site.pem", "ca"), ("server.pem", "not_ca")):
            with self.subTest(name):
                report = inspect_sc_pem((root.root / name).read_bytes())
                self.assertEqual(report.certificates[0].ca, ca)
        self.assertEqual(inspect_sc_pem(b"-----BEGIN CERTIFICATE-----\nAAAA\n"
                                        b"-----END CERTIFICATE-----\n").certificates[0].ca,
                         "not_assessed")


if __name__ == "__main__":
    unittest.main()

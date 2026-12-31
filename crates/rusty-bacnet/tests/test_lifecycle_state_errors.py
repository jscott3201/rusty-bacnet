"""The bindings' own lifecycle checks raise BacnetStateError (#2819).

A client, server, node, router or hub called before its start, after
its stop, or started twice raises BacnetStateError, as the same condition
noticed by the Rust stack does: still a RuntimeError, with the text these
checks always raised, and a ``state`` saying which state refused the call.
Every check here runs on 127.0.0.1 and sends nothing to a device.
"""
import asyncio
import unittest

import rusty_bacnet as rb

LOOPBACK = {"interface": "127.0.0.1", "port": 0, "broadcast_address": "127.0.0.1"}
AI1 = rb.ObjectIdentifier(rb.ObjectType.ANALOG_INPUT, 1)
PV = rb.PropertyIdentifier.PRESENT_VALUE
CLIENT_NOT_STARTED = "client not started — use 'async with'"
NODE_NOT_STARTED = "node not started — use 'async with' or await start()"
START_THE_NODE = ("the node is not running: start the node with 'await node.start()' or "
                  "'async with node'")
NODES_CLIENT_STOPPED = "this client is its node's, and " + START_THE_NODE
NODES_SERVER_STOPPED = "this server is its node's, and " + START_THE_NODE
ROUTER_NOT_STARTED = "router not started or already closing"


async def finish(method):
    await asyncio.wait_for(method(), 10)


class StateErrorCase(unittest.IsolatedAsyncioTestCase):
    def check(self, error, state, text):
        self.assertIsInstance(error, rb.BacnetStateError)
        self.assertEqual(error.state, state)
        self.assertEqual(str(error), text)

    async def refused(self, call, state, text):
        """`call()`, made twice, raises BacnetStateError with `state` and
        `text`, which ``except RuntimeError`` and ``except BacnetError``
        each catch."""
        for catch in (RuntimeError, rb.BacnetError):
            with self.subTest(text=text, caught_as=catch.__name__):
                try:
                    await call()
                except catch as error:
                    self.check(error, state, text)
                else:
                    self.fail(f"{text!r} was not raised")

    def refused_now(self, call, state, text):
        """`refused` for a call that raises before it returns an awaitable."""
        for catch in (RuntimeError, rb.BacnetError):
            with self.subTest(text=text, caught_as=catch.__name__):
                try:
                    call()
                except catch as error:
                    self.check(error, state, text)
                else:
                    self.fail(f"{text!r} was not raised")


class ClientStateTests(StateErrorCase):
    async def test_before_start_twice_and_after_stop(self):
        client = rb.BACnetClient(**LOOPBACK)
        calls = (
            lambda: client.read_property("127.0.0.1:47808", AI1, PV),
            # The high-level client checks the same way.
            lambda: client.device("127.0.0.1:47808"),
        )
        for call in calls:
            await self.refused(call, "not_running", CLIENT_NOT_STARTED)
        await asyncio.wait_for(client.__aenter__(), 10)
        try:
            await self.refused(client.__aenter__, "already_started", "client already started")
        finally:
            await finish(client.stop)
        for call in calls:
            await self.refused(call, "not_running", CLIENT_NOT_STARTED)
        # "not_running": a standalone client starts again after its stop.
        await asyncio.wait_for(client.__aenter__(), 10)
        try:
            self.assertIsInstance(await client.discovered_devices(), list)
        finally:
            await finish(client.stop)


class ServerStateTests(StateErrorCase):
    async def test_before_start_twice_and_after_stop(self):
        server = rb.BACnetServer(281901, "State Server", **LOOPBACK)
        await self.refused(server.local_address, "not_running", "server not started")
        await asyncio.wait_for(server.start(), 10)
        try:
            await self.refused(server.start, "already_started",
                               "cannot start() — server is already running")
            self.refused_now(lambda: server.add_analog_input(2, "AI 2"), "already_started",
                             "cannot add objects after start() — server is already running")
            self.refused_now(
                lambda: server.configure_audit_notification_sink(1, policy="deny_all"),
                "already_started",
                "cannot configure Audit receipt after start() — server is already running")
            self.refused_now(
                lambda: server.add_device_binding(281999, "127.0.0.1:47808"), "already_started",
                "cannot configure bindings or Audit settings while start() is in progress or "
                "the server runs")
        finally:
            await finish(server.stop)
        await self.refused(server.local_address, "not_running", "server not started")
        # The configuration is the server's, not a run's (#2617): a stopped
        # server takes it again, for the next start.
        server.add_device_binding(281999, "127.0.0.1:47808")
        # "not_running": a standalone server starts again after its stop.
        await asyncio.wait_for(server.start(), 10)
        try:
            self.assertIsInstance(await server.local_address(), str)
        finally:
            await finish(server.stop)


class HubStateTests(StateErrorCase):
    async def test_before_start(self):
        # No file is read and nothing binds before start().
        hub = rb.ScHub(listen="127.0.0.1:0", cert="absent-cert.pem", key="absent-key.pem",
                       vmac=b"\x02\0\0\0\0\x01", ca_cert="absent-ca.pem",
                       device_uuid=bytes.fromhex("9a21f1641a15454d9ed7e3a2710d7002"))
        await self.refused(hub.status, "not_running", "hub not started")
        await self.refused(hub.shutdown_gracefully, "not_running", "hub not started")


def router_port():
    return rb.BipRouterPort(1, interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
                            bbmd=rb.Bbmd(accept_foreign_devices=True, alone_on_subnet=True))


class RouterStateTests(StateErrorCase):
    async def test_before_start_twice_and_after_close(self):
        router = rb.BACnetRouter([router_port()], application=True)
        for call in (router.ports, router.counters, router.routes):
            await self.refused(call, "not_running", ROUTER_NOT_STARTED)
        # A client or a node on the router's application port checks it too.
        client = rb.BACnetClient(transport="router", router=router)
        node = rb.BACnetNode.router(router, 1)
        for start in (client.__aenter__, node.start):
            await self.refused(
                start, "not_running",
                ROUTER_NOT_STARTED + ": start the router before the client or the node on it")
        await asyncio.wait_for(router.start(), 10)
        try:
            await self.refused(router.start, "already_started", "router already started")
            self.assertEqual(len(await router.ports()), 1)
        finally:
            await finish(router.close)
        await self.refused(router.ports, "not_running", ROUTER_NOT_STARTED)
        # "not_running": a router closed cleanly starts again.
        await asyncio.wait_for(router.start(), 10)
        try:
            self.assertEqual(len(await router.ports()), 1)
        finally:
            await finish(router.close)


class ScAndMstpNodeStateTests(StateErrorCase):
    async def test_before_start(self):
        # Neither reads a file, dials or opens a port before start().
        sc = rb.BACnetNode.sc(281903, hub="wss://localhost:1", vmac=b"\x02\0\0\0\0\x03",
                              ca_cert="absent-ca.pem", client_cert="absent-cert.pem",
                              client_key="absent-key.pem",
                              device_uuid=bytes.fromhex("8e62ac46d7084226913776a32b619316"))
        mstp = rb.BACnetNode.mstp(281904, serial_port="/tmp/nonexistent")
        for call, text in (
            (sc.status, "node not started"),
            (sc.client.connection_status, NODES_CLIENT_STOPPED),
            (sc.client.connection_events, NODES_CLIENT_STOPPED),
            (sc.broadcast_i_am, NODE_NOT_STARTED),
            (sc.client.who_is, NODES_CLIENT_STOPPED),
            (mstp.status, "node not started"),
            (mstp.broadcast_i_am, NODE_NOT_STARTED),
            (mstp.server.comm_state, NODES_SERVER_STOPPED),
        ):
            await self.refused(call, "not_running", text)


class NodeStateTests(StateErrorCase):
    async def test_before_start_while_running_and_after_close(self):
        node = rb.BACnetNode.bip(281902, device_name="State Node", **LOOPBACK)
        client, server = node.client, node.server
        outside_a_run = (
            (node.status, "node not started"),
            (node.local_address, "node not started"),
            (node.broadcast_i_am, NODE_NOT_STARTED),
            (client.foreign_registration, NODES_CLIENT_STOPPED),
            (client.frames, NODES_CLIENT_STOPPED),
            (client.who_is, NODES_CLIENT_STOPPED),
            (lambda: client.read_property("127.0.0.1:47808", AI1, PV), NODES_CLIENT_STOPPED),
            (lambda: client.read_bdt("127.0.0.1:47808"), NODES_CLIENT_STOPPED),
            (lambda: client.read_fdt("127.0.0.1:47808"), NODES_CLIENT_STOPPED),
            (server.local_address, NODES_SERVER_STOPPED),
            (lambda: server.read_property(AI1, PV), NODES_SERVER_STOPPED),
        )
        for call, text in outside_a_run:
            await self.refused(call, "not_running", text)
        # "not_running" each time: the node starts again after its close,
        # with the same client and server.
        for _ in range(2):
            await asyncio.wait_for(node.start(), 10)
            try:
                with self.assertRaises(rb.BacnetStateError) as second:
                    await node.start()
                self.assertEqual(second.exception.state, "already_started")
                self.refused_now(
                    lambda: server.add_analog_input(5, "AI 5"), "already_started",
                    "cannot add objects while the node runs: add them before node.start(), or "
                    "again after node.close()")
                self.assertTrue((await node.status())["is_running"])
                self.assertIs(node.client, client)
                self.assertIs(node.server, server)
                self.assertIsInstance(await server.local_address(), str)
            finally:
                await finish(node.close)
            for call, text in outside_a_run:
                await self.refused(call, "not_running", text)


if __name__ == "__main__":
    unittest.main()

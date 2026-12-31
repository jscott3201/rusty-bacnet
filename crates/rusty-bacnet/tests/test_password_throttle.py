"""The throttle on wrong DCC and ReinitializeDevice passwords (#2915): the
constructor's ``password_throttle`` keyword, its limits, the refusal of a
source out of guesses on the wire, and the counters."""
import ast
import asyncio
import inspect
from pathlib import Path
import socket
import unittest
from typing import Any

import rusty_bacnet
from rusty_bacnet import BACnetServer

DEVICE = 4115
RIGHT = "lab-pass"
# Independent Error encodings: class SECURITY=4 / code PASSWORD_FAILURE=26.
DCC, REINIT = 17, 20


def password_failure(invoke: int, service: int) -> bytes:
    return bytes([0x50, invoke, service, 0x91, 4, 0x91, 26])


def request(invoke: int, service: int, password: str) -> bytes:
    """A DCC (enable) or ReinitializeDevice (coldstart) request carrying
    `password`, at least four characters, as its context-tagged string."""
    content = b"\0" + password.encode()
    if service == DCC:
        body = bytes([0x19, 0, 0x2D, len(content)]) + content
    else:
        body = bytes([0x09, 0, 0x1D, len(content)]) + content
    npdu = b"\x01\x00" + bytes([0, 5, invoke, service]) + body
    return b"\x81\x0a" + (len(npdu) + 4).to_bytes(2, "big") + npdu


def udp_socket() -> socket.socket:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", 0))
    sock.setblocking(False)
    return sock


async def exchange(server: BACnetServer, sock: socket.socket, invoke: int, service: int,
                   password: str) -> bytes:
    """Send one request from `sock` and return the reply's APDU."""
    ip, port = (await server.local_address()).rsplit(":", 1)
    loop = asyncio.get_running_loop()
    await loop.sock_sendto(sock, request(invoke, service, password), (ip, int(port)))
    reply, _ = await asyncio.wait_for(loop.sock_recvfrom(sock, 2048), 2)
    return reply[6:]


def guarded(throttle: Any, seen: list) -> BACnetServer:
    return BACnetServer.bip(DEVICE, interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
                            dcc_policy="require_password", dcc_password=RIGHT,
                            reinit_password=RIGHT, on_reinitialize=seen.append,
                            password_throttle=throttle)


class PasswordThrottleConstructorTests(unittest.TestCase):
    def test_keyword_only_default_and_stub(self) -> None:
        parameter = inspect.signature(BACnetServer.bip).parameters["password_throttle"]
        self.assertIs(parameter.kind, inspect.Parameter.KEYWORD_ONLY)
        self.assertIsNone(parameter.default)
        tree = ast.parse(Path(rusty_bacnet.__file__).with_suffix(".pyi").read_text(encoding="utf-8"))
        server = next(node for node in tree.body
                      if isinstance(node, ast.ClassDef) and node.name == "BACnetServer")
        init = next(node for node in server.body
                    if isinstance(node, ast.FunctionDef) and node.name == "bip")
        arguments = {argument.arg: argument for argument in init.args.kwonlyargs}
        self.assertEqual(ast.unparse(arguments["password_throttle"].annotation),
                         "PasswordThrottle | None")
        # `global` is a keyword, so the stub declares the dict functionally.
        throttle = next(node for node in tree.body if isinstance(node, ast.Assign)
                        and ast.unparse(node.targets[0]) == "PasswordThrottle")
        self.assertEqual(
            ast.unparse(throttle.value),
            "TypedDict('PasswordThrottle', {'per_source': tuple[int, int], "
            "'global': tuple[int, int], 'max_sources': int}, total=False)")
        methods = {node.name: node for node in server.body if isinstance(node, ast.FunctionDef)}
        returns = methods["reinit_outcome_counters"].returns
        self.assertEqual(returns and ast.unparse(returns), "Awaitable[ReinitOutcomeCounters]")

    def test_the_rust_limits_are_checked_at_construction(self) -> None:
        for throttle in (None, {}, {"per_source": (1, 1), "global": (65535, 86_400_000),
                                    "max_sources": 65536}):
            BACnetServer.bip(DEVICE, password_throttle=throttle)
        for throttle in ({"per_source": (0, 1)}, {"per_source": (65536, 1)},
                         {"global": (1, 0)}, {"global": (1, 86_400_001)},
                         {"max_sources": 0}, {"max_sources": 65537}):
            with self.subTest(throttle=throttle), self.assertRaisesRegex(ValueError,
                                                                         "password_throttle"):
                BACnetServer.bip(DEVICE, password_throttle=throttle)
        for throttle in ({"unknown": 1}, {1: (1, 1)}, {"per_source": "x"},
                         {"max_sources": 1.5}):
            with self.subTest(throttle=throttle), self.assertRaisesRegex(TypeError,
                                                                         "password_throttle"):
                BACnetServer.bip(DEVICE, password_throttle=throttle)
        # A pair of the wrong length is refused as tuple extraction refuses it.
        with self.assertRaises((TypeError, ValueError)):
            BACnetServer.bip(DEVICE, password_throttle={"per_source": (1,)})
        for throttle in ({"per_source": (-1, 1)}, {"global": (1, 2**64)}, {"max_sources": -1}):
            with self.subTest(throttle=throttle), self.assertRaises(OverflowError):
                BACnetServer.bip(DEVICE, password_throttle=throttle)


class PasswordThrottleWireTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_source_out_of_guesses_is_refused_the_right_password(self) -> None:
        seen: list = []
        server = guarded({"per_source": (2, 3_600_000)}, seen)
        with self.assertRaisesRegex(RuntimeError, "^server not started$"):
            await server.reinit_outcome_counters()
        guesser, operator = udp_socket(), udp_socket()
        try:
            await server.start()
            # One wrong guess on each service spends the source's two.
            self.assertEqual(await exchange(server, guesser, 1, DCC, "guess"),
                             password_failure(1, DCC))
            self.assertEqual(await exchange(server, guesser, 2, REINIT, "guess"),
                             password_failure(2, REINIT))
            # Then the right password gets the same reply, on either service.
            self.assertEqual(await exchange(server, guesser, 3, DCC, RIGHT),
                             password_failure(3, DCC))
            self.assertEqual(await exchange(server, guesser, 4, REINIT, RIGHT),
                             password_failure(4, REINIT))
            self.assertEqual(seen, [])
            # Another source is unaffected.
            self.assertEqual(await exchange(server, operator, 5, DCC, RIGHT), bytes([0x20, 5, DCC]))
            self.assertEqual(await exchange(server, operator, 6, REINIT, RIGHT),
                             bytes([0x20, 6, REINIT]))
            self.assertEqual(len(seen), 1)
            self.assertEqual(await server.dcc_outcome_counters(), dict(
                accepted_total=1, policy_denied_total=0, password_failure_total=1,
                deprecated_denied_total=0, malformed_total=0, throttled_total=1))
            self.assertEqual(await server.reinit_outcome_counters(),
                             dict(password_failure_total=1, throttled_total=1))
        finally:
            await server.stop()
            guesser.close()
            operator.close()
        with self.assertRaisesRegex(RuntimeError, "^server not started$"):
            await server.reinit_outcome_counters()

    async def test_the_global_bucket_refuses_every_source(self) -> None:
        seen: list = []
        server = guarded({"global": (2, 3_600_000)}, seen)
        sockets = [udp_socket() for _ in range(3)]
        try:
            await server.start()
            for invoke, sock in enumerate(sockets[:2], 1):
                self.assertEqual(await exchange(server, sock, invoke, DCC, "guess"),
                                 password_failure(invoke, DCC))
            # A source that never guessed is refused the right password.
            self.assertEqual(await exchange(server, sockets[2], 3, REINIT, RIGHT),
                             password_failure(3, REINIT))
            self.assertEqual(seen, [])
            self.assertEqual(await server.reinit_outcome_counters(),
                             dict(password_failure_total=0, throttled_total=1))
        finally:
            await server.stop()
            for sock in sockets:
                sock.close()


if __name__ == "__main__":
    unittest.main()

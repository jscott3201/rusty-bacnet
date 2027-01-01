"""Constructor identity contract against the installed native extension."""
import inspect
import socket
import unittest

from rusty_bacnet import BACnetClient, BACnetServer


CREDENTIALS = dict(ca_cert="missing-ca.pem", client_cert="missing-cert.pem",
                   client_key="missing-key.pem")


class NodeIdentityConstructorTests(unittest.TestCase):
    def test_a_missing_uuid_is_the_constructor_s_type_error(self):
        for api, args in [(BACnetClient, ()), (BACnetServer, (3000,))]:
            parameter = inspect.signature(api.sc).parameters["device_uuid"]
            self.assertEqual(parameter.kind, inspect.Parameter.KEYWORD_ONLY)
            self.assertIs(parameter.default, inspect.Parameter.empty)
            with self.subTest(api=api.__name__), self.assertRaisesRegex(
                    TypeError, "missing 1 required keyword argument: 'device_uuid'"):
                api.sc(*args, hub="wss://localhost:1", vmac=b"\x02\0\0\0\0\2", **CREDENTIALS)

    def test_sc_uuid_validation_precedes_file_and_socket_io(self):
        for api, args in [(BACnetClient, ()), (BACnetServer, (3000,))]:
            for value, message in [(b"", "exactly 16 bytes"), (b"a" * 15, "exactly 16 bytes"),
                                   (b"a" * 17, "exactly 16 bytes"), (bytes(16), "all zero")]:
                with self.subTest(api=api.__name__, value=value), socket.socket() as listener:
                    listener.bind(("127.0.0.1", 0))
                    listener.listen()
                    listener.setblocking(False)
                    with self.assertRaisesRegex(ValueError, f"^device_uuid .*{message}"):
                        api.sc(*args, hub=f"wss://127.0.0.1:{listener.getsockname()[1]}",
                               vmac=b"\x02\0\0\0\0\2", device_uuid=value, **CREDENTIALS)
                    with self.assertRaises(BlockingIOError):
                        listener.accept()
                    # Positive control for the same accept queue.
                    listener.settimeout(3)
                    with socket.create_connection(listener.getsockname(), timeout=3):
                        accepted, _ = listener.accept()
                        accepted.close()

    def test_any_nonzero_uuid_is_taken(self):
        # No version/variant policy was added: nonzero is the whole-array test.
        for api, args in [(BACnetClient, ()), (BACnetServer, (3000,))]:
            for value in (b"\x01" + bytes(15), bytes(15) + b"\x01",
                          bytes.fromhex("8e62ac46d7084226913776a32b619315")):
                api.sc(*args, hub="wss://localhost:1", vmac=b"\x02\0\0\0\0\2",
                       device_uuid=value, **CREDENTIALS)

    def test_credentials_still_precede_uuid_validation(self):
        for api, args in [(BACnetClient, ()), (BACnetServer, (3000,))]:
            for empty in ("ca_cert", "client_cert", "client_key"):
                with self.subTest(api=api.__name__, empty=empty), \
                        self.assertRaisesRegex(ValueError, f"^{empty} "):
                    api.sc(*args, hub="wss://localhost:1", vmac=b"\x02\0\0\0\0\2",
                           device_uuid=bytes(16), **(CREDENTIALS | {empty: ""}))


if __name__ == "__main__":
    unittest.main()

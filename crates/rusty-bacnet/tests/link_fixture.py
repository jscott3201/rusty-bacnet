"""Each link's constructor with the least it takes, for what holds on every link."""
import functools

REQUIRED = {
    "bip": {},
    "ipv6": {"interface": "::"},
    "sc": {"hub": "wss://localhost:1", "vmac": b"\x02\0\0\0\0\x01", "device_uuid": b"u" * 16,
           "ca_cert": "/no/ca", "client_cert": "/no/cert", "client_key": "/no/key"},
    "mstp": {"serial_port": "/no/port"},
}


def on_link(cls, link):
    """`cls`'s constructor for `link`, its required keywords given: they name
    files, a port and a hub that aren't there, so nothing can start."""
    return functools.partial(getattr(cls, link), **REQUIRED[link])

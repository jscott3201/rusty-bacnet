# Our client and node against the C bacnet-stack

A manual check (#3263). Our tests run our client against our own server, which
proposes a window of one for an answer in segments. So a fault that needs a
larger window stayed hidden until a real device showed it (#3256). This check
runs the client, alone and in a node, against another BACnet stack: the example
server of the [C bacnet-stack](https://github.com/bacnet-stack/bacnet-stack),
which proposes a window of 32.

```sh
bash scripts/interop/bacnet-stack/run.sh
```

It runs on Linux and macOS, and needs git, CMake, a C compiler, Python 3, this
repository's Rust toolchain, and access to GitHub. On GitHub, start the
workflow "Interop with the C bacnet-stack" by hand; nothing else starts it, and
it is no part of `CI OK` or `Native OK`.

The script

1. makes a folder of its own, fetches the pinned commit into it, and stops if
   what it fetched is not that commit;
2. builds the server there, and the probe in this repository's `target/`;
3. starts the server as Device 1234 on a free port, on loopback only;
4. runs the probe, which prints one line for each case;
5. stops the server and removes the folder, also after a failure or Ctrl-C.

It exits with a status other than 0 when a case fails.

## What it checks

Each case runs four times: for a client alone and for a node's client, each
with a maximum APDU of 480 and of 1,476 octets.

| Case | Values | Datagrams |
| --- | --- | --- |
| Object list, with ReadProperty | As many objects as the server says it has, each once | Answer in segments |
| ReadPropertyMultiple of 100 objects | Two values for each object, where they were asked for | Answer in segments; at 480 octets the request too |
| ReadPropertyMultiple of 200 objects | The same | Request and answer in segments |
| Confirmed COV on an Analog Value | The notification that starts the subscription, then the one of a value the probe writes | Each notification acknowledged once, before the next |

The values alone would pass with the fault of #3256, five seconds late. So the
probe puts a relay between the two ends, which notes each datagram, and walks
them in their order (`exchange.rs`). In a segmented message, the first segment,
the last of each window and the final one must each be acknowledged before
another segment comes. No datagram may come twice, and none that doesn't belong
to the exchange. The case also fails if the server proposes a window of one,
since it would show nothing then.

Not covered: a request or a notification in segments from the peer to us. This
stack doesn't send those.

## The peer

The commit is `d34782cc03c97a3fbccb47f103f8edfa25f4244f` of 2025-11-18, on the
branch `feature/bacnet-segementation-for-large-replies`. As of December 2026
neither `master` nor release 1.8.0 can send an answer in segments. When one can,
move the pin there. If the commit can no longer be fetched, say so on #3263.

Nothing of that stack is in this repository, linked to our crates or shipped
with them. The script fetches it when it runs, builds it as a program of its
own, talks to it over UDP and deletes it. Its core is under GPL-2.0-or-later
with the GCC exception and its examples, the server among them, under MIT; a
few files have other terms. Its `license/` folder holds the texts.

## Credit

The idea and a first version, against BACnet4J, are by Andrew Rodgers, ACE IoT
Solutions:
[`scripts/interop/bacnet4j`](https://github.com/ACE-IoT-Solutions/rusty-bacnet/tree/d68d876af87f3fd23199ec80200a7b2293bc06bf/scripts/interop/bacnet4j)
in their fork. The walk over the segments in `exchange.rs` follows its
`trace.py`.

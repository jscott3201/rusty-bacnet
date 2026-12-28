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
2. builds the server there, with one setting changed (see [The peer](#the-peer)),
   and the probe in this repository's `target/`;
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
| ReadPropertyMultiple of 500 objects | The same | Request and answer in segments; at 480 octets the answer fills a window |
| Confirmed COV on an Analog Value | The notification that starts the subscription, then the one of a value the probe writes | Each notification acknowledged once, before the next |

Of the values of a ReadPropertyMultiple, each present value must be a Real and
each name one that no other object has. The first, the middle and the last object
are then read again, one property at a time, and must say the same.

The values alone would pass with the fault of #3256, five seconds late. So the
probe puts a relay between the two ends, which notes each datagram, and walks
them in their order (`exchange.rs`). In a segmented message, the first segment,
the last of each window and the final one must each be acknowledged before
another segment comes. No datagram may come twice, and none that doesn't belong
to the exchange. A read also fails when it takes longer than 2 seconds, since
an acknowledgement just before the server's timer passes shows in the time only.

A case also fails when it would show nothing: when the server proposes a window
of one, and when the answer with 500 objects fills no window at 480 octets.

Not covered: a request or a notification in segments from the peer to us. This
stack doesn't send those.

## Recorded runs

On 2026-12-28, on macOS 27.4 (arm64), of commit
`f0194a24449a76e6bbd7b1183f34bb83d5857eb3` of this repository, exit status 0:

```text
peer: DEVICE,1234, BACnet Stack at SourceForge, GNU, 1.5.0.rc1, PROTOCOL_REVISION Unsigned(24)
ok     client  480 octets, object list: 615 of 615 objects in 1.5ms; request whole, answer in 7 segments, window proposed 32, acknowledged [0, 6]
ok     client  480 octets, ReadPropertyMultiple of 100 objects: 200 of 200 values in 1.6ms; request in 3 segments, answer in 8 segments, window proposed 32, acknowledged [0, 7]
ok     client  480 octets, ReadPropertyMultiple of 200 objects: 400 of 400 values in 1.4ms; request in 5 segments, answer in 17 segments, window proposed 32, acknowledged [0, 16]
ok     client  480 octets, confirmed COV: notified of 0 and, once written, 10; each acknowledged once, before the next
ok     node    480 octets, object list: 615 of 615 objects in 481.5µs; request whole, answer in 7 segments, window proposed 32, acknowledged [0, 6]
ok     node    480 octets, ReadPropertyMultiple of 100 objects: 200 of 200 values in 842.8µs; request in 3 segments, answer in 8 segments, window proposed 32, acknowledged [0, 7]
ok     node    480 octets, ReadPropertyMultiple of 200 objects: 400 of 400 values in 1.4ms; request in 5 segments, answer in 17 segments, window proposed 32, acknowledged [0, 16]
ok     node    480 octets, confirmed COV: notified of 10 and, once written, 20; each acknowledged once, before the next
ok     client 1476 octets, object list: 615 of 615 objects in 411.9µs; request whole, answer in 3 segments, window proposed 32, acknowledged [0, 2]
ok     client 1476 octets, ReadPropertyMultiple of 100 objects: 200 of 200 values in 518.7µs; request whole, answer in 3 segments, window proposed 32, acknowledged [0, 2]
ok     client 1476 octets, ReadPropertyMultiple of 200 objects: 400 of 400 values in 947.8µs; request in 2 segments, answer in 6 segments, window proposed 32, acknowledged [0, 5]
ok     client 1476 octets, confirmed COV: notified of 20 and, once written, 30; each acknowledged once, before the next
ok     node   1476 octets, object list: 615 of 615 objects in 415.2µs; request whole, answer in 3 segments, window proposed 32, acknowledged [0, 2]
ok     node   1476 octets, ReadPropertyMultiple of 100 objects: 200 of 200 values in 556.9µs; request whole, answer in 3 segments, window proposed 32, acknowledged [0, 2]
ok     node   1476 octets, ReadPropertyMultiple of 200 objects: 400 of 400 values in 993.5µs; request in 2 segments, answer in 6 segments, window proposed 32, acknowledged [0, 5]
ok     node   1476 octets, confirmed COV: notified of 30 and, once written, 40; each acknowledged once, before the next
```

"Acknowledged" lists the segments of the answer that our end acknowledged:
here the first and the final one, since no answer fills the window of 32.

The same commit gave the same segments and acknowledgements on Linux the same
day (Debian 13, arm64, in a container), each read within 3 ms.

Two runs with a fault put into the client on purpose, both with exit status 1:

- Without the change for #3256, all 12 reads failed and the 4 COV cases passed.
  Each read got its values whole, after 5.0 s:

  ```text
  FAILED client  480 octets, object list: answer: segment 0 came again, not yet acknowledged (615 of 615 objects in 5.0s)
  ```

- Without the acknowledgement of a confirmed notification, the 4 COV cases
  failed and the 12 reads passed:

  ```text
  FAILED client  480 octets, confirmed COV: 0 came after 0, written was 10; notification 6 came again, not yet acknowledged
  ```

These runs show the exchanges above between this client and that server, and
nothing beyond them.

## The peer

The commit is `d34782cc03c97a3fbccb47f103f8edfa25f4244f` of 2025-11-18, on the
branch `feature/bacnet-segementation-for-large-replies`. As of December 2026
neither `master` nor release 1.8.0 can send an answer in segments. When one can,
move the pin there. If the commit can no longer be fetched, say so on #3263.

This is not that commit's default build. Besides turning segments on, the script
sets `BACNET_MAX_SEGMENTS_ACCEPTED` to 64, in place of 32. An answer of 32
segments ends before the first window after segment 0 is full, so with the
default no case could show the acknowledgement at the end of a window. The
window the server proposes stays 32.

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

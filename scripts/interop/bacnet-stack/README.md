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
`f9e04f0fd64165f993ffcfe0dffe53bcf7e142a9` of this repository, exit status 0:

```text
peer: DEVICE,1234, BACnet Stack at SourceForge, GNU, 1.5.0.rc1, PROTOCOL_REVISION Unsigned(24)
ok     client  480 octets, object list: 615 of 615 objects in 1.7ms; request whole, answer in 7 segments, window proposed 32, acknowledged [0, 6]
ok     client  480 octets, ReadPropertyMultiple of 100 objects: 200 of 200 values in 4.8ms; request in 3 segments, answer in 8 segments, window proposed 32, acknowledged [0, 7]
ok     client  480 octets, ReadPropertyMultiple of 200 objects: 400 of 400 values in 5.5ms; request in 5 segments, answer in 17 segments, window proposed 32, acknowledged [0, 16]
ok     client  480 octets, ReadPropertyMultiple of 500 objects: 1000 of 1000 values in 11.9ms; request in 12 segments, answer in 41 segments, window proposed 32, acknowledged [0, 32, 40]
ok     client  480 octets, confirmed COV: notified of 0 and, once written, 10; each acknowledged once, before the next
ok     node    480 octets, object list: 615 of 615 objects in 1.4ms; request whole, answer in 7 segments, window proposed 32, acknowledged [0, 6]
ok     node    480 octets, ReadPropertyMultiple of 100 objects: 200 of 200 values in 4.3ms; request in 3 segments, answer in 8 segments, window proposed 32, acknowledged [0, 7]
ok     node    480 octets, ReadPropertyMultiple of 200 objects: 400 of 400 values in 5.9ms; request in 5 segments, answer in 17 segments, window proposed 32, acknowledged [0, 16]
ok     node    480 octets, ReadPropertyMultiple of 500 objects: 1000 of 1000 values in 12.1ms; request in 12 segments, answer in 41 segments, window proposed 32, acknowledged [0, 32, 40]
ok     node    480 octets, confirmed COV: notified of 10 and, once written, 20; each acknowledged once, before the next
ok     client 1476 octets, object list: 615 of 615 objects in 2.2ms; request whole, answer in 3 segments, window proposed 32, acknowledged [0, 2]
ok     client 1476 octets, ReadPropertyMultiple of 100 objects: 200 of 200 values in 3.1ms; request whole, answer in 3 segments, window proposed 32, acknowledged [0, 2]
ok     client 1476 octets, ReadPropertyMultiple of 200 objects: 400 of 400 values in 5.1ms; request in 2 segments, answer in 6 segments, window proposed 32, acknowledged [0, 5]
ok     client 1476 octets, ReadPropertyMultiple of 500 objects: 1000 of 1000 values in 6.9ms; request in 4 segments, answer in 14 segments, window proposed 32, acknowledged [0, 13]
ok     client 1476 octets, confirmed COV: notified of 20 and, once written, 30; each acknowledged once, before the next
ok     node   1476 octets, object list: 615 of 615 objects in 1.8ms; request whole, answer in 3 segments, window proposed 32, acknowledged [0, 2]
ok     node   1476 octets, ReadPropertyMultiple of 100 objects: 200 of 200 values in 3.1ms; request whole, answer in 3 segments, window proposed 32, acknowledged [0, 2]
ok     node   1476 octets, ReadPropertyMultiple of 200 objects: 400 of 400 values in 4.2ms; request in 2 segments, answer in 6 segments, window proposed 32, acknowledged [0, 5]
ok     node   1476 octets, ReadPropertyMultiple of 500 objects: 1000 of 1000 values in 9.4ms; request in 4 segments, answer in 14 segments, window proposed 32, acknowledged [0, 13]
ok     node   1476 octets, confirmed COV: notified of 30 and, once written, 40; each acknowledged once, before the next
```

"Acknowledged" lists the segments of the answer that our end acknowledged: the
first and the final one, and segment 32, where the only answer long enough
fills a window of 32.

The same commit gave the same segments and acknowledgements on Linux the same
day (Debian 13, arm64, in a container), each read within 0.1 s.

Five runs with a fault put in on purpose, each with exit status 1 and with one
of its lines here. The one without the acknowledgement at the end of a window is
of the commit above. The other four are of
`b91a180aef50cb7344a5be8bd5f8784ca08e236e`, which built the server with a limit
of 64 segments in place of 44:

- The client without the change for #3256: all 16 reads failed and the 4 COV
  cases passed. Each read still got its values whole, after 5.0 s.

  ```text
  FAILED client  480 octets, object list: 615 of 615 objects in 5.0s, more than 2s; answer: segment 0 came again, not yet acknowledged
  ```

- The client without the acknowledgement at the end of a window: the 2 reads of
  500 objects at 480 octets failed and the other 18 cases passed.

  ```text
  FAILED client  480 octets, ReadPropertyMultiple of 500 objects: 1000 of 1000 values in 10.0s, more than 2s; answer: segment 1 came before segment 32 was acknowledged
  ```

- The client without the acknowledgement of a confirmed notification: the 4 COV
  cases failed and the 16 reads passed.

  ```text
  FAILED client  480 octets, confirmed COV: 0 came after 0, written was 10; notification 8 came again, not yet acknowledged
  ```

- The client with its first acknowledgement 3 s late, before the server's timer
  passes: all 16 reads failed, by their time only.

  ```text
  FAILED client  480 octets, object list: 615 of 615 objects in 3.0s, more than 2s (request whole, answer in 7 segments, window proposed 32, acknowledged [0, 6])
  ```

- The probe sending one more acknowledgement 50 ms after the last notification:
  the 4 COV cases failed.

  ```text
  FAILED client  480 octets, confirmed COV: notification 7 wasn't due (notified of 0 and, once written, 10)
  ```

These runs show the exchanges above between this client and that server, and
nothing beyond them.

## The peer

The commit is `d34782cc03c97a3fbccb47f103f8edfa25f4244f` of 2025-11-18, on the
branch `feature/bacnet-segementation-for-large-replies`. As of December 2026
neither `master` nor release 1.8.0 can send an answer in segments. When one can,
move the pin there. If the commit can no longer be fetched, say so on #3263.

This is not that commit's default build. Besides turning segments on, the script
sets `BACNET_MAX_SEGMENTS_ACCEPTED` to 44, in place of 32. An answer of 32
segments ends before the first window after segment 0 is full, so with the
default no case could show the acknowledgement at the end of a window. The
window the server proposes stays 32.

Why 44: the largest answer here has 41 segments, and the server's buffer for an
answer grows with the setting, by 1,476 octets for each segment. Where it
answers a ReadPropertyMultiple it holds the size of that buffer in 16 bits.
With 44 the size is 64,970 octets, which fits; from 45 on it doesn't, and the
server would take its buffer for a much smaller one.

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

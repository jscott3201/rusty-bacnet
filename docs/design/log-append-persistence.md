# Design: append-only persistence for the Audit Log and the trend and event logs (#2921 part 2)

Status: **proposed** (2026-12-11). Three questions in §13.2 are the
maintainer's; the rest is decided at lead level in §13.1. Part 1 of #2921,
the one durable publish (`bacnet_types::durable`), merged as #3045. Line
references are to dev at `40b757f9d`; paths without a crate are in
`crates/bacnet-objects/src/`. BACnet references are clause numbers in
ANSI/ASHRAE 135-2020. Nothing here was built or measured: every cost figure
in §3 is computed from the code, and the first PR measures them.

## 1. Summary

A durable log saves itself by writing its whole state again. The Audit Log
does that for every batch of records it takes. The other three logs (Trend
Log, Event Log, Trend Log Multiple) do it on a cadence, and copy every
record under the database write guard first. Both costs grow with the size
of the log, not with what changed.

This note proposes that a log keeps **an image and a journal**. The image
is today's two-slot snapshot file, almost unchanged. The journal is a
third file of small transactions appended since the image: a record added,
a record replaced, a purge, a change of state. A restart reads the image
and replays the journal. When the journal has grown as large as the image,
the writer thread folds it into a new image (a *checkpoint*) and starts an
empty journal. It does this from storage alone: it loads, replays and
saves, as a restart does. The guard is not taken and no record in memory
is copied.

Under the guard a log then hands its writer only the records it just took,
already encoded. The octets written per record fall from the size of the
log to the record plus about 30 octets of framing, and as much again for
its share of the next checkpoint.

What the user sees: a third file, `<path>.journal`; the same loss window
for the trend and event logs (100 records or 60 seconds, #1541); the same
promise for the Audit Log (a record is served, and a confirmed
notification acknowledged, only once it is in storage); and new storage
traits for applications that bring their own backend.

## 2. What exists today

**Audit Log.** `AuditLogObject` (`audit.rs:126`) keeps its records in a
`VecDeque` (`audit.rs:136`). Every change builds the whole next state as an
`AuditLogSnapshot` and commits it:

| Step | Where | Cost for N resident records |
|---|---|---|
| Copy the state | `current_snapshot`, `audit.rs:339-350` | N record clones, each with its heap parts; the receipts too |
| Look for the record a notification completes | `matching_record_index`, `audit/notification.rs:283` | a scan from the newest record; all N when nothing matches |
| Drop the oldest when full | `append_record`, `audit.rs:380` (`Vec::remove(0)`) | a move of N - 1 records |
| Check the state | `validate_snapshot` to `codec::check`, `audit/persistence/codec.rs:379`, `:439` | N records encoded to measure them |
| Encode the slot, on the writer thread | `encode_slot`, `audit/persistence/codec.rs:80-137` | `check` again (`:81`), then N records encoded, one CRC-32 |
| Write the slot | `FileAuditLogPersistence::commit`, `audit/persistence.rs:177-216` | truncate, write and `sync_all` the whole slot |
| Take the state | `apply_snapshot`, `audit/staging.rs:162-176` | the old N records are freed; N more clones if the writer still holds its `Arc` |

The first four rows run under the database guard. The server stages a
notification batch (`stage_notification_batch`, `audit/staging.rs:287`),
drops the guard, awaits the commit and takes the state under the guard
again, so the file write itself is off the guard. An application's
`add_record` (`audit.rs:237`) and a write nobody staged wait for the write
where they are (`commit_and_apply`, `audit/staging.rs:154`). One commit is
staged at a time; a second batch gets `Busy` and waits.

**Trend Log, Event Log, Trend Log Multiple.** `LogRecordBuffer`
(`log_buffer.rs:288`) holds a `VecDeque` and computes a record's number
from Total_Record_Count. `LogStore::queue` (`log_persistence/store.rs:313`)
copies every record (`LogState::snapshot`, `store.rs:99-118`, the clone at
`:108`) under the guard and hands the copy to the writer thread, which
checks it, encodes it and writes one slot (`log_persistence/file.rs:103-140`).
It runs when 100 records have landed since the last commit
(`commit_if_counted`, `store.rs:447`), on the once-a-second pass when 60
seconds have passed and anything changed (`commit_if_interval`,
`store.rs:464`), and at stop or drop.

**Storage.** Both families write `<path>.slot0` and `<path>.slot1` in turn,
by generation parity; each slot is a header, a payload and a CRC-32. The
formats are public (`snapshot::audit_log`, `snapshot::log`, #2047) for
applications that keep them in storage of their own through
`AuditLogPersistence` (`audit/persistence.rs:61`) or `LogPersistence<R>`
(`log_persistence.rs:228`). Without std a save runs on the caller's thread
(`durable/inline.rs`).

**Four things the issue states that the code does not bear out:**

1. The resident buffers are already rings. `remove(0)` is on the
   snapshot's `Vec`, which exists only because the Audit Log builds each
   next state whole.
2. Finding a record by sequence number is already computed in all four
   logs (#1536; `log_buffer.rs:487-496`; the Audit Log's ReadRange
   computes then checks, `audit.rs:98-107`). The one linear scan left is
   the Audit Log's match of a notification against stored records.
3. The Audit Log is not append-only. A notification from the other side
   of an operation is merged into the stored record
   (`apply_notification_batch`, `audit/notification.rs:178`), so a
   journal needs a "replace record" entry.
4. "Every 100 records" understates the slow case. A log that takes a
   record every 15 minutes meets the 60-second rule after each one, so it
   writes its whole image per record (§3).

## 3. Current cost

All figures are **computed** from the code and the encodings. None is
measured: the benchmarks have no durable log (`benchmarks/benches/read_range.rs`
builds a Trend Log without storage, and `stress-test` has no log scenario).

**Record sizes used.** A Trend Log record holding a REAL with status flags
encodes to 22 octets (timestamp 12, datum 7, flags 3) and takes 4 more as a
length in the slot: 26. In memory it is about 48 bytes (estimated from the
field types of `BACnetLogRecord`). An Audit Log record for a property write
with both timestamps and both values encodes to roughly 80 to 140 octets and
takes 12 more in the slot (sequence number and length).

**Octets written and synchronized per appended record:**

| Log | Size | Today | Why |
|---|---|---|---|
| Audit Log | 100 records | about 10 kB | whole slot per batch |
| Audit Log | 10,000 records (the cap) | 0.9 to 1.5 MB | whole slot per batch; up to the 64 MiB slot cap with large records |
| Trend Log, a record a second or faster | 100,000 records | about 26 kB | a 2.6 MB slot every 100 records |
| Trend Log, a record every 15 minutes | 10,000 records | 260 kB | the 60-second rule fires after each record |
| Trend Log, a record every 15 minutes | 100,000 records | 2.6 MB | same |
| Trend Log at the largest durable Buffer_Size | 828,251 records | 21.5 MB per commit | `max_buffer_size`, `log_persistence/codec.rs:125` |

A site with 500 trend logs of 10,000 records each, sampling every 15
minutes, hands its storage about 12.5 GB a day (500 x 96 x 260 kB). An
Audit Log at its cap taking one record a second writes about 80 to 130 GB
a day. The records themselves come to about 2.5 MB and 12 MB a day.

**Guard hold.** For the three logs it is one copy of the buffer:
proportional to N, about 4.8 MB allocated and filled for 100,000 REAL
records, which should be a few milliseconds, and about 40 MB at the cap.
Records of an Event Log or a Trend Log Multiple own heap data, so each clone
allocates. For the Audit Log, per batch, it is N clones with their heap
parts, a move of N - 1 records, a scan of N and N encodes.

**Allocation per append.** Audit Log: one `Vec` of N records plus each
record's strings and value octets (two to four allocations a record), the
same number freed when the state is taken, and one buffer of the slot's
size on the writer thread. The three logs: nothing per record; at a commit
one `Vec` of N records and one buffer of the slot's size.

**How the change is measured (PR 1).** A Criterion suite
`benchmarks/benches/log_persistence.rs` over the in-memory test storage
times the append that triggers a commit, for each family at 1,000, 10,000
and 100,000 records (the guard hold), and the Audit Log's stage and finish
of a batch at 100, 1,000 and 10,000. A counting storage wrapper gives
**octets handed to storage per record** exactly; a unit test asserts it
under a ceiling, so a regression fails CI without a timing. A new
`stress-test logs` scenario runs file-backed logs under a ReadProperty
load and reports records a second, the read latency's p99 and maximum,
and octets written, so the guard hold shows on the wire. `Benchmarks.md`
gets the before figures in PR 1 and the after figures in the last PR.

## 4. What the standard constrains

| Rule | Clauses | What the design must keep |
|---|---|---|
| Each record has an implied number: the value Total_Record_Count took when it was added. The count runs since creation and goes from its largest value to 1. ReadRange selects by number | 12.25.14, 12.25.16, 12.64.10, 12.64.12, 15.8; likewise 12.27 and 12.30 | a restart gives every record back under the same number, and the count itself |
| Buffer_Size is the most records held. Where writable, not while Enable is TRUE; what becomes of the records held is the device's choice | 12.25.13, 12.64.9 | a resize is a recorded change of state |
| Record_Count written to zero empties the buffer, restarts Records_Since_Notification and leaves a BUFFER_PURGED record first. The Audit Log's is read-only: nothing on the network resets one | 12.25.15, 12.64.11 | a purge, its status record and the restarted count land together |
| A log with Stop_When_Full stops when one more record would fill it: Enable goes FALSE and a status record says so | 12.25.12 | the record and the Enable change land together |
| A purge is recorded whatever Enable holds, as is every status record of an Audit Log. LOG_INTERRUPTED tells a reader records may be missing across a power failure or reset | 12.25.5, 12.25.14, 12.64.8 | a reopened log appends it |
| BUFFER_READY counts from Last_Notify_Record and Records_Since_Notification against Notification_Threshold | 12.25.17 to 12.25.19, 13.3 | the counts come back in step with the records |
| The Audit Log combines the source's and the target's notification of one operation into one record | 12.64 | a stored record can change after it was written |

LOG_INTERRUPTED is the standard's only word on durability: it allows loss
and asks that it be marked. File formats, sync rules and how much may be
lost are this stack's choices.

## 5. Candidates

### 5.1 (a) A journal beside the two-slot image

The slots keep their format. A third file holds transactions appended
since the newest image. Start reads the image and replays the journal; a
checkpoint writes a new image to the other slot and replaces the journal
with an empty one. Nothing is written when a full ring drops its oldest
record: replay pushes each appended record and drops the oldest past
Buffer_Size, as the live log does, and the octets leave the disk at the
next checkpoint. Purge, resize and Stop_When_Full are small entries. The
new crash states are a torn journal tail and a crash between the image
write and the journal's replacement. §6 gives the detail.

### 5.2 (b) A ring of fixed-size segments

Records go to `<path>.seg.<n>` files of K records each, appended with a
checksum per record. A small two-slot head file holds the settings and
counts. The oldest segment is deleted once every record in it has left
the ring, so nothing is ever rewritten: about half the wear of (a).

The costs are in the states. The ring drops a segment at a time, so the
disk holds up to K records the log no longer serves, and a log smaller
than two segments never deletes one. An Audit Log merge may land on a
record in a sealed segment, so the active segment needs "amend" entries
that replay applies across files. A crash can leave the active segment
torn, a segment created or deleted without a durable directory entry, a
middle segment missing, or segments left over after a purge or a shrink;
each needs a rule for what is served. A site with 500 logs has thousands
of files and a directory sync at each rollover. The head file still needs
frequent small rewrites for the BUFFER_READY counts, or a journal of its
own.

### 5.3 (c) The image format, with shared immutable chunks

Memory holds the records as `Arc<[R]>` chunks of 256 plus a mutable tail.
A snapshot clones the chunk pointers and the tail, and the writer encodes
and writes off the guard as today. The guard hold falls to about N / 256
pointer clones, which fixes problem 2. Nothing changes on disk: no
migration, no new crash state, and the whole slot is still written per
commit, and per batch on the Audit Log, so problem 1 stays. `records()`
and `AuditLogStorage::retained_records()` return `&VecDeque` today
(`audit.rs:108`, `:249`), so public types change, and an Audit Log merge
copies a chunk.

### 5.4 Comparison

| | (a) journal | (b) segments | (c) shared chunks |
|---|---|---|---|
| Octets per record (trend, 100,000 records, slow log) | about 100 | about 50 | 2.6 MB |
| Octets per record (Audit Log at its cap) | about 280 | about 140 | about 1 MB |
| Guard hold | new records only | new records only | N / 256 pointers |
| Disk, in images | 3 | 1 + one segment | 2 |
| Files per log | 3 | N / K + 2 | 2 |
| New crash states | 2 | 4 or more | 0 |
| Format change | one new file; the image's version number | all new | none |
| In-memory structure | unchanged | unchanged | new |
| Fixes #2921's two problems | both | both | the second only |

The per-record figures are octets handed to the operating system; a
record synchronized on its own wears a whole block in (a) and (b) alike
(§8).

## 6. The recommended design: image and journal

### 6.1 Files

| File | Content | Written |
|---|---|---|
| `<path>.slot0`, `<path>.slot1` | the image: today's slot format at a new schema version (§6.7) | at a checkpoint, to the slot that does not hold the newest valid image |
| `<path>.journal` | a header and transactions | appended; replaced whole after a checkpoint |
| `<path>.journal.damaged` | a journal set aside at start (§6.6) | rarely; one file, replaced by the next one |

The image's `generation` becomes the number of the last transaction folded
into it. Slots are therefore no longer chosen by parity: two checkpoints'
generations may have the same parity, and parity would then overwrite the
newest image. The writer writes the slot it did not last load or write.
Loading still takes the valid slot with the higher generation
(`snapshot::log::newest`, `snapshot::audit_log::newest`).

### 6.2 The journal format

Every integer is big-endian, as in the slots.

**Header, 26 octets:** the tag `RBLOGJ01`; a version (1); the object
identifier; the *base generation*, which is the generation of the image
the journal follows; a CRC-32 of those 22 octets.

**Transaction:** a four-octet length, a body, and a CRC-32 over the length
and the body. The body is the transaction's number (eight octets, one more
than the one before, the first being the base generation plus one) and one
or more entries. A transaction is the unit of atomicity: replay applies all
of its entries or none.

| Entry | Payload | Used by |
|---|---|---|
| Append | sequence number, length, the record's Clause 21 encoding (as in the image) | every log |
| Replace | sequence number, length, the record | Audit Log merges only; refused in the other families |
| Purge | none: every resident record goes, the count stays | Record_Count = 0, `AuditLogObject::purge` |
| State | the fixed fields: Buffer_Size, Enable, Stop_When_Full, Total_Record_Count, Last_Notify_Record, the Records_Since_Notification base, Notification_Threshold | any change to them |
| Settings | everything else the image holds outside the records, as the image encodes it | a written setting or Description |
| Receipt | one completed confirmed receipt | Audit Log, confirmed batches |

Examples. A sample: one transaction, one Append. A Stop_When_Full stop:
Append (the LOG_DISABLED record) and State (Enable FALSE). A purge: Purge,
Append (the BUFFER_PURGED record) and State (the count restarted). A
confirmed Audit notification of three operations, one completing a stored
record: two Appends, one Replace and one Receipt. A BUFFER_READY report:
State. A log with Buffer_Size 0 that only counts: State.

**Caps.** A transaction is at most 4 MiB; a record at most 1 MiB, as in the
slots (`MAX_ELEMENT_BYTES`, `MAX_RECORD_BYTES`). A journal is at most its
family's slot cap plus one transaction.

**Integrity.** One CRC-32 per transaction, the same function as the slots
(`durable::crc32`). It detects accidents: a torn write, a flipped bit. It
is not tamper evidence, and neither is today's slot checksum: someone who
can write the files can write a matching checksum. A keyed or chained
digest for the Audit Log is a separate design (§13.1, decision 9).

### 6.3 Start

1. Choose the image as today; a damaged slot falls back to the other.
2. Read the journal, capped by its size from metadata and by a bounded
   read. An unknown version, or another object's header, refuses the
   load, as it does for a slot.
3. If the base generation is above the image's (the newest image was
   damaged and the older one chosen), the journal cannot be applied. It is
   set aside and the load carries on from the image, with a warning.
4. Otherwise replay. A transaction numbered at or below the image's
   generation is skipped: the image holds it. Each later one must pass its
   length, checksum and number, and each entry must fit the state (an
   Append carries the next number; a Replace names a resident Audit
   notification; a State keeps the invariants `codec::validate` and
   `codec::check` enforce). The first failure ends replay there.
5. If replay ended before the end of the file, the recovered state is
   checkpointed at once, so nothing is ever appended after bad octets. A
   file that just ends inside its last transaction (a torn tail) needs no
   more. When whole-looking octets follow the failure, the old journal is
   kept as `.journal.damaged` and a warning gives the octets not applied.
6. The log reopens as today: Buffer_Size fitted (`fit_to_buffer_size`,
   `log_persistence/store.rs:375`) and LOG_INTERRUPTED owed; that record
   is the first new transaction.

One function applies an entry to a snapshot. Replay uses it, and the live
log's buffer is tested against it (§12), so the two cannot drift on which
record an Append pushes out or what a smaller Buffer_Size drops.

### 6.4 Checkpoint and resync

The writer thread checkpoints when the journal reaches the larger of 64
KiB and the size of the image at the last checkpoint (question 2 in
§13.2). Between appends it:

1. loads and replays as §6.3 does, from storage;
2. encodes the result at the last transaction's number and writes it to
   the other slot, with `sync_all`, and a directory sync for a new slot;
3. publishes an empty journal based on that generation, through
   `bacnet_types::durable::publish`.

Appends that arrive meanwhile wait in the writer's queue. The guard is not
taken and the records in memory are not read. The checkpoint holds N
decoded records and their octets on the writer thread while it runs: the
memory a commit holds today, once per image's worth of appends. It also
re-checks every stored record, which the files do not get today.

**Resync.** Two rare paths still write an image from memory, copied under
the guard as today:

- **An append fails.** The backend must leave the journal as it was, or
  refuse every later append. The store then counts the log as changed, as
  it does after a failed commit now (`store.rs:141-145`), and the next
  pass checkpoints the served state.
- **A staged change is dropped** because its request never made the write
  (`drop_staged_write`, `audit/staging.rs:209`). Storage holds a
  transaction the log never served; it is put back with a checkpoint of
  the served state, as it is put back with a snapshot today.

### 6.5 What a restart reads after a crash

| Crash point | Files | Restart reads |
|---|---|---|
| During an append | journal ends inside a transaction | the image plus every whole transaction; the torn one is gone; checkpoint at start |
| After an append's write, before its sync | the tail may or may not be there | as above, or everything; never part of a transaction |
| During the image write of a checkpoint | the other slot is torn; the old image and the journal are whole | old image + journal: nothing lost |
| After the image, before the journal is replaced | new image at generation g; journal still based on the older one | new image; every transaction in the journal is at or below g and is skipped |
| After the rename of the new journal, before the directory sync | either journal may be seen | the new image either way: the old journal is skipped whole, the new one is empty |
| During a temp-file write of the new journal | a `.tmp` leftover, the old journal in place | as the row above; the leftover is never read as a journal |
| An append fails with an I/O error | the journal as before the append, or a store that refuses appends | the state before it; the running log resyncs with a checkpoint (§6.4) |
| First start on a 0.16 image | two old slots, no journal | the image; a journal is created at the first append |
| Newest image damaged later (media) | older image, journal based past it | the older image only; the journal is set aside; a warning |

In every row the served records keep their numbers, and
Total_Record_Count, the BUFFER_READY counts and the records come from the
same transaction, because a State entry travels with the Append that
caused it.

### 6.6 A hostile or damaged journal

The file is an input. The journal follows the slot decoders' rules
(`log_persistence/codec.rs:418-487`) and gets a fuzz target beside
`log_restore` and `audit_restore`:

- the read is capped before it starts; no allocation is sized by a field
  of the file, and lists grow as elements decode;
- every length is checked against what is left and against its cap;
- records go through the decoders the slots use, with their depth limits;
- replay never holds more records than Buffer_Size, which
  `check_buffer_size` bounds;
- an unknown entry, a Replace in a family without one, or a number out of
  order ends replay as damage; nothing panics or indexes unchecked;
- replay is linear in the journal: records are found by computed position.

### 6.7 Migration

`snapshot.rs:59` promises that a later release loads what an earlier one
wrote, and that a file an older release cannot read is refused, never
loaded in part. Both hold:

- **Forward.** A build with the journal reads every slot version read
  today. Its first checkpoint writes the image at a new schema version
  (log 4, Audit Log 5) whose octets differ only in the version.
- **Back.** A 0.16 build refuses that version as `UnknownVersion`. This is
  why it is bumped: an old build that read the image and ignored the
  journal would serve stale records and then overwrite a slot.
- **No dual format.** No setting keeps image-only files, and there is no
  converter. The old traits and file backends are removed.

The changelog must say: the files upgrade in place at the first start and
0.16 cannot read them afterwards; `<path>.journal` now belongs to the log
and is backed up and restored with the two slots, with the server
stopped; deleting all three starts the log afresh; `slot_paths()` becomes
`paths()`; and an application with its own `LogPersistence` or
`AuditLogPersistence` moves to `LogStorage` (§9), with a migration
fragment showing a minimal implementation.

## 7. In memory

**The rings stay.** `LogRecordBuffer` and the Audit Log's `VecDeque` are
kept. Shared chunks (5.3) are not needed: outside the resync paths of
§6.4, nothing snapshots the records from memory. Sequence lookup stays
computed.

**The Audit Log builds a delta, not a state.** Under the guard a batch
becomes a list of entries computed against the served state, queued as one
transaction. Once that is durable the same entries are applied to the
ring: `push_back`, `pop_front` when full, or a replacement in place. The
clone, the `remove(0)`, the whole-state check and the whole-state encode
go. A new record is checked and encoded once (`validate_record`,
`audit/persistence.rs:310`, already encodes it), and those octets are the
Append's payload. The staged steps of a WritePropertyMultiple (`Step`,
`audit/staging.rs:92-95`) hold their entries where each holds a whole
`Arc<AuditLogSnapshot>` today. `AuditLogSnapshot` remains the image's
type.

**The match index.** `matching_record_index` is replaced by a map from the
coordinates that must be equal (source device, operation, invoke ID,
target device; `notification_identity_matches`,
`audit/notification.rs:297`) to the sequence numbers of the resident
records that carry them. A batch probes the map and runs today's full
comparison on the few candidates. An entry is added on Append and removed
when its record leaves the ring. AuditLogQuery's scan (`audit.rs:493`)
stays: it filters the whole buffer by definition, under the read guard.

**The three logs encode at admission.** `try_add_ordinary`
(`log_lifecycle.rs:155`) already encodes each record once to check it; the
store keeps those octets as the Append's payload. `LogStore::queue`
queues a transaction, and `LogState::snapshot` with its clone
(`store.rs:108`) is left to the resync paths.

**What #2922 should leave alone.** #2922 is about scans over the object
database (the once-a-second sweeps, Who-Has by name, rename, the request
tracker); none of its items is inside a log. The match index is the only
scan removed here. A list of durable logs for the once-a-second pass,
which still visits each one, is #2922's capability-list item.

## 8. The durability contract

**Trend Log, Event Log, Trend Log Multiple.** Memory leads storage, as
today: a record is served as soon as it is admitted.

- Each transaction is written to the journal when the writer thread takes
  it, without a sync, so a record survives the process dying from then.
- The journal is synchronized by `LogCommitCadence`
  (`log_persistence.rs:253`): after `records` records not yet
  synchronized, or `interval` after the first of them, and at stop or
  drop. The defaults stay 100 records and 60 seconds.
- **A power failure can lose** the records since the last sync: at most
  `records` of them or `interval` of time. What survives is a prefix; no
  record is kept after a lost one.
- After such a loss Total_Record_Count comes back lower and the lost
  numbers are given to new records. That is today's behaviour, and the
  LOG_INTERRUPTED record marks the place.
- A written reporting setting or Description is synchronized before the
  write is answered, as today (#1952, #2364), as a Settings entry.

The #1541 decision is not reversed. It chose a cadence so that a fast log
does not touch the disk on every sample, and that holds. What changes is
what a firing writes: the new records, not the log. A slow log still
meets the 60-second rule after each record, and that now costs a block.

**Audit Log.** Storage leads the served state, as today (`durable.rs`,
"Storage leads the served state"). A batch is one transaction,
synchronized before any of its records is served and before a confirmed
notification is acknowledged. **No acknowledged or served record is lost
to a power failure.** The cost is one sync per batch: a block in place of
the whole slot.

The Audit Log should keep this stronger rule, and this note recommends it
as the only rule (question 1 in §13.2):

- The acknowledgement is the source's leave to forget. A record lost
  after its SimpleACK is lost for good.
- Readers page and resume by sequence number (ReadRange, AuditLogQuery's
  start cursor). A log that served record n and lost it gives n to
  another record after the restart. For a trend that is a marked gap; for
  evidence it is two answers to "what was record n".
- The standard treats the Audit Log as the log that is never reset
  (12.64.11).

**Settings.** `LogCommitCadence` on the three logs, a zero turning that
trigger off as now. `set_commit_cadence` on a log without storage is
refused with `Error::InvalidConfig`; today it does nothing
(`trend/durable.rs:80-86`), which the lead rule on settings without
effect (#2886) rules out. The Audit Log gets no sync setting, and the
checkpoint threshold is derived, not set. Python keeps `storage_path` and
gains no keyword; the docstrings that name the slots
(`rusty_bacnet.pyi:9288`) add the journal.

**Wear.** A sync rewrites at least one block. The Audit Log at a record a
second therefore costs about 350 MB a day in blocks (86,400 x 4 KiB) for
about 12 MB of octets; today's figure is 80 to 130 GB. A trend log's 100
records arrive as one or two blocks. Less than a block per sync needs
batching, which is what the cadence is.

## 9. Storage trait, layering and no_std

**One trait for the four logs, in octets:**

```rust
/// Application-owned storage for one log: an image and a journal.
pub trait LogStorage: Send + Sync {
    /// The newest valid image and the journal, as stored.
    fn load(&self, expected: ObjectIdentifier) -> Result<Option<StoredLog>, Error>;
    /// Append framed transactions; `sync` asks that they be durable on return.
    fn append(&self, transactions: &[u8], sync: bool) -> Result<(), Error>;
    /// Store `image`, then replace the journal with `journal` (a header).
    /// A crash between the two must leave the new image readable.
    fn checkpoint(&self, image: &[u8], journal: &[u8]) -> Result<(), Error>;
}
```

It replaces `LogPersistence<R>` and `AuditLogPersistence`, which take a
typed snapshot and can only store it whole. The typed work (encode,
decode, replay, when to checkpoint) stays in the objects; a backend moves
octets. An `append` that fails leaves the journal as it was or refuses
every later one (§6.4). `FileLogStorage` is the std backend and replaces
`FileLogPersistence` and `FileAuditLogPersistence`.

| Part | Where | Needs |
|---|---|---|
| The rings, the match index, the delta | `log_buffer.rs`, `audit/` | `alloc` |
| Journal framing, entries, replay, the checkpoint as a function from octets to octets | new `snapshot/journal.rs`, public beside `snapshot::log` (#2047) | `alloc` |
| `LogStorage`, `StoredLog` | `log_persistence.rs` | `alloc` |
| When to sync and checkpoint; the writer | `log_persistence/store.rs`, `durable/` | `alloc`; a thread with std, inline without (`durable/inline.rs`) |
| `FileLogStorage`: three files, `sync_all`, `bacnet_types::durable::publish` and `sync_parent` | `log_persistence/file.rs` | `std` |

**Firmware.** A device with flash implements `LogStorage` itself: `append`
programs the next free octets of a journal region; `checkpoint` writes
the image to the spare region and erases the journal's. The present
"store this whole snapshot" trait is the one that fights flash. Without
std an append, and a checkpoint, run on the caller's thread under its
guard, as every save does there; the cost per record falls from an image
to a record plus its share of a checkpoint.

**Arithmetic and size.** The framing uses fixed-width fields, additions
and comparisons; no new code divides a 64-bit value.
(`log_buffer.rs:546-553` already takes a `u64` remainder by a constant;
the firmware gate will show whether that links a helper.) The firmware
images (`firmware/link`) link logs without storage, so journal code stays
behind the storage constructor and they do not grow: #2532 found 12 KB
linked where nothing could stage. Each PR touching `log_persistence/` or
`audit/` runs `scripts/ci/check-firmware-link.sh`.

## 10. Related work

- **#2546** (a staged request holds the guard for seconds) has the same
  cause: a write costs as much as the object's state. This design applies
  its first option, cost proportional to the write, to the logs, and
  removes the Audit Log's per-step state copies (`audit/staging.rs:460`).
  It leaves #2546's own subjects alone: State_Text and the reporting rows
  (`object_profile/saving.rs`). The staging machinery (`StagedSaves`,
  tickets, waits) is shared and unchanged. Small one-file objects get no
  journal; they are replaced whole through #3045's helper.
- **#1541**'s cadence is kept (§8), and its acceptance remains this
  work's.
- **#2047** (public snapshot codecs): the journal codec joins them.
  **#2406** (a list cut at an element boundary loads short): a transaction
  states its length and is checked whole, so the journal has no such case.

## 11. PR order

| PR | Goal | Size | Tests | Gates beyond the usual |
|---|---|---|---|---|
| **1. Measure** | `benches/log_persistence.rs`; the octets-per-record test with a counting storage; `stress-test logs`; the before figures in `Benchmarks.md` | S, about 400 lines | the octets test asserts today's figures as a ceiling | none: no library code changes |
| **2. Journal codec** | `snapshot/journal.rs`: header, transactions, entries, `replay`, `checkpoint` as octets to octets; a fuzz target `log_journal_restore`. Not yet used | M, about 900 lines with tests | round trips against hand-built octets; every refusal of §6.3 and §6.6; replay equals a model; a cut at every octet of a journal yields a prefix | `fuzz.sh check` and `build`; `check-no-std.sh`; the alloc-only and no-alloc test runs |
| **3. Storage** | `LogStorage`, `StoredLog`, `FileLogStorage`, the in-memory test backend with a third entry, a fault-injecting backend. Not yet used | M, about 700 lines | each row of §6.5 by stopping the backend at that step; start on 0.16 slot fixtures; the damaged-journal file; the cross-target default-features check for the file code | `check-default-features.sh` for Windows and Linux targets |
| **4. The three logs** | `LogStore` queues transactions; cadence means sync; reopen through replay; `LogPersistence<R>` and `FileLogPersistence` removed; `set_commit_cadence` refused without storage; Python docstrings; the upgrade page | L, about 1,200 lines, much of it tests moved | the #1541 acceptance through the journal; live log equals replay under random operations (§12); a purge, a Stop_When_Full stop and a BUFFER_READY report across a restart; the octets test's ceiling drops to record + framing | firmware link; Python suite; `Docs validation`; nextest for cli, mcp, ops and tool |
| **5. The Audit Log** | deltas; the match index; one synchronized transaction per batch; staged steps as entries; `AuditLogPersistence` and `FileAuditLogPersistence` removed | L, about 1,300 lines | every existing staging and receipt test unchanged in what it asserts; a merge across a restart; a batch is all or nothing at every cut; a confirmed batch is not acknowledged before its sync returns; a duplicate confirmed batch after a restart is still a duplicate | firmware link; Python suite; `perf-counts.yml` with `aim=none` if `durable/thread.rs` or `durable/staged.rs` changes, since WriteProperty passes through them; deep review |
| **6. Close out** | the after figures in `Benchmarks.md`; `docs/rust-api.md`, `docs/python-api.md`; the issue's acceptance table | S | none new | `Docs validation` |

PRs 2 and 3 add code nothing calls, so each is green alone and small
enough to review as a parser of hostile input (deep review for 2). PRs 4
and 5 change different object modules and can run as two streams once 3
has merged; both edit the Python stub and `snapshot.rs`, so the second
merges dev before its push. No PR touches the counted request paths (rp,
wp, rpm): the counts harness has no durable log. Each PR that removes
public API carries a `changelog.d` fragment marked Breaking and a
`-migration.md` fragment with the text of §6.7.

## 12. Test strategy

- **One model.** A property test drives a live log and a model with the
  same random operations (records, purges, Enable and Stop_When_Full
  writes, Audit Log resizes and merges, reports). After each step what
  the log serves equals `replay` of what its storage holds. This pins the
  two implementations of "what an entry does" to each other.
- **Every cut.** A restart from each prefix of a journal's octets serves a
  prefix of its transactions, never part of one, and never panics.
- **Every row of §6.5**, by a storage that fails at a named step; 0.16
  slot fixtures for the migration; a journal one octet past its cap is
  refused before it is read.
- **Mutation checks**, reported per PR: removing the checksum compare, the
  transaction-number check, the skip of folded transactions, the sync
  before the Audit Log applies, or the eviction in replay each fails a
  named test.
- Paused time for the cadence; no real sleeps; files only in file tests.

## 13. Decisions

### 13.1 Lead-level (settled here; say so if any should be the maintainer's)

| # | Decision | Reason |
|---|---|---|
| 1 | **Design (a):** a journal beside the image, checkpointed from storage on the writer thread | fixes both problems; keeps the image format, the public codecs and the rings; two new crash states, both simple to state and test; the checkpoint reuses the load path. (b) halves the wear again but adds files, states and amend entries, and could adopt this framing later. (c) leaves the wear where it is |
| 2 | No chunked in-memory structure | nothing snapshots from memory outside the resync paths |
| 3 | One transaction per batch, checked whole | the Audit Log's "records and receipt together" without a commit marker |
| 4 | Record numbers are explicit in Append and Replace | replay checks them; it never infers a number from position |
| 5 | The new journal is published by rename, not truncated in place | #3045's helper already has the failure rules |
| 6 | Old files are read and upgraded in place; old builds refuse the result (§6.7) | the promise published in `snapshot.rs`; refusing old files would break it |
| 7 | The storage traits are replaced outright | greenfield rule |
| 8 | Appends not yet synchronized are still written at once | a process crash loses nothing; only a power failure can |
| 9 | A failed append or a dropped staged change resyncs with an image from memory (§6.4) | rare paths; no inverse entries to design and test |
| 10 | Tamper evidence is out of scope | the checksum is for accidents; a keyed chain over the Audit Log's transactions would fit the framing but needs a key design and its own issue |
| 11 | Two processes on one log are not detected | as today |

### 13.2 Open, for the maintainer

**1. What must the Audit Log have in storage before it serves or
acknowledges a record?**

1. *(Recommended)* Every batch synchronized first; no setting. Nothing
   acknowledged is ever lost; costs one sync (one block) per batch, so the
   rate is bounded by the device's sync rate.
2. That as the default, plus an opt-in bound ("synchronized within T") for
   devices on small flash. Fewer syncs; a power failure can lose
   acknowledged records from the last T, and their numbers are reused.
3. The trend logs' cadence (100 records or 60 seconds) as the default.
   Least wear; up to a minute of evidence can be lost.

**2. How much disk may a log use beyond its image, which sets how often it
checkpoints?**

1. *(Recommended)* A journal up to the size of the image (never under 64
   KiB): three times the image on disk, where today is two; each record is
   written about twice.
2. A journal up to half the image: two and a half times; each record is
   written about three times.
3. A fixed journal cap of 1 MiB: two images plus 1 MiB; small logs gain,
   but a 20 MB log rewrites its image every 1 MiB of records.

**3. Do the trend and event logs keep the #1541 cadence now that a sync is
cheap?**

1. *(Recommended)* Keep 100 records or 60 seconds. No change in what a
   power failure can lose; revisit with PR 1's figures.
2. Tighten the default to 10 records or 10 seconds. A smaller loss window;
   up to ten times the syncs on a fast log.
3. Synchronize every record by default. Nothing lost; a block of wear per
   sample, and each sample waits on the disk in no_std builds.

### Not verified

- **Nothing was measured or built.** §3 is computed; the in-memory record
  size is read from field types, and the Audit Log record size is a
  typical write notification worked by hand.
- **The checkpoint's memory** at the largest Buffer_Size (a 256 MiB slot)
  was not sized; it is the order of a commit's today.
- **Windows:** `sync_all` on an append handle, and holding one open file
  per saving log (it would close when the writer thread ends, 30 seconds
  idle, `durable/thread.rs:21`), were not tried.
- **The match index's key** was read from
  `notification_identity_matches`; a notification without an invoke ID
  was not worked through.
- **Firmware size** of the journal codec, for a device that brings
  storage, was not estimated.
- **"Measurement gaps".** The brief cites a section of that name in the
  project instructions; it was not found. That log persistence is
  unmeasured rests on reading `benchmarks/`.

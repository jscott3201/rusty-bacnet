# Design: append-only persistence for the Audit Log and the trend and event logs (#2921 part 2)

Status: **decided** (2026-12-11): the maintainer's answers are in §12.1,
and a first review's crash-safety findings are worked in (§6.3 to §6.8).
Part 1 of #2921, the one durable publish (`bacnet_types::durable`), merged
as #3045. Line references are to dev at `40b757f9d`; paths without a crate
are in `crates/bacnet-objects/src/`. BACnet references are clause numbers
in ANSI/ASHRAE 135-2020. Nothing here was built when this was written.
The cost figures in §3 were computed from the code; the first PR measured
them, and §3 marks the measured ones. PR 2, the journal codec, is built:
§13 records the octet-level choices it made. PR 3, the storage, is built:
§9 is its trait as built, and §14 records the choices behind it. PR 4,
the three logs, is §15. PR 5 is in two parts: §16 is the first (closing
a storage, what stop reports, the writer), and says what the second,
the Audit Log itself, still has to settle.

## 1. Summary

A durable log saves itself by writing its whole state again: the Audit
Log for every batch of records it takes, the other three logs (Trend Log,
Event Log, Trend Log Multiple) on a cadence, after copying every record
under the database write guard. Both costs grow with the log's size.

A log will keep **an image and a journal**. The image is today's two-slot
snapshot file at a new schema version. The journal is a third file of
small numbered transactions appended since the image: a record added, a
record replaced, a purge, a change of state. A restart reads the image and
replays the journal. When the journal has grown as large as the image, the
writer thread folds it into a new image (a *checkpoint*) and empties the
journal in place. It does this from storage alone, as a restart does: the
guard is not taken and no record in memory is copied.

Under the guard a log hands its writer only the records it just took,
already encoded. The octets written per record fall from the log's size
to the record plus about 33 octets of framing, and once more per image.

What the user sees: two more files beside the slots (`<path>.journal` and
`<path>.lock`); a log that a second process cannot open; the same loss
window for the three logs (100 records or 60 seconds, #1541); the same
promise for the Audit Log (served and acknowledged only once stored);
files that 0.16 refuses once the new build has opened them; and one new
storage trait for applications with their own backend.

## 2. What exists today

**Audit Log.** `AuditLogObject` (`audit.rs:126`) keeps its records in a
`VecDeque` (`audit.rs:136`). Every change builds the whole next state as an
`AuditLogSnapshot` and commits it:

| Step | Where | Cost for N resident records |
|---|---|---|
| Copy the state | `current_snapshot`, `audit.rs:339-350` | N record clones with their heap parts; the receipts too |
| Look for the record a notification completes | `matching_record_index`, `audit/notification.rs:283` | a scan from the newest record; all N when nothing matches |
| Drop the oldest when full | `append_record`, `audit.rs:380` (`Vec::remove(0)` on the snapshot) | a move of N - 1 records |
| Check the state | `codec::check`, `audit/persistence/codec.rs:379`, `:439` | N records encoded to measure them |
| Encode the slot, on the writer thread | `encode_slot`, `audit/persistence/codec.rs:80-137` | `check` again, then N records encoded, one CRC-32 |
| Write the slot | `FileAuditLogPersistence::commit`, `audit/persistence.rs:177-216` | truncate, write and `sync_all` the whole slot |
| Take the state | `apply_snapshot`, `audit/staging.rs:162-176` | N old records freed |

The first four rows run under the database guard. The server stages a
batch (`audit/staging.rs:287`), drops the guard, awaits the commit and
takes the state under the guard again. `add_record` (`audit.rs:237`) and
a write nobody staged wait for the file write where they are
(`audit/staging.rs:154`). One commit is staged at a time. The log is not
append-only: the other side's notification of an operation is merged into
the stored record (`audit/notification.rs:178`).

**The three logs.** `LogRecordBuffer` (`log_buffer.rs:282`) holds a
`VecDeque` and computes a record's number from Total_Record_Count (#1536).
`LogStore::queue` (`log_persistence/store.rs:313`) copies every record
under the guard (`store.rs:108`) and hands the copy to the writer thread,
which encodes it and writes one slot (`log_persistence/file.rs:103-140`).
It runs after 100 records (`commit_if_counted`, `store.rs:447`), on the
once-a-second pass when 60 seconds have passed and anything changed
(`commit_if_interval`, `store.rs:464`), and at stop or drop. A log that
takes a record every 15 minutes therefore writes its whole image per
record.

**Storage.** Both families write `<path>.slot0` and `<path>.slot1` in
turn, by generation parity; each slot is a header, a payload and a CRC-32.
The formats are public (`snapshot::audit_log`, `snapshot::log`, #2047) for
applications with storage of their own, through `AuditLogPersistence`
(`audit/persistence.rs:61`) or `LogPersistence<R>`
(`log_persistence.rs:228`). Without std a save runs on the caller's thread
(`durable/inline.rs`).

## 3. Current cost (computed; some figures since measured)

These figures were computed from the code before the benchmarks had a
durable log. Those marked "measured" come from PR 1's suite and test
(2026-12-11, `Benchmarks.md` section 6.8). A Trend Log record holding a
REAL with status flags encodes to 22 octets and takes 26 in a slot; in
memory it is 56 bytes (measured 2026-12-11, Benchmarks.md 6.8). An Audit
Log record for a property write of a REAL encodes to 79 octets (measured
2026-12-11, Benchmarks.md 6.8; larger values or comments make it longer)
and takes 12 more in a slot.

| Log | Size | Octets written and synchronized per record today |
|---|---|---|
| Audit Log | 100 records | about 10 kB (the whole slot per batch) |
| Audit Log | 10,000 records (the cap) | 0.9 to 1.5 MB; up to the 64 MiB slot cap with large records |
| Trend Log, a record a second or faster | 100,000 records | about 26 kB (a 2.6 MB slot every 100 records) |
| Trend Log, a record every 15 minutes | 10,000 records | 260 kB (the 60-second rule fires after each record) |
| Trend Log, a record every 15 minutes | 100,000 records | 2.6 MB |
| Trend Log at the largest durable Buffer_Size | 828,251 records | 21.5 MB per commit (`log_persistence/codec.rs:125`) |

A site with 500 trend logs of 10,000 records, sampling every 15 minutes,
hands its storage about 12.5 GB a day (48,000 records x 260 kB); the
records themselves are 1.25 MB. An Audit Log at its cap taking a record a
second writes about 79 GB a day for about 12 MB of records with the
benchmark's records (measured 2026-12-11, Benchmarks.md 6.8: 910,051
octets per record), up to 130 GB with larger ones.

**Guard hold.** The three logs: one copy of the buffer, about 5.6 MB
allocated and filled for 100,000 REAL records and about 46 MB at the cap
(56 bytes a record, measured 2026-12-11, Benchmarks.md 6.8). That copy
takes about 0.21 ms on a quiet thread when an append starts the save and
0.23 ms on the once-a-second pass, not a few milliseconds; under a
ReadProperty load the holds that start a save had a median of 0.21 ms, a
99th percentile of 0.82 ms and a longest of 0.84 ms, and an earlier run
on a busier machine reached 3.9 ms (all measured 2026-12-11,
Benchmarks.md 6.8). The records of the other two kinds own heap data, so
each clone allocates: about 172 bytes a record for an Event Log alarm and
200 for a Trend Log Multiple record of four values, and 1.2 ms for a
100,000-record Event Log (measured 2026-12-11, Benchmarks.md 6.8). The
Audit Log, per batch: N clones with their heap parts (two to four
allocations each, and as many frees), a move of N - 1 records, a scan of
N and N encodes; a batch of one notification at the cap holds the guard
for about 2.5 ms (measured 2026-12-11, Benchmarks.md 6.8). Each commit
also allocates a slot-sized buffer on the writer thread.

Measured, the three logs' hold is a fraction of a millisecond, smaller
than first computed, so it is the lesser of the two costs in §1; the
octets written per record above remain the main case for this design.

PR 1 (§10) measures all of this before anything changes; its figures
are in `Benchmarks.md` section 6.8.

## 4. What the standard constrains

| Rule | Clauses | What the design must keep |
|---|---|---|
| Each record has an implied number: the value Total_Record_Count took when it was added. The count runs since creation and goes from its largest value to 1. ReadRange selects by number | 12.25.14, 12.25.16, 12.64.10, 12.64.12, 15.8; likewise 12.27 and 12.30 | a restart gives every record back under the same number; a lost number is never given to another record of an Audit Log |
| Buffer_Size is the most records held. Where writable, not while Enable is TRUE; what becomes of the records held is the device's choice, but a resize that empties the buffer counts as a purge | 12.25.13, 12.64.9 | a resize is a journaled change of state |
| Record_Count written to zero empties the buffer, restarts Records_Since_Notification and leaves a BUFFER_PURGED record first; a change of Log_DeviceObjectProperty does the same. The Audit Log's Record_Count is read-only | 12.25.15, 12.25.8, 12.64.11 | a purge, its status record and the restarted count land together |
| A log with Stop_When_Full stops when one more record would fill it: Enable goes FALSE and a status record says so | 12.25.12 | the record and the Enable change land together |
| A purge is recorded whatever Enable holds, as is every status record of an Audit Log. LOG_INTERRUPTED tells a reader records may be missing across a power failure or reset | 12.25.5, 12.25.14, 12.64.8, 12.64.10 | a reopened log, and an Audit Log that found damage, appends it |
| BUFFER_READY counts from Last_Notify_Record and Records_Since_Notification against Notification_Threshold | 12.25.17 to 12.25.19, 13.3 | the counts come back in step with the records |
| The Audit Log combines the source's and the target's notification of one operation into one record | 12.64 | a stored record can change after it was written |

LOG_INTERRUPTED is the standard's only word on durability: it allows loss
and asks that it be marked. Formats and sync rules are this stack's.

## 5. Candidates

**(a) A journal beside the two-slot image** (chosen; §6). Nothing is
written when a full ring drops its oldest record: replay pushes each
appended record and drops the oldest past Buffer_Size, as the live log
does, and the octets leave the disk at the next checkpoint.

**(b) A ring of fixed-size segments.** Records go to `<path>.seg.<n>`
files of K records, with a checksum per record, and a small two-slot head
file holds settings and counts. The oldest segment is deleted once its
records have left the ring, so nothing is rewritten: the least wear. The
costs are in the states: up to K stale records on disk; "amend" entries
for an Audit Log merge that lands in a sealed segment; a torn active
segment, a segment made or deleted without a durable directory entry, a
missing middle segment and leftovers after a purge, each needing a rule;
thousands of files on a site with 500 logs.

**(c) The image format, with shared immutable chunks.** Memory holds the
records as `Arc<[R]>` chunks of 256 plus a mutable tail; a snapshot clones
pointers and the writer encodes off the guard. The guard hold falls to
about N / 256 pointer clones, but the whole slot is still written per
commit and per Audit Log batch, and `records()` and
`retained_records()` (`audit.rs:108`, `:249`) change type.

| | (a) journal | (b) segments | (c) shared chunks |
|---|---|---|---|
| Octets per trend REAL record (26 in an image) | about 80: 55 in the journal, 26 in the next image | about 40 | 260 kB to 2.6 MB |
| Octets per Audit Log record at the cap | about 270, plus the receipt key of a confirmed batch | about 130, plus the key | about 1 MB |
| Guard hold | new records only | new records only | N / 256 pointers |
| Disk, in images | 3 | 1 + one segment | 2 |
| New crash states | few, all listed in §6.8 | more, across many files | none |
| In-memory structure | unchanged | unchanged | new |
| Fixes #2921's two problems | both | both | the second only |

A record synchronized on its own wears a whole block in (a) and (b) (§8).

## 6. The design: image and journal

### 6.1 Files

| File | Content | Written |
|---|---|---|
| `<path>.slot0`, `<path>.slot1` | the image: today's slot at schema version 4 (logs) or 5 (Audit Log), same octets otherwise. An empty file is "no image" | whole, in place, at a checkpoint or resync; always the *spare* slot (§6.3) |
| `<path>.journal` | an 18-octet header, a 24-octet checkpoint mark, then transactions | appended; emptied in place by rewriting the mark and truncating after it |
| `<path>.lock` | nothing | held under an exclusive lock while the log is open |
| `<path>.journal.damaged.<n>` | a copy of a journal that did not replay to its end (§6.5) | at start only, through `publish`; at most 8 |

All four named files are created at first open, before any record, so no
later write depends on a directory sync for its name (§6.4).

**One process.** Opening a log takes an exclusive advisory lock on the
lock file (`File::try_lock`: `flock` on Unix, `LockFileEx` on Windows; in
std since 1.89 and already used by `bacnet_types/src/durable.rs:363`) and
holds it until the storage is dropped. A second opener, in this process or
another, is refused with `Error::InvalidConfig` naming the path. A file
system that reports locks as unsupported gets a warning and no protection,
as #3045's helper treats it. An open log holds the lock's descriptor, and
the journal's too while its writer thread is busy.

### 6.2 The journal format

Every integer is big-endian, as in the slots.

**File header, 18 octets, never rewritten:** the tag `RBLOGJ01`, a version
(1), the object identifier, and a CRC-32 of those 14. Version 2 is
reserved for a keyed digest per transaction (§12.1, decision 6); a build
refuses a version it does not know.

**Checkpoint mark, 24 octets at offset 18, so inside the first 512,
rewritten in place at each empty:** the generation of the image the journal follows, that image's
Total_Record_Count, a CRC-32, and padding. It is zero until the first
image. An empty journal thereby still shows that an image of that
generation existed, so a start that can only find an older image knows it.

**Transaction:** a 16-octet header (body length, the transaction's number
in eight octets, and a CRC-32 of those 12), the body of one or more
entries, and a CRC-32 of header and body. The header has its own checksum
so that a length can be trusted before it is used. Replay applies all of a
transaction's entries or none. The journal ends where the file does, or
where every remaining octet is 0xFF, which is what erased flash reads as.

| Entry | Payload | Used by |
|---|---|---|
| Append | sequence number, length, the record's Clause 21 encoding (as in the image) | every log |
| Replace | sequence number, length, the record | Audit Log merges only |
| Purge | none: every resident record goes, the count stays | Record_Count = 0, a Log_DeviceObjectProperty change, `AuditLogObject::purge` |
| State | Buffer_Size, Enable, Stop_When_Full, Total_Record_Count, Last_Notify_Record, the Records_Since_Notification base, Notification_Threshold | any change to them, a resize at reopen included |
| Settings | everything else the image holds outside the records, as the image encodes it | a written setting or Description |
| Receipt | one completed confirmed receipt | Audit Log, confirmed batches |

Examples. A Stop_When_Full stop: Append (the LOG_DISABLED record) and
State. A purge: Purge, Append (the BUFFER_PURGED record) and State. A
confirmed Audit notification of three operations, one completing a stored
record: two Appends, a Replace and a Receipt.

**Caps.** A record is at most 1 MiB, as in the slots; a transaction 4 MiB.
A journal is never longer than its family's slot cap, and the store stops
appending well before that (§6.7).

**Integrity.** CRC-32 (`durable::crc32`) detects accidents, not tampering.

### 6.3 Numbers and slots

**One counter.** The store numbers everything it hands to storage from one
counter: each transaction, and each resync image (§6.7). A checkpoint
image takes the number of the last transaction folded into it. An image's
`generation` is that number, so slots are no longer chosen by parity. A
counter at 2^64 - 1 refuses further changes, as an exhausted generation
does today.

**Replay rule.** Transactions numbered at or below the image's generation
are skipped: the image holds them or replaces them. The first one applied
must be numbered exactly one above it, and each next one above the last.

**The spare slot.** The writer keeps which slot holds the newest image it
*knows valid*: the one it loaded and verified, or the last one it wrote
and synchronized. It only ever writes the other slot, the spare. After a
failed or abandoned write the spare is still the spare and is written
again. The valid slot changes only when a write to the spare has been
synchronized.

### 6.4 First open, and migration

The first time this build opens a log, before it accepts a record:

1. Take the lock. Create whichever of the two slot files and the journal
   are missing (the slots empty, the journal with its header and a zero
   mark), `sync_all` each, and synchronize the directory. Every name the
   log will ever write under now exists.
2. Write a new-version image, in place, into the spare slot: the empty
   state at generation 1 for a new log, or for a 0.16 log the newest old
   image's state at its generation g plus one.
3. Write the mark for that image (§6.6 step 4).

A crash before step 2 completes leaves a zero mark, no transaction, and
no image that verifies or the old ones; the next start does the steps
again, and nothing was acknowledged meanwhile. Where a directory cannot be
synchronized (Windows, some file systems), nothing later adds a name.

**No downgrade.** From step 2 a 0.16 build finds a slot whose version it
does not know and refuses the log (`UnknownVersion`, without falling back
to the other slot). It can therefore never load an old image, ignore the
journal and overwrite a slot. There is no setting to keep the old files
and no converter; the old traits and backends are removed.

The changelog must say: the files upgrade at the new build's first open
and 0.16 then refuses them; `<path>.journal` and `<path>.lock` belong to
the log; slots and journal are backed up and restored together, with the
server stopped; one process per log; one file descriptor per open log and
a second while it writes; deleting the slots and the journal starts
afresh; `slot_paths()` becomes `paths()`; `LogPersistence` and
`AuditLogPersistence` give way to `LogStorage` (§9), with a migration
fragment showing a minimal implementation.

### 6.5 Start

1. Take the lock; read both slots and the journal, each under its cap.
2. Choose the image as today (`newest`). An unknown version, or another
   object's file, refuses the load. No image that verifies, a zero mark
   and no transaction is an unfinished first open (§6.4).
3. Replay by §6.3's rule. Each transaction must pass its header checksum,
   its whole checksum and its number, and each entry must fit the state:
   an Append carries the next sequence number, a Replace names a resident
   Audit notification, a State keeps the invariants `codec::validate` and
   `codec::check` enforce. A mark below the image's generation with
   nothing to apply is a checkpoint cut short after its image; the start
   finishes it (§6.6 step 4).
4. Replay ends cleanly at the journal's end (§6.2). It also ends, as a
   **torn tail**, when fewer than 16 octets remain, when a header that
   verifies names a body the file does not hold, or when every remaining
   octet is zero (space a file system allocated and never filled). It
   ends as a **torn write** when the last transaction was started in
   space the file system had added and not finished: its octets are all
   there but its whole checksum fails, or its header fails its checksum,
   and in either case nothing follows the failed part but octets that
   are all zero or all 0xFF (§12.2 rows 14 and 15). A torn tail was
   never synchronized whole; it is cut off (truncate, sync) and logged.
   A torn write is cut off the same way by the three logs, whose
   unsynchronized appends were never promised. The Audit Log, which
   acknowledges a batch only after its sync, treats a torn write as
   damage (step 5): it keeps the copy, warns, records the interruption
   and skips to the count the torn body's readable entries carry.
5. Anything else is **damage**:
   - a mark that fails its checksum, or names a generation above the
     chosen image's (the newest image was lost and an older one chosen);
   - no image that verifies while the mark is above zero or a transaction
     exists (the log then starts empty, as configured);
   - a header or a body that fails its checksum with anything written
     after it (octets that are neither all zero nor all 0xFF), a number
     out of order, a first number more than one above the
     image, or an entry that does not fit.

   **The mark never stops replay.** Whatever chains from the chosen image
   is applied, whether the mark is good, bad or ahead: a mark's sector
   gone bad costs no transaction, and when a mark at G reached the disk,
   its truncate did not and slot G was later lost, the journal's
   transactions rebuild the state. The mark only moves the count.

   On damage the log starts from what verified up to that point. The rest
   of the file is searched for later transactions that verify (header and
   whole checksum) and whose number is above the last one applied, so
   leftovers of a truncate that never reached the disk do not count.
   Total_Record_Count is moved to whichever is furthest forward of the
   recovered count in the sequence cycle: a verifying mark's count, or a
   sequence number one of those transactions carries. The lost numbers
   are thus skipped, never given to other records; the move is bounded by
   the mark and the entries the octets could hold. A LOG_INTERRUPTED
   record is appended (the three logs owe one anyway). Then, in order
   (corrected in PR 4 to the order §14.6 fixed and the storage's crash
   tests run): the journal's octets, at most its hard cap, are copied to
   the next `.damaged.<n>`; the recovered state is written as a resync
   image (§6.7); and `<path>.journal` is emptied in place, so no new
   record goes into a newly named file. The copy comes first so that one
   that fails leaves the files as they were found. A warning names the
   copy; a crash between the steps can copy it twice.

   **Kept copies:** the first one ever made (the original evidence) and
   the seven most recent. When a ninth arrives, the oldest of the recent
   seven is removed. An error is logged at every start while any exist.
6. Buffer_Size is fitted as today (`fit_to_buffer_size`,
   `log_persistence/store.rs:375`). A changed size is made durable before
   anything else, or replay would evict at the old size. As built (§15.5)
   that is an image of the fitted log, not a State entry.

One function applies an entry to a snapshot. Replay uses it, and the live
log's buffer is tested against it (§11).

### 6.6 Checkpoint

A checkpoint is due when the journal reaches the larger of 64 KiB and the
image's size at the last checkpoint. The journal's **hard cap** is twice
that, and never above the family's slot cap. The writer thread, with
nothing waiting in its queue:

1. loads the slot it knows valid and the journal, and replays **strictly**:
   no fallback to the other slot, no skipping, no torn tail;
2. checks that it arrived at exactly the last transaction number and the
   Total_Record_Count the writer has handed to storage. Otherwise the
   checkpoint is abandoned and the store resyncs from memory (§6.7); it
   never writes an older state under a newer number;
3. writes the image to the spare slot, then `sync_all`. The slot file
   exists since first open, so no directory entry is involved;
4. empties the journal in place: rewrite the mark with the image's
   generation and count, truncate after it, `sync_all`. No append is
   written until that sync returns.

Steps 1 and 3 run in chunks and can be abandoned between chunks.

**Why in place, not a rename.** A renamed journal is only as durable as
its directory entry, and `publish` can return with the directory sync
failed or unsupported: synchronized Audit records would sit under a name
a power failure can undo. (On Windows, since #3078, `publish` writes its
rename through instead, but a log's names are made only once anyway.) Here every name is made
before the log accepts anything. A mark or truncate that did not reach
the disk leaves transactions the image holds, which replay skips.

**The guard does not wait for a checkpoint below the hard cap.** A caller
that waits in place (`add_record`, a write nobody staged) makes the writer
abandon a checkpoint at its next chunk. So does a queue of the three logs
nearing its bound (§6.7). An abandoned image write tears the spare, which
held the older valid image: under steady in-place appends a log often has
one valid image, not two, until a checkpoint completes (row 4). The wait
is one append, one sync and at most one chunk, whatever the log's size.
A staged request waits off the guard and does not interrupt.

**At the hard cap the checkpoint runs through**, and an appender waits
for it: a rare guard hold, bounded by one checkpoint. An Audit Log record
is never refused while storage is healthy. Steady in-place appends put a
checkpoint off only until the cap, so no second journal file is needed.

### 6.7 Resync, failing storage and bounds

A **resync** writes an image from memory, copied under the guard as a
commit is today, and then empties the journal. Its generation is a fresh
number from the counter, so it is above every transaction ever handed to
storage; the writer drops queued transactions numbered below it. It is
taken only with nothing staged. It runs when:

- **storage fails.** After any storage call returns an error the backend
  refuses every append until an image write and an empty have succeeded;
  that is the whole contract, since nothing can undo a failed sync or a
  partial flash program. The store resyncs at once, then retries after
  1 s, doubling to 60 s, from the once-a-second pass. Meanwhile the three
  logs keep admitting records in memory and the Audit Log refuses batches
  with DEVICE / OPERATIONAL_PROBLEM, both as after a failed commit today
  (`store.rs:141-145`);
- **a checkpoint is abandoned for cause** (§6.6 step 2);
- **a staged change is dropped** because its request never made the write
  (`drop_staged_write`, `audit/staging.rs:209`), so storage holds a
  transaction the log never served;
- **the writer's queue is full.** The three logs queue at most 256
  transactions or 1 MiB. A checkpoint is abandoned as the queue nears
  that, so a fast log does not overflow at every checkpoint; a queue that
  still fills (a checkpoint running through at the hard cap, a slow disk)
  is replaced by one resync, as `submit_coalescing` replaces a queued
  snapshot today. The Audit Log has one transaction in flight.

**The journal never passes its hard cap** (§6.6). On a full disk the
small appends succeed while the image-sized checkpoint fails; that is the
storage failure above, so the log resyncs on its backoff.

### 6.8 What a restart reads after a crash

| # | Crash or fault | Files | Restart reads |
|---|---|---|---|
| 1 | First open, before the first image is synchronized | empty or torn spare slot; zero mark, no transaction; perhaps 0.16 slots | nothing, or the 0.16 state; §6.4 runs again |
| 2 | During an append | journal ends inside a transaction | image + every whole transaction; the tail is cut off |
| 3 | After an append's write, before its sync (the three logs) | the tail may be missing | a prefix of the transactions, never part of one |
| 4 | During a checkpoint's image write, or after one was abandoned | spare torn; valid slot and journal whole | valid image + journal: nothing lost. It is the only image until a checkpoint completes |
| 5 | After the image is synchronized, before the mark and truncate are | new image at G; old mark; transactions up to G | the new image; every transaction is skipped; the start finishes the empty |
| 6 | After the mark and truncate | new image; mark G; no transaction | the new image |
| 7 | An append failed; crash before the resync lands | journal may hold the failed transaction whole | image + journal, that transaction included. The three logs had served it. An Audit Log batch had been refused; a confirmed batch's receipt is in the same transaction, so the sender's retry is answered as a duplicate |
| 8 | A staged change dropped; crash before the resync lands | journal holds the change | the change, never served before: as today when a crash comes before the put-back |
| 9 | Resync image synchronized at R, before the mark and truncate | image R; old mark; journal up to below R | image R; every transaction is skipped |
| 10 | A resync's image write fails or tears | spare torn; valid slot and journal as before | the last valid image + journal, as rows 7 and 8; the running log retries into the same spare |
| 11 | The newest image is lost later (media), whether or not the journal has been emptied since | older image, or none; mark at G with its count; perhaps transactions | the older image, or an empty log, plus whatever chains from it. Damage: the count moves past the mark's count and every later sequence number seen, so lost numbers are skipped; the journal is copied out (§6.5 step 5) |
| 12 | The journal is damaged in the middle | image; journal good to a point | image + the transactions before the damage; the count moves past the later ones that verify; the journal is copied out, then emptied in place |
| 13 | A second process opens the log | lock held | refused; the files are not read |

In rows 1 to 10 every record served again keeps its number, and the
counts, the BUFFER_READY state and the records come from one transaction
or one image. Rows 11 and 12 lose records; no number is reused, because
the mark survives an emptied journal.

### 6.9 A hostile or damaged journal

The file is an input. The journal follows the slot decoders' rules
(`log_persistence/codec.rs:418-487`), and PR 2 adds the fuzz target
`log_journal_restore` beside `log_restore` and `audit_restore`:

- each read is capped before it starts; no allocation is sized by a field
  of the file, and a length is used only after its header verifies;
- records go through the slots' decoders, with their depth limits; replay
  never holds more than Buffer_Size records (`check_buffer_size`);
- the search for later transactions (§6.5) is one pass over the octets;
  it compares by forward distance in the sequence cycle, and the count
  moves no further than the mark and those octets could justify;
- Receipt entries are checked against an index of the keys held (a hash
  of each key, the octets compared only on a match), so replay stays
  linear; today `receipt::insert` compares up to 256 keys of 65 KiB
  (`audit/receipt.rs:136`), and the live path gets the same index;
- nothing panics or indexes unchecked.

## 7. In memory

**The rings stay**, and sequence lookup stays computed
(`log_buffer.rs:487-496`): only a resync snapshots from memory.

**The Audit Log builds a delta, not a state.** Under the guard a batch
becomes a list of entries computed against the served state, queued as one
transaction. Once that is durable the same entries are applied to the
ring: `push_back`, `pop_front` when full, or a replacement in place. The
clone, the `remove(0)`, the whole-state check and encode go. A new record
is checked and encoded once (`validate_record`,
`audit/persistence.rs:310`), and those octets are the Append's payload.
A WritePropertyMultiple's staged steps (`audit/staging.rs:92-95`) hold
entries where each holds a whole `Arc<AuditLogSnapshot>` today.

**The match index.** `matching_record_index` is replaced by a map from the
coordinates that must be equal (source device, operation, invoke ID,
target device and target property; `notification_identity_matches`,
`audit/notification.rs:297-308`) to the sequence numbers of the resident
records that carry them. A batch probes the map and runs today's full
comparison on the candidates. AuditLogQuery's scan (`audit.rs:493`) stays:
it filters the whole buffer by definition, under the read guard.

**The three logs encode at admission.** `try_add_ordinary`
(`log_lifecycle.rs:155`) already encodes each record once to check it; the
store keeps those octets as the Append's payload. `LogState::snapshot`
and its clone (`store.rs:108`) are left to the resync.

## 8. The durability contract

**The three logs.** Memory leads storage, as today: a record is served
once admitted.

- A transaction is written to the journal when the writer thread takes
  it, without a sync. From then it survives the process dying. A process
  that dies can lose what was still queued: at most 256 transactions.
- The journal is synchronized by `LogCommitCadence`
  (`log_persistence.rs:253`): after `records` records not yet
  synchronized, or `interval` after the first of them, and at stop or
  drop. The defaults stay 100 records and 60 seconds.
- **A power failure can lose** the records since the last sync; a prefix
  survives. The lost numbers are reused, as today; LOG_INTERRUPTED marks it.
- A written reporting setting or Description is synchronized before the
  write is answered, as today (#1952, #2364), as a Settings entry.

#1541 is not reversed: a fast log still does not touch the disk on every
sample; what a firing writes is the new records, not the log.

**Audit Log.** Storage leads the served state, as today (`durable.rs`). A
batch is one transaction, synchronized before any of its records is
served and before a confirmed notification is acknowledged. **No
acknowledged or served record is lost to a power failure**; this rests
on `sync_all` of files whose names were made before the first record. The
acknowledgement is the source's leave to forget, and readers resume by
sequence number, so a served record n must never become another record.
The wait for the sync is off the guard for a staged request, and bounded
under it for an in-place caller (§6.6).

**Settings.** `LogCommitCadence` on the three logs, a zero turning that
trigger off as now. `set_commit_cadence` on a log without storage is
refused with `Error::InvalidConfig`; today it does nothing
(`trend/durable.rs:80-86`), which #2886's rule excludes. The Audit Log
has no sync setting, and Python gains no keyword.

**Wear.** A sync rewrites at least one block: the Audit Log at a record a
second costs about 350 MB a day in blocks (86,400 x 4 KiB), where today's
figure is about 79 GB measured, up to 130 GB with larger records (§3). A trend log's 100 records are one or two blocks.

## 9. Storage trait, layering and no_std

As built in PR 3 and reshaped in its review (lead decision, 2026-12-11:
the image in parts, reads in parts, bounds, the lock policy), so that
PRs 4 and 5 build on the final shape. §14 gives the reasons.

```rust
/// Application-owned storage for one log: two image slots and a journal.
pub trait LogStorage: Send + Sync {
    /// Once: take the lock, create what is missing, and report how many
    /// octets each part held before that.
    fn open(&self, blank_journal: &[u8; TRANSACTIONS_OFFSET], limits: LogLimits)
        -> Result<LogLengths, Error>;
    /// Fill `buffer` from `offset` of one part; how many octets there were.
    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error>;
    /// Write `transactions` at the journal's end.
    fn append(&self, transactions: &[u8]) -> Result<(), Error>;
    /// Make every append so far durable.
    fn sync(&self) -> Result<(), Error>;
    /// Drop the journal's octets from `len` on, durably (a torn tail).
    fn cut_journal(&self, len: usize) -> Result<(), Error>;
    /// Start an image in slot `spare` (0 or 1), emptying it first.
    fn begin_image(&self, spare: usize) -> Result<(), Error>;
    /// Write the image's next part.
    fn write_image(&self, chunk: &[u8]) -> Result<(), Error>;
    /// Make the image durable: only now does the slot hold one.
    fn finish_image(&self) -> Result<(), Error>;
    /// Give the image up, leaving its slot empty, durably.
    fn abandon_image(&self) -> Result<(), Error>;
    /// Put `mark` after the journal's header, drop everything after it,
    /// and make that durable, without giving the journal a new name.
    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error>;
    /// Keep a copy of the journal's first `most` octets as damaged, by
    /// the rule of §6.5.
    fn keep_damaged(&self, most: usize) -> Result<(), Error>;
    /// Give up the lock and everything open, for good: every later call
    /// is refused. A second close does nothing (§16.1).
    fn close(&self);
}
```

- **`LogPart`** is `Slot0`, `Slot1` or `Journal`. **`LogLimits`** holds
  the most octets a slot and the journal may hold, each at most
  `MAX_PART_LEN` (256 MiB, the largest image any log writes), so no value
  means "anything". **`LogLengths`** is `{ slots: [u64; 2], journal: u64 }`,
  zero for a part that was missing or empty.
- **No call returns a part whole.** A start reads the head of each slot
  to learn its generation, then the newer slot and the journal, each in
  pieces into a buffer of its own choosing; a checkpoint reads what it
  folds once. A device with flash never holds two slots and a journal in
  memory, and the storage allocates nothing a stored length decides. A
  part longer than its limit is refused by its length, before any octet
  is read.
- **A call is refused or it fails.** Refused: an argument out of range,
  an append or an image part past its limit, a call out of order. A
  refusal touches nothing and leaves the storage as usable as before, so
  a caller's mistake never wedges a log (an image refused a part is
  given up, its slot emptied: it could not be finished). Failed: a step on the medium
  returned an error. After a failure the backend refuses `append`,
  `sync` and `cut_journal` until an image has been begun and finished
  and the journal emptied after it, and refuses `empty_journal` until
  that image is finished. An image in progress when a call fails is
  given up. `read` and `keep_damaged` change neither a slot nor the
  journal: their errors are the caller's to weigh and are never a
  failure in this sense.
- **The lock policy** is the file backend's constructor argument:
  `FileLogStorage::new(path, LockPolicy::Require)` refuses to open on a
  file system without file locks; `LockPolicy::WarnIfUnsupported` opens
  with a warning. The store chooses; storage has no default.

The trait replaces `LogPersistence<R>` and `AuditLogPersistence`;
`FileLogStorage` replaces both file backends.

| Part | Where | Needs |
|---|---|---|
| The rings, the match index, the delta | `log_buffer.rs`, `audit/` | `alloc` |
| Journal framing, entries, replay (lenient for start, strict for a checkpoint) | new `snapshot/journal.rs`, public beside `snapshot::log` | `alloc` |
| `LogStorage`, `LogLimits`, `LogLengths`, the in-memory backend | `log_persistence/storage.rs` | `alloc` |
| The counter, the spare slot, when to sync, checkpoint and resync; the writer | `log_persistence/store.rs`, `durable/` | `alloc`; a thread with std, inline without |
| `FileLogStorage`: the files, the lock, `sync_all`, `sync_parent` at first open, `publish` for a damaged copy | `log_persistence/storage/` (`log_persistence/file.rs` is the old backend until PR 4) | `std` |

**Firmware.** A device with flash implements `LogStorage` itself:
`append` programs the next free octets of a journal region, `begin_image`
erases the spare image region and `write_image` programs it part by
part, and `empty_journal` erases the journal's and programs the mark.
Erased flash reads as the journal's end, and a header of all 0xFF as an
empty journal with a zero mark, not a refusal. Without std every storage
call runs under the caller's guard (`durable/inline.rs`).

**Arithmetic and size.** The framing adds and compares fixed-width
fields; no new code divides a 64-bit value. The firmware images link logs
without storage, so journal code stays behind the storage constructor and
they do not grow (#2532 found 12 KB linked where nothing could stage).

## 10. PR order

| PR | Goal | Size | Tests | Gates beyond the usual |
|---|---|---|---|---|
| **1. Measure** | `benches/log_persistence.rs` over the in-memory storage: the append that triggers a commit at 1,000, 10,000 and 100,000 records per family, and an Audit Log batch at 100, 1,000 and 10,000; a counting storage and a unit test of octets per record; `stress-test logs` (file-backed logs under a ReadProperty load: records a second, read p99 and maximum, octets written); the before figures in `Benchmarks.md` | S, about 400 lines | the octets test asserts today's figures as a ceiling | none: no library code changes |
| **2. Journal codec** | `snapshot/journal.rs`: headers, entries, lenient and strict replay, the search past damage; the fuzz target `log_journal_restore`. Not yet used | M, about 1,000 lines | round trips against hand-built octets; each refusal of §6.5 and §6.9; a cut at every octet; a torn or bad mark still replays every transaction; a flipped length is damage, not a torn tail; sequence wrap at 2^32 - 1 and 2^64 - 1 in Append, replay and the skip | `fuzz.sh check` and `build`; `check-no-std.sh`; the alloc-only and no-alloc runs; deep review |
| **3. Storage** | `LogStorage`, `FileLogStorage` with the lock, the in-memory test backend, a fault-injecting backend. Not yet used | M, about 800 lines | the lock refuses a second opener; an in-place empty with the handle open on Windows and Unix; the damaged copies and which are kept at the bound; all names exist after first open; a failed call refuses appends until a checkpoint | `check-default-features.sh` for Windows and Linux targets |
| **4. The three logs** | `LogStore` on the journal: the counter, the spare slot, cadence as sync, checkpoint, resync, the bounds; first-open image; `LogPersistence<R>` and `FileLogPersistence` removed; `set_commit_cadence` refused without storage; Python docstrings; the upgrade page | L, about 1,400 lines | every row of §6.8; the first-open image from 0.16 fixtures, and that fixture's version check refusing the result (the new version constant is above 0.16's); live log equals replay (§11); the resync paths; the octets ceiling drops | firmware link; Python suite; `Docs validation`; nextest for cli, mcp, ops and tool; `perf-counts.yml` with `aim=none` if `durable/thread.rs` or `durable/staged.rs` changes |
| **5. The Audit Log** | deltas; the match and receipt indexes; one synchronized transaction per batch; staged steps as entries; the in-place wait that abandons a checkpoint; `AuditLogPersistence` and `FileAuditLogPersistence` removed | L, about 1,400 lines | the staging and receipt tests unchanged in what they assert; a merge across a restart; a batch is all or nothing at every cut; no acknowledgement before the sync returns; damage in the middle skips numbers and keeps the file; a dropped staged change is not replayed after the resync | as PR 4, and deep review |
| **6. Close out** | the after figures; `docs/rust-api.md`, `docs/python-api.md`; the issue's acceptance table | S | none new | `Docs validation` |

PRs 2 and 3 add code nothing calls. PRs 4 and 5 can run as two streams
once 3 has merged; both edit `durable/`, the Python stub and
`snapshot.rs`, so the second merges dev before its push. The counts
harness has no durable log, so rp, wp and rpm move only if the shared
writer does, which is the perf-counts condition on PRs 4 and 5. Each PR
that removes public API carries a Breaking fragment and a `-migration.md`
fragment with the text of §6.4.

## 11. Test strategy

- **One model.** A property test drives a live log and a model with the
  same random operations (records, purges, Enable and Stop_When_Full
  writes, Audit Log resizes and merges, reports, storage failures). After
  each step what the log serves equals lenient replay of what its storage
  holds, or the storage is refusing appends.
- **Every cut** of a journal's octets restarts into a prefix of its
  transactions; a torn mark loses none; **every row of §6.8**, by a
  storage that stops or fails at a named step.
- **Checkpoint strictness.** A valid slot corrupted while the log runs
  makes the checkpoint resync; storage never holds less than is served.
- **Bounds.** A filling queue abandons a checkpoint; at the hard cap an
  appender waits and the checkpoint completes; a journal at the cap loads.
- **Mutation checks**, reported per PR: removing the header checksum, the
  number check, the skip of folded transactions, the strict end check,
  the sync before the Audit Log applies, the spare-slot rule or the
  resync's fresh number each fails a named test.
- Paused time for the cadence and the retry backoff; no real sleeps.

## 12. Decisions

### 12.1 Maintainer (2026-12-11)

| # | Question | Decision | In the note |
|---|---|---|---|
| 1 | The Audit Log's sync rule | "Sync every batch, no setting" | §8 |
| 2 | The disk bound | "Journal up to the image size" (never under 64 KiB). Three images on disk where today is two, and four at the hard cap. Damaged copies come on top: up to 8, each up to the hard cap (two images), so 20 images' worth at the very worst. A record of an image's size or more is written about twice; a trend REAL record about three times its 26 octets (55 in the journal, 26 in the image) | §6.6, §6.7 |
| 3 | The three logs' cadence | "Keep 100 records or 60 s"; revisit with PR 1's figures | §8 |
| 4 | An Audit Log journal damaged in the middle at start | "Start, keep evidence, skip numbers" | §6.5 step 5 |
| 5 | Downgrade | "No downgrade: old builds refuse" | §6.4 |
| 6 | Tamper evidence | "Separate design, filed now". CRC-32 stays here; journal version 2 is reserved for it | §6.2 |

### 12.2 Lead-level

| # | Decision | Reason |
|---|---|---|
| 1 | Design (a), checkpointed from storage on the writer thread | fixes both problems; keeps the image format, the public codecs and the rings; the checkpoint reuses the load path. (b) wears less but adds files, states and amend entries. (c) leaves the wear where it is |
| 2 | Two processes on one log are detected by an exclusive lock on `<path>.lock` (lead, 2026-12-11) | interleaved appends would corrupt the journal |
| 3 | The journal is emptied in place, never renamed; a counter at 2^64 - 1 refuses | its durability must not rest on a directory sync (§6.6) |
| 4 | One counter numbers transactions and resync images; a checkpoint must end exactly where the writer is | no image can hold an older state under a newer number |
| 5 | The writer writes only the spare slot | a failed write can never cost the one valid image |
| 6 | The transaction header has its own checksum; a torn tail is recognized only through it | a flipped length must read as damage |
| 7 | Damage handling (decision 4 above) is one code path for all four logs | the three logs lose nothing by skipping numbers |
| 8 | Damaged copies (lead, 2026-12-11): the first ever made and the seven most recent are kept; a ninth removes the oldest of the recent seven; an error is logged at every start while any exist; each copy is at most the journal's hard cap | the first damage is the original evidence; the disk stays bounded |
| 12 | Hard cap (lead, 2026-12-11): one rule. At the cap an appender waits for the checkpoint to run through; an Audit Log record is never refused while storage is healthy. Below it, a checkpoint's load, replay and image write are chunked and abandoned for an in-place waiter or a filling queue | a rare, bounded guard hold; starvation ends at the cap, so no two-journal swap |
| 13 | Every file name is created at first open; a checkpoint mark in the journal records the image it follows; a damaged journal is copied out, never renamed | no acknowledged record rests on a directory sync, and an emptied journal still shows a lost image |
| 14 | A bad final transaction is a torn write (lead, 2026-12-11), one tail variant, `Tail::TornWrite`, for two shapes: a last transaction whose length is all present and whose whole checksum fails, followed by nothing or only by octets all zero or all 0xFF; and a header that fails its checksum with at least 16 octets left, where every octet after those 16 is zero, or every one is 0xFF, or there is none. The three logs cut it off like any torn tail, with no number skipped. Real data after the failed part is damage, a mix of the two fills included, and no search decides it. The strict replay refuses both | a file system that extends a file before writing the data leaves exactly this after an ordinary power cut; reading it as damage would leave `.damaged` copies and warnings on trend logs after routine power loss. It gives an attacker nothing new (a truncated or zeroed tail already reads as torn). Maintainer decision 4 is about a journal damaged in the middle, and stands |
| 15 | On the Audit Log a torn write is damage (lead, 2026-12-11, round 2 of the codec review): the codec reports `torn_record_count`, the furthest count the torn body's readable entries carry within the skip's reach, and the Audit Log keeps the copy, warns, marks the log interrupted and skips to it | an Audit batch is acknowledged only after its sync, so a synchronized final transaction with a failed checksum is media damage to acknowledged evidence; cutting it off silently would hand its record numbers out again, against maintainer decision 4 ("Start, keep evidence, skip numbers"). Trend logs keep row 14: ordinary power loss must not leave damage reports on them |
| 9 | Storage's failure contract is "refuse appends until a checkpoint succeeds", with resync on a backoff of 1 s to 60 s | nothing can undo a failed sync |
| 11 | The storage traits are replaced outright | greenfield rule |

### Not verified

- **Nothing was measured or built.** §3 is computed by hand from the
  types and encodings. That `set_len` then `sync_all` makes a truncate
  durable was read from file-system documentation, not tested.
- **The mark's rewrite**, inside the first 512 octets, is taken as
  atomic; a torn one is reported as damage and loses nothing (§6.5).
- **Descriptors** (one per open log, two while it writes) against default
  limits on a site with many logs, and **the checkpoint's memory** at a
  256 MiB slot, were not sized.
- **The match index** for a notification without an invoke ID, and the
  journal codec's **firmware size**, were not worked through.

## 13. As built (PR 2): the journal codec

`snapshot::journal` (`snapshot/journal.rs` and `snapshot/journal/`) is the
format of §6.2 and the replay of §6.5 and §6.6, on octets alone. Nothing
calls it yet. Where §6 left an octet or a rule open, this is what was
chosen. Every integer is big-endian; every checksum is the slots' CRC-32.

### 13.1 Octets

| Part | Offset | Octets | Fields |
|---|---|---|---|
| Header | 0 | 18 | tag `RBLOGJ01` (8), version (2), object identifier (4), CRC-32 of those 14 (4) |
| Mark | 18 | 24 | image generation (8), image Total_Record_Count (8), CRC-32 of those 16 (4), padding (4) |
| Transaction | 42 on | 20 + body | body length (4), transaction number (8), CRC-32 of those 12 (4); body; CRC-32 of header and body (4) |

| Kind | Entry | Payload |
|---|---|---|
| 1 | Append | sequence number (8), record length (4), record |
| 2 | Replace | sequence number (8), record length (4), record |
| 3 | Purge | none |
| 4 | State | Buffer_Size (4), flags (1: bit 0 Enable, bit 1 Stop_When_Full), Total_Record_Count (8), Last_Notify_Record (8), Records_Since_Notification base (8), Notification_Threshold (4) |
| 5 | Settings | length (4), octets |
| 6 | Receipt | completion time, Unix milliseconds (8), key length (4), key |

- **Version.** The tag never changes; the version field does. Every
  version keeps these 18 octets and their checksum, so any build can read
  the version of any journal. This build replays version 1 and refuses a
  header that verifies and names another (`UnknownVersion`), or another
  object (`OtherObject`). What a version 2 build does with a version 1
  journal is #3061's to decide. Version 1 has exactly these six kinds and
  two flag bits: another kind or bit is damage, so adding one takes a new
  version.
- **Widths.** A record's number takes eight octets in every log, since
  the Audit Log's Total_Record_Count is 64-bit; the caller says which
  cycle the log counts in (to 2^32 - 1 or to 2^64 - 1). The mark's count
  and a State's three counts are eight octets for the same reason. A
  transaction number is eight octets; 0 is never written.
- **The mark.** All zero until the first image; "zero" is read from the
  20 octets before the padding. The padding is written as zero, is outside
  the checksum and is not read. A mark that verifies and names generation
  0 is bad. A journal that ends inside its mark has a zero mark if the
  octets it has are zero.
- **Caps.** A record, and a Settings payload, at most 1 MiB. A receipt
  key 1 to 66,560 octets, as the image holds it. A transaction at most
  4 MiB with its header and trailer, so a body at most 4 MiB less 20
  octets, and never empty.
- **State.** A State entry never moves Total_Record_Count: replay refuses
  one whose count is not the count the entries before it reached. An
  Audit Log writes zero for the fields it lacks.
- **Settings and Receipt.** The codec carries a Settings payload as
  octets; what they hold ("as the image encodes it") is PR 4's for the
  three logs and PR 5's for the Audit Log. A Receipt is carried as its
  time and key; checking it against the keys held, with the key-hash
  index of §6.9, is PR 5's, as §10 places the receipt index there.

### 13.2 Replay

Replay hands out transactions; it does not hold a log. `LenientReplay`
and `StrictReplay` are iterators over a journal's octets: each
transaction comes out as its number and its entries, borrowed from the
journal, and the caller applies them to its own state. Nothing is
allocated (the fuzz target counts allocations across both replays on
every input), and a checkpoint can pause between any two transactions.

- **What the codec checks itself.** Both checksums, the numbers, that the
  body is a run of entries, and what follows from three counts it keeps
  (Total_Record_Count, Buffer_Size, records held): an Append carries the
  next number of the cycle, a Replace names a record still held, a State
  keeps the count and carries counts inside the cycle. A transaction is
  handed out only if all its entries pass, so none is applied in part.
- **What the caller checks.** Whatever needs the records: that one
  decodes (through the slots' decoders), that a Replace names an Audit
  notification, the invariants of `codec::validate` and `codec::check`
  after a State, a Settings payload, a Receipt's key. The caller reports a
  transaction that fails with `refuse`, before applying any of it; replay
  then treats it as §6.5's "entry that does not fit".
- **No journal yet.** No octets, all 0xFF, all zero, or fewer than 18
  octets that are the start of this object's header (a first open cut
  short, row 1 of §6.8): an empty journal with a zero mark, not damage.
  The lenient replay says so, since the header is still to be written;
  the strict replay refuses it.
- **A header that is not one.** A wrong tag or a failed header checksum
  is damage, not a refusal: nothing is replayed, the mark is still read,
  and the search below still counts what verifies. Only a header whose
  checksum passes can refuse the load.
- **Stepping over.** A transaction numbered at or below the image's
  generation is stepped over without its entries being read, and only
  before the first one applied; after that it is a number out of order.
- **No image.** Nothing is replayed onto an empty log (its first
  transaction would be numbered 1, which no writer writes, since the
  first image is generation 1). A mark above zero or any whole
  transaction is damage; the mark's count and the numbers the
  transactions carry move the count as below.
- **The end.** Where no header verifies, in this order: every octet left
  is 0xFF, the end; fewer than 16 octets left, a torn tail; every octet
  left is zero, a torn tail; otherwise damage. A header that verifies and
  names more octets than follow is a torn tail. One that verifies and
  names an empty body or one past the cap is damage. A torn write
  (`Tail::TornWrite`, §12.2 row 14) has two shapes. A transaction whose
  length is all there and whose whole checksum fails, when every octet
  after it is zero, every one is 0xFF, or there is none. And, where the
  rules above would say damage for a header that fails, the case that
  every octet after that header's 16 is zero, every one is 0xFF, or
  there is none. A zero tail that starts at a transaction boundary was
  already a torn tail; this trusts one that starts inside a transaction
  as far. With anything else after the failed part it is damage, and the
  test is of those octets alone, with no search. The two fills are not
  mixed: zeros and then 0xFF is something written. An odd octet inside
  the first 16 of an otherwise erased remainder is therefore a torn
  write, not the clean end. The strict replay refuses every torn tail.
- **The count in a torn body.** For a torn write whose header verified,
  the outcome carries `torn_record_count`: the body's octets are read as
  entries up to the first that is not one, and the furthest number they
  carry (an Append's, a Replace's, a State's count) within the skip's
  reach of the count before that transaction (the journal's octets after
  the mark divided by 13) is reported; with none it is the count as it
  was, as it is when the header failed and there is nothing to read.
  Those octets failed their checksum: they are read once, by the same
  checked reader, allocate nothing, are never handed out or applied, and
  move no other field. The fill test and this one read end the walk, so
  replay stays one pass.
- **The search past damage.** It starts at the next octet after a header
  that failed, after the transaction when the body failed, and at the
  transaction itself when it verified and was refused for its number or
  entries (so it counts). A header that verifies is believed: its
  transaction is summed once and stepped over, whether or not the body
  passes; elsewhere the search moves one octet on, and takes a checksum
  only where the first four octets could be a body length. So the search
  is one pass however the file was made.
- **How far a found number is believed.** Behind a header that failed,
  the search reads octets a peer chose: a polled OctetString goes into a
  Trend Log record as written (up to 256 octets), and a written value of
  up to 32 octets into an Audit Log record. 21 octets there can be a
  whole transaction with any number, both checksums right, since CRC-32
  is no secret; numbered 2^64 - 1 it would leave the store's counter
  nowhere to go (§6.3) after one flipped header bit. So a found
  transaction counts, for `later_transactions`, the highest number and
  the skip, only when its number is at most the higher of the last
  number replayed and a verified mark's generation, plus the journal's
  octets after the mark divided by 21, the smallest transaction. One
  numbered further is stepped over and counts for nothing.
- **Known limit: a forged header can hide what follows it.** In the same
  octet-by-octet region, 16 forged octets that verify as a header can
  name a body of up to 4 MiB, and the search steps over that many
  octets, real transactions included. Their record numbers are then not
  skipped, so after damage *and* such a record a log can give those
  numbers to new records; the `.damaged` copy still holds the originals.
  Stepping over is what keeps the search one pass, so the code stays.
  Closing it needs a checksum a peer cannot compute: tamper evidence,
  #3061.
- **The skip.** The count to go on from starts at the replayed count, or
  at the mark's count when the mark verifies and names a generation above
  the last transaction replayed. A number carried by a later transaction
  (an Append's or Replace's, or a State's count) moves it when that
  transaction is numbered above the last one replayed and the number lies
  forward of the starting count by no more than the records the journal
  could hold: its octets after the mark divided by 13, the least an entry
  with a number takes. The furthest such number wins. A leftover from
  before the image reads as almost a whole cycle forward and moves
  nothing. The bound has a cost: if the newest image is lost *and* the
  mark is unreadable, the surviving transactions' numbers lie further
  forward than the octets account for, and are not skipped. That is
  accepted as a double fault (review, 2026-12-11), and the same limit now
  holds for transaction numbers; PR 4's changelog entry says so.
- **The counter.** The outcome also carries the highest transaction
  number that verifies anywhere (replayed, found after damage within the
  bound above, or the mark's generation), for the store's one counter to
  go above. A mark or a replayed transaction is believed whatever its
  number: someone who can write the file with right checksums can put
  2^64 - 1 there and stop the log, as they could wreck it any other way
  (out of scope here; #3061). For PRs 4 and 5: a counter that has run
  out must be reported as that cause, by name.
- **Refusing, and ending early.** `refuse` takes back only the
  transaction the last call handed out, once; after the walk has ended
  it does nothing, and what ended the walk stands. `finish` reports what
  was handed out and no more: finishing a lenient replay while a
  transaction that follows on is still to come refuses that transaction
  (`DamageCause::Unread`), so the rest is damage, kept aside and
  skipped, and no caller is told of state it did not build. A strict
  replay finished early fails.
- **`refuse` takes a fixed label.** The outcome is a small copyable
  value on every target, and the caller that refuses has the decoder's
  own error in hand to log at that point. PR 4 does not need the error
  carried through the codec, so the type stays `&'static str`.
- **Strict.** The header is there; the mark is the image's, generation
  and count; nothing is stepped over, torn or damaged; the journal ends
  at the file's end or an all-0xFF remainder; and the last number and the
  count are the two the caller gives.

The module denies unchecked indexing, `unwrap`, `expect`, `panic!`,
`unreachable!` and overflowing arithmetic outside tests, divides no
64-bit value, and builds without std. The fuzz target
`log_journal_restore` holds it to: no panic; a consumed length inside the
input; every transaction handed out builds again to the octets it was
read from; the journal built from them replays the same; the highest
number stays inside the bound above; no replay allocates; a journal cut
at a torn tail replays the same and ends clean; ending early comes to
what refusing the next transaction does; and the strict replay accepts
exactly what the lenient one took whole. That last check compares two
runs of one walk, so it tests where the two part (stepping over, a torn
tail, the mark, a missing header, the final number and count), not the
framing they share.

### 13.3 For PRs 3 to 5

- **A blank journal beside a loaded image.** `Head::Blank` is not damage
  to the codec, which cannot know the medium. On file storage the header
  was synchronized before any image existed (§6.4), so a journal that is
  empty, all zero or all 0xFF while an image loads means records were
  lost without a trace: the file store treats it as damage. On flash it
  is legitimate: an erase, then a crash before the header was programmed.
- **A State's Buffer_Size is not a size to allocate.** The codec accepts
  any value to 2^32 - 1 and only clamps its own count of records held.
  The caller holds it to the log's limits before sizing anything from it.
- **A torn write.** PR 4's three logs treat `Tail::TornWrite` as
  `Tail::Torn`: cut the tail, log one line, carry on (§12.2 row 14).
  PR 5's Audit Log treats it as damage (§12.2 row 15): keep the copy of
  the journal, warn, mark the log interrupted, and go on from
  `torn_record_count` so the torn batch's record numbers are never given
  to other records. The codec reports no damage for it; the Audit Log
  store makes it so.
- **A counter at its end** is reported by name (§13.2, the counter).

## 14. As built (PR 3): storage

`log_persistence::storage` holds the `LogStorage` trait with `LogPart`,
`LogLimits` and `LogLengths`, `FileLogStorage` and `LockPolicy` (std),
`MemoryLogStorage` (alloc only) and, for tests, `FaultyLogStorage`.
Nothing calls them yet: the logs still save through `LogPersistence`, so
`log_persistence/file.rs` is still the old backend and the new one is
`log_persistence/storage/file.rs` until PR 4.

### 14.1 The trait

§9 is the trait as built. Where it differs from the first design, and
why:

- **`open` is given the journal's first octets and the limits.** The
  storage is octets only and does not know the object, yet it must create
  the journal with its header (§6.4), so the log hands it
  `journal::new_journal(object)`. A backend over flash keeps those octets
  to program again after it erases the journal. The limits differ by
  family, so they cannot be the backend's constants.
- **`open` reports lengths, and only what it found.** A slot or journal
  that is missing or empty is 0 even though the call then makes it. The
  log can thereby tell a new log (nothing) from a journal lost beside an
  image (§13.3), and sees a part that is longer than its limit without
  reading it. `open` is taken once; a second call is refused.
- **Reads are per part, into the caller's buffer** (lead decision,
  2026-12-11). The first design's `load` returned both slots and the
  journal as vectors: three whole files in memory, sized by the files. A
  `read` returns fewer octets than the buffer holds only at the part's
  end.
- **Bounds.** `LogLimits::new` refuses a limit of zero and one above
  `MAX_PART_LEN`, so `usize::MAX` is not a way to say "anything". A file
  of 50 GiB planted under a slot's or the journal's name is measured
  (`symlink_metadata`), reported by `open`, and refused by every `read`.
  The log treats such a journal as damage: an image and the empty, which
  truncates it where it is. No copy is kept of it: `keep_damaged` refuses
  a journal longer than its limit by its length too.
- **The image is written in parts** (lead decision 12 and 2026-12-11):
  `begin_image` truncates the spare slot, `write_image` writes the next
  part after the last, `finish_image` synchronizes. `abandon_image`
  truncates the slot again and synchronizes that. Appends and syncs may
  come between the parts. Until `finish_image` returns, the slot holds
  no image: part of one fails the image's own checksum, which is what a
  crash between two parts leaves too.
- **`cut_journal(len)`** is not in the first design. §6.5 step 4 cuts a
  torn tail off (truncate, sync). A medium that cannot shorten a journal
  returns an error, and the failure rule then gives the log its other
  way out: an image and an empty.
- **`keep_damaged(most)`** takes the copy's bound from the log: §12.2
  row 8 bounds a copy by the journal's hard cap, which only the store
  knows (it moves with the image's size). The storage holds `most` to
  the journal's limit whatever the caller passes, and refuses a journal
  longer than that limit by its metadata length, before any octet is
  read (`Error::LimitReached`; not a failure). The file backend reads
  the copy into one buffer, at most the journal's limit: the helper that
  places it whole (`durable::publish`) takes a slice, and copying in
  pieces would need a second helper.
- **The mark and the blank journal are arrays**, so a wrong length does
  not compile.
- **`empty_journal` writes the header again with the mark**, as one write
  of 42 octets at offset 0. §6.2 calls the header "never rewritten"; on a
  sound journal these are the same octets in the same sector the mark's
  rewrite touches anyway. It is what repairs a journal whose header was
  damaged or was never written whole: without it such a journal would
  read as damage at every start for ever.

### 14.2 A refusal and a failure

- **Refused, nothing touched, the gate as it was:** a slot other than 0
  and 1; `begin_image` on the slot of the last image this storage
  finished (the newest; before its first, either slot is the log's
  choice), and any `begin_image` after a failure once its image is
  finished, until the journal is emptied; `finish_image` on an image
  with no octets; a second `begin_image`, or `empty_journal`, while an
  image is in progress; `write_image` or `finish_image` with none; an
  append past the journal's limit, or onto a journal without its header
  and mark; a cut outside the journal; a second `open`; any call before
  `open`; and the refusals that are the failure rule itself. These are
  `Error::InvalidArgument`, `Error::LimitReached` or, for a call out of
  order, a `Persistence` refusal that says so.
- **Refused, and the image given up:** an image part past the slot's
  limit. The storage gives the image up as `abandon_image` does (the
  slot truncated and synchronized), so a `finish_image` afterwards is
  refused: an image short of its end must not be finished, least of all
  after a failure, where finishing it would let the journal be emptied
  beside an image that does not verify. The gate stays as it was. If
  the truncate or its sync fails, that is a failure.
- **Failed:** an error from a step of `append`, `sync`, `cut_journal`,
  `begin_image`, `write_image`, `finish_image`, `abandon_image` or
  `empty_journal`. From then on `append`, `sync` and `cut_journal` are
  refused (a sync that succeeded after one that failed would claim what
  it cannot know) until an image has been begun and finished and the
  journal emptied, and `empty_journal` is refused until that image is
  finished: an empty first would drop changes no image holds. A failure
  between the two asks for the image again.
- **An image in progress is given up by any failure**, its slot emptied
  as far as the medium still allows. A checkpoint's image holds what
  storage held; after a failed append the three logs have served more,
  so the image that opens the gate again must be one begun after the
  failure, from memory.
- **Never a failure:** `read` and `keep_damaged`. Neither changes a slot
  or the journal, so nothing about them is in doubt afterwards. What a
  log does when its strict read fails (§6.6 step 2) or when a damaged
  copy cannot be kept is the store's choice (the Audit Log's is PR 5's,
  and the maintainer's).
- An `open` that fails holds no lock afterwards and can be tried again.

### 14.3 Files and the order of steps

`<path>.slot0`, `<path>.slot1`, `<path>.journal`, `<path>.lock` and
`<path>.journal.damaged.<n>`, each the base path with an ending, as
`FileLogPersistence` builds its two.

| Call | Steps, in order |
|---|---|
| `open` | make each missing directory on the way, top down, synchronizing the one above after each; take the lock; measure slot 0, slot 1, the journal; for each slot that is missing: create it empty, `sync_all`; if no slot holds an octet and the journal is missing or empty: create it if missing, write the header and zero mark, `sync_all`; synchronize the directory; list the damaged copies and log an error if there are any |
| `read` | open the part for reading if it is not the part last read; seek; read |
| `append` | open the journal for writing if it is not open; write at its end |
| `sync` | `sync_all` the journal if anything was appended since the last one; close it |
| `cut_journal` | truncate, if there is anything to cut; `sync_all`, if that or an append needs it; close |
| `begin_image` | open the slot; truncate to 0 |
| `write_image` | write the part at the image's end |
| `finish_image` | `sync_all`; close |
| `abandon_image` | truncate to 0; `sync_all`; close |
| `empty_journal` | (create the journal, if the open found it missing beside an image;) write header and mark at 0; truncate to 42; `sync_all`; (synchronize the directory, if created;) close |
| `keep_damaged` | list the copies; remove what a copy cut short left; read the journal's first `most` octets; put the copy in place under a free number, creating only; remove the oldest but the first while more than eight are kept |
| `close` | truncate the slot of an image in progress to 0 and `sync_all` it, best effort; close the part being read, the slots and the journal; let the lock go. No sync of the journal: a log synchronizes before it closes (§16.1) |

- **Names.** After the open no call makes a name, with two exceptions
  that each end in their own directory sync: a damaged copy, and a
  journal that went missing beside an image. A journal or slot deleted
  under a running log is not made again: the calls fail and the log is
  refusing until a restart.
- **Directory syncs.** One that fails with a real error fails the open,
  whether it is of the log's own directory or of a directory the open
  made; one the file system cannot do, and Windows, go on as §6.4 says.
  A directory made in several levels has each level's entry synchronized
  before the next is made, so a power loss cannot leave the lower one
  without the upper.
- **No handle is let go with octets no sync has covered.** Every close in
  the table follows a sync on the same handle, so an error the system
  met writing those octets back reaches that sync and not a later one on
  a new handle, which on Linux would not see it. In particular a
  `cut_journal` with nothing to cut still synchronizes an append that
  has not been, before it closes the journal. The one exception is a
  failed call, which closes everything; nothing counts on those octets
  afterwards, since the gate holds until a new image is whole and the
  journal emptied behind it. A storage dropped with an append no sync
  has covered promised nothing for it.
- **Its own files only.** Every file is opened without following a link
  (`O_NOFOLLOW`, with `O_NONBLOCK` and `O_NOCTTY`; on Windows the flag
  that opens a reparse point as itself), by `durable`'s rule for its
  probe, and what was opened must be a regular file: the slots, the
  journal, the lock file, a damaged copy and its unfinished form. A
  symbolic link, a directory or a device under one of those names fails
  the call with an error that says so; what a link names is neither read
  nor truncated. The old backends could not write through a link, since
  they renamed a new file over the name; a backend that writes in place
  could. The directories on the way to the files are not checked: they
  are the application's.
- **Windows reparse points that are not links.** A file can be a reparse
  point without being a link: deduplicated, compressed by the system, a
  cloud file's placeholder. Opened as itself it would be its stub. So
  `durable::open_as_itself` looks at what the first open got: a symbolic
  link or a junction (what std's `FileType::is_symlink` reports) is
  refused as above; any other file carrying the reparse attribute is
  closed and opened again the ordinary way; the rest is used as opened.
  Between the two opens the name could be given to a link, which std
  alone cannot rule out; it needs write access to the log's directory
  at that instant. `durable`'s own probe is unchanged. This compiles for
  Windows and has not run there.
- **A journal lost beside an image is not given a header at the open.**
  If it were, a start that died before dealing with the loss would leave
  a sound blank journal, and the next start would read a checkpoint cut
  short (row 5), not a loss. Left missing or empty it reads as lost at
  every start until an image and an empty have dealt with it.
- **A journal shorter than its header and mark takes no append** (one a
  first open was cut short on, or one found empty beside an image). The
  log's first act on it is an empty, in both cases.
- **Writes are positioned**, not `O_APPEND`: the same handle rewrites the
  mark and truncates, which an append-only handle cannot do on Windows
  and does at the wrong offset on Linux.
- **Descriptors.** The lock file while the log is open; the journal from
  an append to the sync that covers it; a slot while its image is
  written; one part while it is read, let go by the next call that
  changes anything.

### 14.4 The lock

Two things hold a log, both taken by `open` and held until the storage
is closed (§16.1) or dropped:

- **The operating system's lock** on `<path>.lock`: `File::try_lock`
  (std 1.89; the MSRV is 1.95), `flock` on Unix and `LockFileEx` on
  Windows. It keeps other processes out, and goes when its holder ends,
  however it ends, so a lock file left by a killed process keeps nobody
  out. There is no PID file.
- **A registry, in the process, of the lock files it holds**, checked
  before the system's lock is asked for. It is keyed by the file itself
  (device and inode) on Unix, so another path to the same file is the
  same log, and by the canonical path elsewhere, std having no file
  identity there. The registry is what keeps a second storage in the
  same process out where the system's lock is the process's and not the
  handle's: Linux carries `flock` to an NFS server as a POSIX byte-range
  lock, which a second handle in one process is granted, and which
  closing either handle would let go for both. A registry entry goes
  after the lock file is closed, on drop and on a failed open.

A second opener is refused with `Error::InvalidConfig` naming the base
path, before it measures or creates anything, however often it asks. A
file system without locks is recognized by
`bacnet_types::durable::lock_unsupported` (#3045's rule; public but
hidden, for this). Then the `LockPolicy` given to
`FileLogStorage::new` decides: `Require` refuses the open with
`Error::InvalidConfig`; `WarnIfUnsupported` logs a warning and goes on
with the registry alone. Storage has no default. Maintainer decision
(2026-12-11): the Audit Log refuses on a file system without locks
unless the application opts in, so any constructor PR 5 adds that builds
storage from a path defaults to `LockPolicy::Require`.

Deleting a held lock file lets a later opener past both: it makes a new
file under the name, which nobody has locked and the registry does not
know. That is the usual limit of a lock file; the files are the
application's to leave alone.

### 14.5 Damaged copies

`<path>.journal.damaged.<n>`, `n` in decimal from 1.

- **What counts as a copy:** a regular file, by the directory entry's
  own type, whose name ends in such a number as written (no sign, no
  leading zero, at most 2^32 - 1). Anything else under such a name (a
  directory, a link) is not a copy: it is neither counted toward the
  eight nor removed, it does not move the numbering, and the number it
  holds is passed over.
- **Numbers.** A new copy takes the lowest number above every copy kept
  that nothing else holds. The newest copy is always among those kept,
  so a number is never given out again while any copy remains.
  **Numbers do not wrap.** When a copy holds 2^32 - 1 (one a second for
  136 years, or a file put there by hand), `keep_damaged` is refused
  with `Error::LimitReached` and an error is logged naming that file;
  moving it away is the remedy. Since a failed copy is not a failed
  call, the log is not stopped by it.
- **Whole or not at all.** The copy is made by `durable::publish`,
  creating only: a temporary file, synchronized, then a hard link under
  the copy's name, which never replaces anything, then the directory. A
  number found taken at that moment is passed over for the next. Where
  the file system has no hard links (FAT and exFAT, on the SD cards of
  embedded gateways; recognized by `durable::link_unsupported`, and only
  then) the copy is written to `<copy>.partial`, created new,
  synchronized, renamed to the copy's name once nothing holds it, and
  the directory synchronized. A power loss inside that leaves a
  `.partial` file, which is no copy to any listing and is removed by the
  next `keep_damaged`. Under the log's lock no other storage takes the
  name between the check and the rename.
- **The bound.** The copy is in place before any is removed. Then, while
  more than eight copies are kept, the lowest-numbered but the first
  goes: the first copy and the seven most recent stay. A removal that
  fails is logged and left for the next keep, which removes down to
  eight again; so does a ninth left by a crash between the two steps.
- A copy's name is the journal's own file name and a number, so it lies
  in the journal's directory. A journal with no octets is not copied.
  `FileLogStorage` logs an error at each open while copies exist, and a
  warning naming each copy as it is kept.

### 14.6 What stays with the store (PR 4)

- **The disk bound and the hard cap** (§12.1 decision 2, §12.2 row 12).
  Storage holds the journal and an image to `LogLimits`, which the store
  sets to its family's slot cap. When a checkpoint is due, the hard cap
  below that limit, and the appender's wait at it, are the store's. So
  is the bound it passes to `keep_damaged`.
- **Which slot is the spare**, the counter, the cadence, the backoff,
  the size of an image's parts and when to abandon one. The storage
  only refuses the slot it finished last (§14.2); at a start, which
  slot holds the newest image is known to the store alone.
- **What the Audit Log does** on a file system without locks, and when a
  damaged copy cannot be kept (PR 5). Both are a store-side choice here:
  the lock policy (§14.4), and an error from `keep_damaged` that is not
  a failure. For PR 5, `keep_damaged` is called before the resync image
  and the empty, so a copy that fails leaves the files as they were
  found. Maintainer decision (2026-12-11): the Audit Log then leaves the
  journal untouched, refuses new records, retries, and reports. This
  puts the copy ahead of the image, where §6.5 step 5 lists it after:
  the storage takes either order, and its crash tests run this one.

### 14.7 One engine, and the fault model

Every backend is the same engine (`storage/engine.rs`) over a private
`Medium` (`storage/medium.rs`), whose calls are single steps: measure,
read, create, write at an offset, append, truncate, sync, sync the
names, keep or remove a copy. The engine alone decides their order.
`FileLogStorage` supplies files, `MemoryLogStorage` vectors, and
`FaultyLogStorage` (hidden, behind `test-support`) vectors with a model
of durability laid over them:

- A part's octets are durable as of its last sync; a part created since
  the last sync of the names may be gone.
- A power loss keeps any subset of the changes since, and the last write
  it keeps may have arrived in part, or as a file already lengthened and
  zero where the octets were to go.
- **A hole.** A later write kept where an earlier one was dropped leaves
  zeros in the earlier one's place, as a file system that allocates late
  leaves them. For two appends no sync has covered, the journal then
  holds zeros the length of the first and some or all of the second.
  Lenient replay reads that as a torn tail when no octet of the second
  arrived (zeros to the end), and otherwise as **damage**
  (`HeaderChecksum`, with real octets after the part that failed), by
  the rule of §12.2 row 14. Everything a sync had covered is replayed
  either way. The codec is unchanged. **PR 4 decides what the three logs
  do with it**: by today's rule they would keep a damaged copy and skip
  numbers after an ordinary power loss, which row 14 set out to avoid
  for a torn write; the Audit Log synchronizes every batch, so it has
  no two appends in doubt at once.
- **A sync that fails proves nothing**, then or later. The changes it
  was to cover stay in doubt for good, whatever a later sync returns;
  only changes made after it become certain by that later sync.
- **A damaged copy** is whole under its name or absent: its octets are
  written under a name that is not a copy's and then put in place. A
  copy put in place or removed since the names were last synchronized
  may be there or not.

So the crash tests run the order that ships, and a sync dropped from the
engine fails them. They cut every step of: a first open; appends with a
sync; a checkpoint with an unsynchronized append; the checkpoint after
it, into the other slot; a checkpoint abandoned after two of its three
parts, and the one that then runs through; a resync after a failed
append, and after a failed sync; a torn tail's cut; the replacement of a
lost journal; a damaged start (copy, image, empty); and the keeping of a
ninth copy. For each state the model allows, a start picks the newest
image that verifies, replays leniently, and must reach a state between
what had been promised durable and what had been handed over, with no
transaction applied in part; outside a hole there is no number skipped
and no damage but a header or mark that was itself being written. It
must then take another transaction. A copy is the journal it was made
of, whole, in every state. The image in these tests is a stand-in with a
checksum, written in three parts; the logs' own images come with PR 4.

### Not verified

- **On Windows and Linux nothing was run** by the author: the file, link
  and lock tests ran on macOS, and the other two are left to CI. That a
  lock is gone at once when a Windows process is killed is not promised
  by the platform; the tests wait for it there. The link tests make a
  symbolic link on Windows only where the process may, and show nothing
  where it may not.
- **The registry on NFS** was tested with the system's lock stubbed out,
  not on an NFS mount; the Windows key is a canonical path, which two
  hard links to one lock file would defeat.
- **Hard links reported as unsupported** was injected, not met on a FAT
  volume; which error each platform returns there was read from
  documentation.
- **That `sync_all` reaches the medium**, and what a real file system
  leaves after a power loss, is the model's assumption, not a test.
- **A directory with thousands of logs**: each open lists it once for
  damaged copies, which grows with the square of the number of logs.

## 15. As built (PR 4): the Trend, Event and Trend-Multiple logs

`log_persistence/store.rs` (the log's side, under the database guard),
`store/delta.rs` (what changed, as entries), `store/writer.rs` (every
storage call after the start), `store/replay.rs` (the one function that
applies an entry, and what a start reads) and `store/start.rs`.
`LogPersistence<R>` and `FileLogPersistence` are gone; each log has
`with_storage(instance, name, buffer_size, Arc<dyn LogStorage>)`. The
Audit Log is untouched and still commits whole images through
`AuditLogPersistence`.

### 15.1 Order of operations

**Append.** A hook on the log's side (a record landing, the server's
pass, a setter) compares the log with the state it handed over last and
queues the difference as entries: Append for each new record, State for
the counts and flags, Settings for the kept settings. Nothing in the
buffer tracks changes. A difference no entry expresses (a
`restore_log_buffer`, a purge, records that do not follow on) queues an
image from memory instead. The writer turns what is queued into one
transaction under the next number and appends it. When the writer ran
behind and more is queued than the journal may hold at once (the queue
may hold 1 MiB, a small log's journal 128 KiB), it appends a run of the
queued changes at a time, each run as long as fits, with a checkpoint
before each run there is no room for. Each queued change ends at a state
the log served, so each run does. Only a single change longer than a
whole journal is refused and answered by an image from memory.

**Sync.** The log's side asks for one when `records` records have been
queued since the last request, when `interval` has run since the pass
that first saw an unsynchronized change, and at stop or drop. The writer
synchronizes the journal and then appends a sync marker (§15.3). A
staged write of a kept setting is one transaction and one sync, answered
when the sync returns.

**Checkpoint.** Due when the journal reaches the larger of 64 KiB and
the last image's length, run by the writer when nothing else is queued:
read the valid slot and the journal back from storage, replay strictly
to exactly the last number and count written, write the image under
that last number into the spare slot, synchronize the slot, then write
the mark, cut the journal and synchronize it. A replay that does not
come to what was written writes nothing and queues an image from memory.
Between parts it gives way to a caller waiting under the guard and to a
queue half way to its bound. At the hard cap, twice the checkpoint size
(at most the slot cap), it runs through, and the record that found the
journal there waits for it under the guard (§12.2 row 12).

**Resync.** After any storage call fails, the writer refuses every pass
until an image written from memory has landed: the next number of the
counter, the spare slot, synchronized, then the journal emptied with
that image's mark. The log's side queues it at the next hook, then on a
backoff of 1 s to 60 s counted by the server's pass, and at stop or
drop. The same image answers a queue past 256 transactions or 1 MiB.

**Start.** In two phases. The first only reads: open the storage (which
takes the lock and creates what is missing), read both slots and the
journal, choose the image, replay leniently, fit Buffer_Size, and hand
the state to the log object, which may refuse it. A refused start has
written nothing. The second acts on what was found: cut a torn tail or
an uncovered failure (§15.3); finish an empty a checkpoint left; for
damage keep the copy, warn, write the image, empty the journal; for a
new log, a 0.16 image, a journal lost beside its image or a changed
Buffer_Size, write the log as it stands in memory as an image under the
next number and empty the journal. The start's storage calls run on the
constructing thread; every later one on the writer.

### 15.2 The counter and the slots

The writer owns the one counter. A number is spent when it is taken,
whether or not the call succeeds, since a failed append may have written
its transaction whole. A checkpoint's image takes the number of the
last transaction folded in and spends none. After damage, or a lost
newest image, the counter goes on above the highest number that
verifies anywhere in the journal, not the last one applied. At 2^64 - 1
the writer refuses (`Error::limit_reached`). Only the slot that does not
hold the newest image known whole is ever written.

### 15.3 The hole (§14.7), decided

**Rule.** After each journal sync that covered an append, the writer
appends a sync marker: a transaction holding one Settings entry with no
octets, 25 octets in all. It changes nothing when replayed, is valid in
format version 1, and the strict replay accepts it. At a start, a header
or body that fails its checksum is damage only if a marker transaction,
numbered above the last one applied, verifies somewhere after it;
otherwise the journal is cut at the failure exactly as a torn tail is,
with no copy, no warning and no record number skipped (transaction
numbers can be: see "After the cut").

**Why it is sound.** A marker is written only after a sync returned, so
a marker found whole after a failed transaction proves a sync covered
the failed octets: that is damage to synchronized data and is reported.
A hole only ever forms among appends no sync covered, and no marker can
follow those except the unsynchronized marker of the sync before them,
which lies before them in the file. So an ordinary power loss never
leaves a damage report, and a number out of order, an entry that does
not fit or a bad mark stay damage whatever follows.

**The trade-off.** Damage is reported only while a marker still
verifies after it. Media damage that takes a failed transaction and
every marker after it is cut silently, whether or not a sync had covered
it. Two cases: the transactions of the very last sync, when a power loss
kept that sync's marker from becoming durable; and, with no power loss
at all, damage to the journal's last sector, which holds the newest
marker together with the transactions before it. Each costs at most
about one cadence of synchronized records, lost with no copy and no
warning. That is acceptable for these three logs, whose unsynchronized
tail may cost as much anyway, and never for the Audit Log (§15.7).
Without a format change no rule decides these cases from the file alone.

**After the cut.** When a whole transaction lies after the failed one
(the hole proper: T1 applied, T2 lost, T3 kept), T3's number is spent
and the counter stands above the last number applied. Replay takes a
transaction only when it follows the one before by one, so nothing
appended after a cut at T2 could be numbered both above T3 and next
after T1. The start therefore does not cut: it writes the log as an
image under the next number of the counter, into the spare slot, and
empties the journal behind it, the resync path of §15.1. Until that
image is whole the files are as they were found, and a start cut short
does the same again; once it is whole it is newer than everything in
the journal, and a start that finds the old journal beside it finishes
the empty. No number is reused in any of those states, because nothing
is appended before the image and its mark are durable. The rule is
general: a start leaves a journal open for appends only with the
counter at the last number applied, and writes an image otherwise. A
plain cut (torn tail, torn write, or a failure with nothing whole after
it) meets it; every other finding already writes an image or finishes
an empty at the image's own number. The cost is 25 octets per
sync: at the default cadence a quarter of an octet per record, and for
a log sampled slower than its interval 25 octets on each record (see
the figures below). Octets a peer chooses cannot hide damage: content
that happens to spell a marker can only turn a cut into a report.
`Tail::TornWrite` is unchanged and is still cut (§12.2 row 14).

### 15.4 Damage and record numbers

On damage the count moves as §6.5 says, past every number the journal
shows was given out. A trend or event record's number is not stored: it
is its position counted back from Total_Record_Count. So when the count
moves on by k, the records kept are numbered k higher than before; they
are not left with a gap, which the buffer and ReadRange by sequence
number cannot express. No new record takes a number the journal shows
a lost one had. What holds for a reader: one that resumes at or below
the recovered count sees kept records again under higher numbers,
before the LOG_INTERRUPTED record, and misses none. Records that were
served from memory and never synchronized leave no trace in the
journal, so their numbers are given out again after any restart, as in
0.16; a reader already past the recovered count can miss the records
that reuse them. This is the nearest the three logs come to "skipped,
never given to other records" (§6.5, §12.2 row 7); the Audit Log stores
each number and is not affected. Decision (maintainer, 2026-12-11): the
count moves on and the kept records renumber; filling the gap with
status records was the option not taken.

### 15.5 Smaller decisions

- **The image is schema version 4**: version 3's octets with a presence
  octet before the Description, the only version written, so 0.16
  refuses every image this build writes (`UnknownVersion`). Versions 1
  to 3 load. A 0.16 log is written again at generation g + 1 into the
  spare slot; the old image stays in the other until a checkpoint.
- **No image verifies.** With a journal header, a zero mark and no
  transaction it is a first open cut short and is done again. With a
  mark above zero or a transaction it is damage and the log starts as
  configured, past the numbers given out. Slots that hold octets none of
  which load, with no journal, are a 0.16 log damaged in both slots:
  refused, as 0.16 refused it.
- **A blank journal beside an image this build wrote** means the
  journal was lost: a warning, then an image and an empty journal.
- **A failed damaged copy** is a second warning and no more for these
  logs; the copy is still attempted first, so PR 5 can refuse there.
- **A changed Buffer_Size** is written as an image of the fitted log at
  the start, not a State entry: one path for every start that changes
  the stored state, and nothing depends on replaying at the old size.
- **The interval** counts from the pass that first sees an
  unsynchronized change, since nothing under the guard reads a clock.
- **Buffer_Size 0** on a durable log: every record is a difference no
  entry expresses, so each is an image.
- **The slot bound.** `with_storage` refuses, before it opens storage, a
  Buffer_Size whose full buffer of the family's largest stack-made
  records cannot fit a slot, as 0.16 did (828,251, 178,426 and 15,848
  records). No allocation is sized from a State's Buffer_Size. An
  application that adds records longer than the stack makes can still
  build a log whose image is too long to write; the image is then
  refused by the codec, and the store warns and retries on its backoff,
  as 0.16's failed commit did. Closing that needs a per-record length
  bound in `add_record`, which is a behaviour change left out here.
- **Old octets after a new image.** The storage ends a slot at the
  image's last octet, so a shorter image leaves none behind; the image
  decoder itself refuses an image followed by anything, as damage. Both
  are pinned by tests.
- **Storage is released when the log is dropped**, not when its writer
  thread has exited, so a log dropped and built again on the same files
  never meets its own lock.
- **`snapshot::log::recover`** is public: what a start would serve from
  two slots and a journal, with no storage and nothing written. The
  restore harness and the fuzz crate use it.
- **`log_restore` fuzz targets** start from the two slots with no
  journal; the journal codec has `log_journal_restore`. A target that
  feeds both to `recover` is left for later.
- **The in-memory "commits inline" test mode** of the old store is gone;
  tests settle the writer instead.
- **The upgrade page.** The site has one guide per release, written when
  the release is cut; the migration fragment carries §6.4's text for it.

### 15.6 Figures

Octets handed to storage per new record, full log, default cadence, over
two checkpoint cycles (`benchmarks/tests/log_persistence_octets.rs`,
memory storage). The figure depends on scheduling: the writer thread
puts what is queued into one transaction, so between 1 and 100 records
share a transaction's 20 octets of framing, and a journal that fills
more slowly puts more records between two checkpoints. "Seen" is what
runs on one machine gave; "At most" is every record in a transaction of
its own, which the test derives from the parts it pins exactly (a
record's entry octets, the image's octets, one marker per sync, no
early checkpoint):
`(n * (entry + 20) + ceil(n / records per sync) * 25 + 2 * (image + 24)) / n`
at the fewest records `n` two cycles can hold.

| Log | Records | 0.16 | Seen | At most |
|---|---|---|---|---|
| Trend Log | 1,000 | 265 | 61 to 67 | 79 |
| Trend Log | 10,000 | 2,650 | 83 to 100 | 112 |
| Event Log | 1,000 | 1,060 | 262 | 276 |
| Event Log | 10,000 | 10,600 | 265 | 268 |
| Trend Log Multiple | 1,000 | 408 | 95 to 109 | 114 |
| Trend Log Multiple | 10,000 | 4,080 | 114 to 121 | 140 |
| Trend Log, each record synchronized | 1,000 | 26,500 | 111 | 112 |
| Trend Log, each record synchronized | 10,000 | 265,000 | 160 | 161 |

Above 64 KiB of image a record is written about twice plus its framing
(the journal grows to the image's size before each checkpoint), which is
maintainer decision 2's bound. The append that asks for a sync allocates
for its own record under the guard (3 to 7 calls on the trend logs, 61
on an Event Log alarm), where 0.16 copied the log. `Benchmarks.md` is
PR 6's.

### 15.7 For PR 5

§16 builds the points below on `close`, on stop and on the last
hand-over, and §16.7 corrects the first point.

- `LogStore`, the writer and the replay are generic over the record
  type through `SnapshotRecord`; the Audit Log needs its own delta
  (Replace, Receipt) and its own `Replaying` rules, not a new writer.
- **One synchronized transaction per batch**: the staged path here
  already appends one transaction and synchronizes before answering
  (`store/staging.rs`); the Audit Log uses it for every batch. It has no
  two unsynchronized appends, so it needs no sync marker, and must not
  apply §15.3's cut: for it a failed checksum is damage with or without
  a marker, and `Tail::TornWrite` is damage. Both choices sit in one
  function (`replay::finding`), which wants a policy argument.
- **Lock policy** is the caller's argument to `FileLogStorage::new`.
- **A copy that cannot be kept**: `Starting::finish` calls
  `keep_damaged` before any write and today turns its error into a
  warning; PR 5 returns it instead, leaves the journal, and has the log
  refuse records and retry.
- **The in-place wait that abandons a checkpoint** is here: a checkpoint
  gives way between parts to a waiter under the guard.
- **A journal longer than its cap** is not read at a start: it is
  damage with nothing known past the image, so the count does not move,
  and when the copy also fails the unread journal is emptied all the
  same. These logs accept that; the Audit Log must refuse there.
- **Release at stop.** The server's `stop()` calls
  `DurableWrites::release_storage` on every object after its saves have
  run. Under the database guard a log only makes its last hand-over if
  it was not made (queued, no storage call) and stops handing over; the
  `StorageRelease` it returns is finished on the blocking pool with the
  guard let go: wait for the writer (an image a failure left owing
  included), then drop the journal's handle on the storage, so the lock
  is free when stop returns whoever still holds the server or the
  database. The store itself stays in the log, marked released, so the
  log answers as before (reopened, written settings and their
  precedence over setters, cadence, generation); it stores nothing
  more, warns once when it then takes a record, and refuses
  `set_commit_cadence` by that name. The writer thread stays parked
  until the log drops. When the database holds a Trend Log, Trend Log
  Multiple or Event Log (or cannot be read to tell), stop waits for the
  guard (a read in flight lets go well inside the wait), then warns and
  leaves a task to release when the database is free; a database with
  none of them is not waited for, as before (#2617 pins that a stop
  does not wait for an application's guard). As PR 4 built it the
  server could not tell a log with storage from one without until it
  had the write guard, so a log without storage brought the wait too;
  §16.4 changed that. One bound of 5 s covers
  stop's earlier wait for the tasks releasing dropped local writes and
  every wait for the guard after it: each takes what the ones before
  left. Only the guard is timed, never storage. The wait
  for storage has no limit,
  as stop's wait for saves has none, with a warning naming the objects
  after 5 s and every 30 s. Before this the lock went only when the log
  object dropped, which after a stop happens on the blocking pool some
  time later; a server started at once on the same files was refused
  about one time in ten. The Audit Log has the default, which does
  nothing, and needs the same once it has a lock.
- **`LogStorage::close` is PR 5's** (lead decision): idempotent, drops
  the lock, and every later call is refused, so that a release does not
  depend on who else holds a clone of the storage. Today the lock goes
  when the last handle on the storage drops: a caller that keeps its own
  keeps the storage open.
- **Stop, for PR 5.** The server's `logs_at_stop` matches the three log
  types and must include the Audit Log once it holds a lock (or key on
  "holds a lock" instead of the type). `StorageRelease::finish` should
  return a `Result`, so that a failed final Audit Log save shows at
  stop. And `journal_final` at the hard cap still blocks under the
  database guard, through `wait_for`: the last hand-over waits for the
  checkpoint there.
- **The counter rule** of §15.3 ("After the cut") holds for any record
  type: PR 5's start must write an image, not append, whenever a
  transaction verifies past the last one applied.

### Not verified

- **Windows and Linux** were not run by the author; cross-target clippy
  only. The tests read storage through `MemoryLogFiles`, and the file
  tests read only after the log has been dropped.
- **Throughput.** The hook builds the log's state for the comparison on
  every record; no benchmark of records per second was run against 0.16.
- **A real power loss** on a real file system: the crash tests run the
  storage's fault model (§14.7), holes included.

## 16. As built (PR 5, first part): closing a storage, stop, and the writer

PR 5 was split, with the storage's close and the stop changes
first, once the Audit Log's part proved larger than §10 and §15.7 took
it to be (§16.7). This part is
what §15.7 and PR 4's reviews asked of the code the three logs already
run on; nothing of the Audit Log's persistence changes in it. Paths are
in `crates/bacnet-objects/src/log_persistence/` unless a crate is named.

### 16.1 `LogStorage::close`

A required method, with no default: a backend that forgot it would keep
its lock, and the trait is new in this release, so nothing outside the
tree implements it yet.

- **What it does.** One engine implements it for every backend
  (`storage/engine.rs`): mark the storage closed, empty the slot of an
  image in progress, close the part being read and all three parts,
  release the lock. It returns nothing and cannot fail. A second close does nothing,
  and in particular does not touch a lock a later storage has taken on
  the same files.
- **Afterwards every call is refused**, `open` included, as a refusal
  (§14.2) that says the storage was closed. A closed storage is spent:
  the files are opened again through a new one. That is what makes the
  release independent of handles: a caller that kept a clone of the
  `Arc` holds an object that can do nothing.
- **It does not synchronize.** A log makes its last hand-over, which
  asks for a sync, and waits for its writer before it closes; an append
  no sync covered at a close was promised nothing, as with a drop
  (§14.3). An image begun and not finished is given up as a failure
  gives one up (§14.2): its slot, which is the spare one, is truncated
  and synchronized, best effort. As first built the close left the part
  where it stood. No start read that as an image, but the next one
  passed the slot over as damaged and warned of it; an empty slot reads
  as no image (§17.5).
- **A storage closed before it was opened** is never opened.
- **Who calls it.** The writer's side of a log, when the log lets go of
  its storage or is dropped (`store/writer.rs`, `WriterSide::close`):
  before, it dropped its handle, and the lock went only if that was the
  last. And a start that fails after its `open` succeeded (another
  object's image, a slot that is refused, a storage call that fails, the
  log object refusing the state): `store/start.rs` holds the opened
  storage in a guard that closes it unless the start comes through. A
  refused `open` itself closes nothing, so the storage that asked can
  ask again; that is §14.4's rule and unchanged.

### 16.2 What a release says

`StorageRelease::finish` returns `Result<(), Error>`
(`durable.rs`). `StorageRelease::new` takes the steps as a closure that
returns that result. Dropping a release still runs it, with the result
discarded.

A log's release (`store.rs`, `LogStore::release`) waits for its writer
to be idle, then looks at the queue it shares with the writer: an error
when the writer is refusing (a storage call failed and the image that
answers a failure has not landed) or when anything is still queued. Then
it closes the storage, in either case. The error is
`Error::Persistence` (`BackendFailed`) and says that storage failed,
that the write which answers a failure did not land, and that storage
may not hold the log as it was last served. "May": a failed checkpoint
or marker loses no record, and if the image that should have answered
it then fails too, every change is still in the journal; the release
cannot tell that case from one that lost records, so it claims neither
(§17.5). The call that failed was logged by the writer when it failed,
and `Error` is not `Clone`, so the release does not carry it.

### 16.3 What stop reports

Decided in this PR: **`BACnetServer::stop` returns the failure, after it
has done everything else.**

- `finish_releases` (`bacnet-server`, `server/storage_release.rs`, moved
  out of `durable_writes.rs` for the file-size cap) logs a warning per
  object whose release failed, with the object and the error, and
  returns those objects.
- `stop` keeps them in the server (`unsaved_at_stop`) and goes on: runs
  end, the notification drain, the transport's cleanup. Only a stop that
  gets through all of it returns
  `Error::Persistence(BackendFailed)` naming the objects, and it takes
  the field as it does, so the report is made once and a second `stop`
  returns `Ok`. A stop cancelled in between, or one that returns the
  transport's cleanup error, keeps the report for the stop that
  finishes.
- When stop could not have the database guard and left the release to a
  task (§15.7), nobody is left to return anything to: the warning is the
  report.
- An endpoint session keeps a server's stop error and returns it from
  its own stop when its dispatch ended cleanly (`bacnet-endpoint`,
  `session.rs`); that needed no change.
- **Python.** `BACnetServer.stop()` raises `BacnetError` with that text.
  The binding keeps its server on an error from stop, as it does for a
  cleanup error, so a second `stop()` returns and finishes the shutdown.
  The files are free after the first.

The storage is closed and its lock free in every one of these cases. A
log whose last save failed is not kept open for a retry: storage that
failed twice in a row is not made better by holding its lock, and the
state on it is one the log handed over earlier (§8).

### 16.4 Which databases stop waits for

`BACnetObject::holds_storage_lock` (default `false`; the method and
the logs' answers are behind `durable-writes`, §17.5, and the
endpoint's and the server's wrapping objects, which always build with
that feature, pass it on) says whether the object
holds storage that shuts other openers out. The three logs answer with
`DurableLog::stores`: built on storage, and not yet let go of it.
`logs_at_stop` asks every object through a read guard instead of
matching three object types. Two things follow: a log without storage no
longer brings stop's wait for a held database (§15.7 had it bring the
wait, since the type could not tell), and the Audit Log joins by
implementing one method once it holds a lock. A database that cannot be
read is still taken to hold one.

### 16.5 The last hand-over at the hard cap

`LogStore::hand_over` made an appender wait for the writer's checkpoint
when it found the journal at its hard cap, including the hand-over
`release_storage` makes under the database guard at stop. It no longer
waits when the hand-over is `SyncWhen::Now`: the last one at a stop or a
drop, and storage put back after a dropped staged write. The change is
contained because nothing depended on that wait: the writer's `append`
runs the checkpoint through itself before a run the journal has no room
for (§6.6, §15.1), and what follows a `SyncWhen::Now` hand-over waits for the
writer off the guard (the release's `finish`, the drop's last sync, the
staged path's own wait). The wait an ordinary appender makes at the cap
is unchanged: it is the back-pressure of §6.6.

### 16.6 The writer

- **The queue's buffers go back and forth.** The writer took the queue's
  `Pending` with `mem::take`, so the log's next hand-over grew three new
  vectors. It now swaps in the emptied one from its last pass
  (`Journal::taken`) and keeps the one it took for the next. A buffer
  that a burst grew is cut back to 16 KiB of entries' octets and 256
  entries before it is kept (`Pending::recycle`), so one burst does not
  pin its high-water mark for the log's life. The append that asks for a
  sync now makes 3 allocation calls on a Trend Log (was 6), 4 on a Trend
  Log Multiple (was 7) and 58 on an Event Log alarm (was 61), in
  `benchmarks/tests/log_persistence_octets.rs`, whose ceilings moved to
  4, 5 and 59.
- **A journal the image already holds.** `empty_journal` writes the mark
  and then truncates. A power loss between the two can leave the mark of
  the newest image followed by transactions that image holds. Replay
  passes over them and finds the journal sound with nothing to apply,
  and PR 4's start left them there. They then counted against the
  journal's room until the next image, and a journal full of them
  refused the first change that did not fit: the writer's checkpoint
  before a run is skipped while no transaction follows the image, there
  being nothing to fold, so the change was refused, the gate closed, and
  an image from memory healed it. The start now empties such a journal
  (`store/start.rs`: a sound journal, or one cut at a torn tail, in
  which nothing follows the image), with the image's own mark, as it
  finishes an interrupted checkpoint. Not when the start is to write an
  image anyway, or when a number above the last applied was seen (§15.3,
  "After the cut"): an image answers those and empties the journal
  behind it.

### 16.7 The Audit Log: what the second part has to build

Of what follows, the image family is built (§17), and so is the Audit
Log's family with its image and its reading (§18, which also records
where a choice below was taken differently). The object, the server and
the bindings are not. It is here so that the Audit Log's part starts from what
the parts before it found, and so that its open choices can be taken
before it is built.

**A premise of §15.7 does not hold.** Its first point reads the store,
the writer and the replay as generic over the record type, with the
Audit Log needing only its own delta and replay rules. They are generic
over the record, but fixed to the three logs' image: `Journal<R>`,
`store/start.rs` and `store/replay.rs` build, encode and decode
`LogSnapshot<R>` through `log_persistence::codec`, bound a slot by that
codec's `MAX_SNAPSHOT_BYTES`, count records in 32 bits and number them
by `SequenceCycle::Unsigned32`, and `LogState` is the three logs'
settings. The Audit Log's image is `AuditLogSnapshot`, with its own
codec, a 64-bit count, receipts, the parent and member state, and a
bound of 10,000 records; its record numbers are stored in the records.
So the Audit Log first needed the image family abstracted out of the
writer, the start and the replay (what an image is, how it encodes, what
a transaction's entries do to it, what the mark's count is), and then
the Audit Log as a second family. About 45 files name
`AuditLogPersistence` or `FileAuditLogPersistence`, which go.

**Fixed by decision** (§12.1 and the maintainer's answers of 2026-12-12
on the issue): every batch synchronized before it is served or
acknowledged, with no setting; the journal up to the image's size and
never under 64 KiB; a damaged journal at a start keeps a numbered copy,
warns and moves the record counter past the highest number in any later
valid entry; a higher schema version, written at the first open, so an
older build refuses the files; CRC-32 only, with the journal's version
step kept for #3061; no file locks means a refusal unless the
application opts in; a copy that cannot be kept leaves the journal
untouched, and the log serves what it loaded, refuses new records,
retries on a timer and at each start, and reports through its
reliability and a warning. Lead decisions: a torn write at the tail is
damage; §15.3's cut is never applied; the first copy and the seven most
recent are kept; a journal over its cap is refused; the appender waits
at the hard cap.

**In the shared code**, for that policy: built in the part before the
Audit Log's (§17). `replay::finding` reads the family's policy (no
marker cut; a torn write is damage), `Starting::finish` returns
`keep_damaged`'s error where the three logs warn, a journal longer than
its cap refuses the start, and the counter rule of §15.3 holds as it
stands for every family.

#### The plan for the Audit Log (PR 5c)

Nothing here is built. Each point gives the approach intended and what
it costs; "Choice" marks what the decisions above leave open, with the
option recommended first. The plan starts from one fact found in the
code: the Audit Log already stages every change. A batch, a write of
Enable, Buffer_Size or Description, and a purge each build the next
state, queue its commit on the log's writer thread, are awaited by the
request with the database guard let go, and are taken by the log only
once the commit is durable (`audit/staging.rs`). Only what a commit *is*
changes: one journal transaction and a sync, in place of a whole image.

1. **The family.** `AuditLogs: ImageFamily` beside `Logs<R>`, in
   `store/audit.rs`: snapshot `AuditLogSnapshot`; codec
   `audit::persistence::codec` at a new schema version; 64 MiB a slot,
   as now; `SequenceCycle::Unsigned64`; every switch of `Policy` set.
   Its applier takes Append (the record with its number), Replace (a
   record still held, rewritten in place), Receipt (a completed
   confirmed request), State (Enable and Buffer_Size, which a peer may
   write on this log, so unlike the three logs' applier it resizes),
   Settings (the written Description) and Purge. `Pending` gains
   Replace and Receipt and carries 64-bit numbers. Cost: about 350
   lines of applier and queue, and the crash tests of §11 run again for
   this family. The writer, the start and the replay are not touched.
2. **Synchronized before acknowledged.** The staged commit stays, with
   its three steps unchanged: stage under the guard (no storage call),
   wait for the writer without it, take the state under the guard
   again. The writer's job for a stage is "append this transaction,
   then synchronize" (`Wake::synchronized`), and the stage's wait ends
   when the sync has returned. The request's task waits, never a
   runtime worker: the server awaits the wait as it does today. An
   application's own `add_record`, a purge or a setter called on the
   object waits in place on the calling thread, as today; the PR
   checks that no binding makes such a call on its event loop. A record is
   in neither Record_Count, a ReadRange nor an AuditLogQuery until its
   stage is taken, so nothing unsynchronized is served. Cost per
   batch: one append and one `sync_data` of the journal, against today's
   whole image written and synchronized; §16.7's figures are measured
   in that PR.
3. **Batching.** One stage at a time, as now: a request that finds one
   staged gets `Busy` and waits without the guard, so records arriving
   while a sync runs form the next batch, one batch per request. The
   server's own reporter already groups its records before it hands
   them over (`audit_batch_queue.rs`).
   *Choice:* (a) keep one stage at a time (recommended: no new code on
   the path every acknowledgement depends on; throughput is one request
   per sync); (b) group commit, where every request staged while a sync
   runs shares the next transaction and sync. (b) is about 300 more
   lines in `staging.rs` and a second crash matrix, and is worth it only
   if a site sees many peers logging to one device at once.
4. **How long a request waits.** As today there is no limit of the
   log's own: the wait ends when the sync returns or fails, and
   `stop()` ends the request. A peer whose APDU timeout passes first
   sends again, and the receipt stored with the first batch answers the
   repeat without storing twice.
   *Choice:* (a) no limit (recommended: a limit turns slow storage into
   refused records, and the peer's own timeout already bounds what it
   sees); (b) a bound, after which the request is refused though its
   batch may still land, which the receipt then has to reconcile.
5. **A sync that fails.** The request is refused and the log keeps
   serving the state before the batch, as today. The writer refuses
   from then on, and the next stage first writes an image of the served
   state from memory (the shared resync), which empties the journal;
   until that lands every new record is refused (point 6). A failed
   append may still have written its transaction whole. If power is
   lost before the image lands, the next start replays it, and the
   record the sender was refused is then served; its receipt is in the
   same transaction, so the sender's repeat is answered and not stored
   twice. That is `durable`'s existing rule that storage may lead the
   served state.
   *Choice, numbers after a failed sync:* (a) the number of a record
   whose append was tried and failed is not given to another record:
   the next record skips it, and a reader sees the gap (recommended; it
   is the damage rule applied to the one case where storage may hold a
   record nobody was told of; at most one batch's numbers per failure,
   since later stages are refused before they are numbered); (b) reuse
   the number, as today's whole-image commit does, accepting that a
   `.damaged` copy or a start after a power loss may show another
   record under it.
6. **"Refuses new records"**, for a log that owes a damaged copy or
   whose storage failed and has not been written again. Nothing is
   dropped without a report:
   - *a peer's ConfirmedAuditNotification:* an Error PDU, class DEVICE,
     code OPERATIONAL_PROBLEM: what a failed commit answers today
     (#1366), so a peer that retries keeps the records. *Choice:* (a)
     that error (recommended); (b) class RESOURCES with a no-space
     code, which says more than is known; (c) no answer, leaving the
     peer to time out, which hides the state;
   - *a peer's UnconfirmedAuditNotification:* there is no answer to
     give. The records are not stored; the log counts them and warns
     once per refusing period with the count. This is the one source
     that loses records, and the standard's service leaves the sender
     no way to learn it. *Flag for the maintainer:* accept, or have the
     device stop accepting the unconfirmed service for a log in this
     state;
   - *the server's own reporter:* its delivery to the local log gets
     the error and takes the path of a failed delivery: the records
     stay in its failure queue, are tried again, and its Reliability
     shows it (`audit_reporter_failure.rs`). That queue is bounded;
     what it does when full is today's behaviour
     (`audit_historical_loss_tests.rs`) and is not changed, and the PR
     checks that it reports what it drops;
   - *local and Python calls* (`add_record`, the purge, the setters,
     writes of Enable, Buffer_Size and Description): `Err` with
     `Error::Persistence(BackendFailed)` and a text naming which of the
     two states the log is in; Python raises `BacnetError`.
   Reads, ReadRange and AuditLogQuery serve what was loaded.
7. **What a reader sees.** Reliability is served on every Audit Log
   with storage (today only one that forwards serves it), and
   Status_Flags' FAULT follows it.
   *Choice of value while a copy is owed or storage has failed:* (a)
   UNRELIABLE_OTHER (recommended: none of the standard's values names
   storage, and this one claims nothing false); (b) PROCESS_ERROR; (c)
   COMMUNICATION_FAILURE, which a forwarding log already uses for its
   parent and would then mean two things. With (a), a forwarding fault
   and a storage fault at once show the storage fault. A warning is
   logged when the state is entered and when it clears.
8. **The copy that cannot be kept.** 5b's `Starting::finish` refuses
   and closes the storage, which gives up the lock. The decision wants
   the journal untouched and the copy tried again on a timer, so 5c
   changes that one return: a refused finish hands the `Starting` back,
   storage still open and locked, and the log keeps it. The log serves
   what `read` loaded, refuses records (point 6), and calls `finish`
   again from the server's pass, after 1 s doubling to 60 s (the three
   logs' resync backoff), and at each start by construction. Nothing is
   read again: the files cannot have changed under the lock. When the
   copy lands, the finish goes on as for any damage and the log takes
   records. Cost: `finish` takes `&mut self` or returns the start in
   its error; about 40 lines and the test of §11.
9. **No lock support.** `LogLimits` gains `require_lock`; the engine's
   open refuses, as a refusal, when the medium cannot lock and it is
   set. `AuditLogObject::with_storage` sets it unless the application
   called `allow_unlocked_storage(true)` on the builder (Python:
   `add_audit_log(..., allow_unlocked_storage=False)`). The three logs
   pass `false` and keep the warning.
10. **Schema and migration.** The image stays `RBALOG01`; the version
    goes to 5, written always. Versions 1 to 4 load as now. The files
    keep their names: 0.16's `<base>.slot0` and `.slot1` are the two
    slots `FileLogStorage` opens for the same base path, and it adds
    `.journal` and `.lock`. The first open finds an old image and no
    journal, which is `Finding::Upgrade`: it writes the image again as
    version 5, one generation on, in the other slot, and the journal
    behind it. 0.16 and earlier read versions up to 4 and refuse a
    sound slot of an unknown version without falling back to the older
    slot, which is the "old builds refuse" asked for; a test holds the
    0.16 reader's rule to the new slot, as `start_tests.rs` does for
    the three logs. 0.16 chose the slot to write by the generation's
    parity; the shared writer writes the spare one; both load the
    higher generation, so the two agree on every pair of slots.
    Breaking: `AuditLogPersistence` and `FileAuditLogPersistence` go
    (about 48 files name them), and `AuditLogObject::new` takes an
    `Arc<dyn LogStorage>`. Python's `add_audit_log(storage_path=...)`
    keeps its signature and gains the opt-in of point 9.
11. **Without std.** There is no file backend and no writer thread. The
    application gives the log a `LogStorage` of its own; the writer's
    pass runs on the calling thread, as the three logs' does there, so a
    stage's wait is over when the stage call returns and "synchronized
    before acknowledged" holds trivially. Whether the medium locks is
    the backend's affair (point 9 applies to it unchanged). The
    firmware images do not link the Audit Log today; the flash delta is
    measured in that PR.
12. **Stop.** `holds_storage_lock` answers as the three logs' does, and
    the log's `release_storage` returns a `StorageRelease` whose result
    is the failed last save (§16.2, §16.3). Both come with the store.
13. **A torn tail.** *Choice, and the one place where the lead decision
    leaves room:* the journal's codec tells two torn shapes apart.
    `Tail::TornWrite` (a last transaction whose header verifies and
    whose body does not, or a failed header followed only by fill) is
    damage under the policy as built. `Tail::Torn` (fewer octets than a
    header, a header naming more octets than follow, or a remainder of
    zeros) is still cut without a copy. With every batch synchronized
    before it is acknowledged, either shape can be an append that power
    cut off before its sync, which nobody was told of. (a) Keep the
    split (recommended: a short tail is by far the common power-loss
    shape and holds nothing a sync covered, so a copy and a warning at
    every such restart would train operators to ignore them); (b) treat
    both as damage, so that every restart after a power loss mid-append
    keeps a copy, warns and skips numbers.
14. **Size.** The applier, the queue's two entries, codec version 5 and
    the store are about 900 lines; moving the object, the server, the
    endpoint, the CLI and the bindings off `AuditLogPersistence` is
    mostly mechanical but wide. If non-test insertions pass 1,500, the
    seam is: first the family, the codec version and a public
    `snapshot::audit_log::recover` with the fuzz target extended to it
    (nothing reaches storage through it yet); then the object, the
    server and the bindings.
15. **Tests and figures**, as §11 lists them: a
    power cut at every step of append, sync, checkpoint and cut, with
    every acknowledged record present afterwards and no number reused;
    torn tail; damage in the middle; the copy that cannot be kept, and
    its recovery; no lock support; a journal over its cap; the 0.16
    reader's refusal; stop's report; a reopen right after stop, in Rust
    and Python; `log_journal_restore` under this family's policy; and
    octets and syncs per record at 1,000 and 10,000 records against
    0.16, with allocation calls per record.

### 16.8 Not verified

- **Windows and Linux** were not run by the author; cross-target clippy
  only. The file test of `close` opens the files through a second
  storage only after the first was closed, and reads nothing a storage
  holds.
- **A failed last save from Python**: the binding's `stop()` is
  documented from the Rust path it calls; no Python test injects a
  storage failure, there being no hook for one in the wheel.
- **A stop that returns a transport cleanup error and is then retried**
  with a failed log is reasoned from the code, not tested.

## 17. As built (PR 5b): the image family

The second part of PR 5 was split again (§16.7): this part draws the
image family out of the writer, the start and the replay, with the three
logs as the one family, and changes nothing they do. The Audit Log is
the next part. Paths are in
`crates/bacnet-objects/src/log_persistence/store/` unless a crate is
named.

### 17.1 One writer, and a trait for the image

There is one writer (`writer.rs`), one start (`start.rs`) and one
reading of stored octets (`replay.rs`), each generic over an
`ImageFamily` (`family.rs`). The counter, the spare slot, the
checkpoint, the image from memory, the retry gate and the rule that a
journal takes appends only at the number replay expects next exist once.
A family is a type with no value; it gives:

| Part | In the trait | The three logs (`logs.rs`, `Logs<R>`) |
| --- | --- | --- |
| The image | `Snapshot`, `encode`, `decode`, `WHAT`, `SCHEMA_VERSION`, `MAX_IMAGE_OCTETS`, `written_version`, `generation`, `set_generation` | `LogSnapshot<R>` through `log_persistence::codec`; version 4; 256 MiB |
| The applier | `Replaying: Apply` (`image`, `apply`, `into_snapshot`), made by `replaying` | `Replaying<R>`, moved from `replay.rs` unchanged: Append, Purge, State, Settings; Replace and Receipt refused |
| The count | `CYCLE`, `total_record_count`, `set_total_record_count` | `Unsigned32`; the 64-bit count narrowed with saturation, as before |
| The policy | `POLICY` | `Policy::AT_CADENCE`: no switch set |

The shared code carries every count in 64 bits, which is what the
journal's codec and the mark already held; the family narrows it. The
queue the writer takes (`delta.rs`, `Pending`) is the journal's entries
with their octets and is the same type for every family; the Audit Log
adds its two entry kinds to it.

What stays with the family, outside the trait: its side of the store.
For the three logs that is `LogStore<R>`, `LogState`, the delta
(`delta::push`), the cadence, the staged writes and the hooks, all as
they were. Two steps of the start moved there with them, since they
are the three logs' and not every family's: making the configured
state when storage held none, and fitting the state to the configured
Buffer_Size. `start::read` now returns the state as read; `LogStore::open`
fits it and tells the start when the fit changed it
(`Starting::owe_image`); `Starting::finish` returns the image it
wrote, if any, and the store works out the state storage then holds.

### 17.2 The policy

`Policy` is four switches, each naming what the stricter family does
and each read in one place:

| Switch | Read in | Unset (the three logs) | Set |
| --- | --- | --- | --- |
| `no_sync_markers` | `Journal::sync`; `replay::finding` | a marker after each sync; a failed checksum with no marker after it is a hole, cut (§15.3) | no marker; every failed checksum is damage |
| `torn_write_is_damage` | `replay::finding`, `replay::recover` | `Tail::TornWrite` is cut | it is damage (`DamageCause::TornTail`), and the count also moves past what the torn octets show (`Replayed::torn_record_count`) |
| `copy_failure_refuses` | `Starting::finish` | warn and go on to the image | the start is refused with `keep_damaged`'s error, files as found |
| `over_cap_journal_refuses` | `replay::recover` | damage: copy, warning, image | the start is refused |

Against the sketch this started from:

- `cut_holes` and `markers` are one switch. The cut is safe only where
  the writer appends a marker after each sync, and a marker serves
  nothing but the cut, so no family could set one without the other.
- `oversize_change` is not in the policy. The writer refuses an append
  the journal cannot hold for every family (`Journal::append`), and
  refuses from then on until an image lands. Answering that with an
  image from memory is the three logs' side (`LogStore::queue_change`),
  not the writer's, so there was no shared code for a switch to turn.
  The Audit Log's side will refuse the batch (§16.7, point 5).
- The count width is the cycle: one constant, not two.

No production code sets a switch in this part. A family made in
`policy_tests.rs` (the Event Log's image with every switch set) holds
each switch from both sides: the same octets, or the same failing
storage, read under each policy.

### 17.3 Nothing the three logs do has changed

`golden_tests.rs` pins the octets, written by the code before this part
(the commits that add the fixtures come before the one that adds the
trait, and the fixtures are not touched after them):

- the files each of the three logs leaves after a run of records,
  settings of both kinds, a purge, a stop and start by a peer, a
  restart and records past Buffer_Size (slot 0 and the journal, as
  fixtures), and after one more restart at a smaller Buffer_Size (both
  slots and the journal);
- every state of storage through the long run of `journal_tests.rs`
  (two checkpoints), as one length and CRC-32 over all of them;
- what each kind of start writes: a sound journal, a torn tail, a hole,
  damage with its copy, a journal lost beside its image, and a first
  open on each of the five images 0.16 wrote.

Every run settles the writer after each step, and has a restarted log
record its owed interruption before its first record, so the octets do
not depend on how the writer's thread is scheduled (the two hand-overs
of a restart's first record are one transaction or two by that). No public item changed: the
family, the policy and the applier are `pub(crate)`, and
`snapshot::log::recover` returns what it did.

### 17.4 What the fuzz target covers

`log_journal_restore` reaches `replay::recover` through
`snapshot::log::recover`, now under `Logs<R>`'s policy. The Audit Log's
policy parses nothing differently (the switches act on what the same
walk found), so the target needs no second mode until that family has
its own applier.

### 17.5 Three things from the review of the first part

- **The release's error** claimed that the log's last changes were not
  in storage. After a checkpoint or a marker that failed, followed by
  an image that failed too, they are. It now says what is known: storage
  failed, the write that answers a failure did not land, and storage may
  not hold the log as last served. Stop's error, its warning and the
  documents say "may" with it (§16.2).
- **`close` empties an image in progress** (§16.1), so the next start
  finds an empty spare slot and passes over nothing.
  `release_tests.rs` begins an image beside a log, drops the log and
  holds the next start to no slot passed over.
- **`holds_storage_lock` is behind `durable-writes`** in the trait
  itself. The two wrapping objects are in crates that always enable the
  feature, and the forwarding table's check reads the trait's source, so
  both still cover it. A build without the feature has one entry fewer
  in each object type's table: the twelve object-heavy firmware
  images are 24 to 56 octets of flash smaller than after the first
  part, and the others are unchanged.

Stop's wait for a held database was described as what was left of
"those same 5 s" before the 5 s had been introduced; `shutdown.rs` and
`docs/rust-api.md` now say that one bound of 5 s covers the wait for
release tasks and the wait for the guard after it.

### 17.6 Not verified

- **Windows and Linux** were not run by the author; cross-target clippy
  only. The golden tests read fixtures and memory, and no file a
  storage holds.
- **The set side of each switch** is held by the test family only. No
  log runs under it until the Audit Log does.

## 18. As built (PR 5c, first part): the Audit Log's family

The Audit Log's part was cut once more, at the seam §16.7 named, because
the whole of it passes the size a review can hold. This part is the
family, its image, the queue's entries, the policy the review of §17
asked for, and the reading of an Audit Log's files without a file. It is
closed and unused: `AuditLogObject` still saves whole images through
`AuditLogPersistence`, and no log runs under the new policy outside the
tests. The second part puts the object on `LogStorage` and removes that
trait (§18.9). Paths are in
`crates/bacnet-objects/src/log_persistence/store/` unless a crate is
named.

### 18.1 The family

`AuditLogs` (`audit.rs`) is the second `ImageFamily`. Its image is
`AuditLogSnapshot`, always written as version 5 (§18.2), in a slot of at
most 64 MiB; its numbers run round 64 bits; its policy is
`Policy::ACKNOWLEDGED`, every switch on the side of a log that has
answered for what it stored.

Its applier reads a whole transaction before it changes anything: every
entry is decoded first (a record must decode and encode back to the
same octets), and the changes are then made with a list of what each
one replaced, so a transaction with an entry that does not fit is taken
back whole and is damage. What each entry does:

| Entry | Applied as |
|---|---|
| Append | the record under its number; with no room, the oldest is dropped |
| Replace | the held record of that number takes the new octets; a number not held does not fit |
| Purge | every record dropped; the count stays |
| State | Buffer_Size (dropping the oldest past it) and Enable; its count must be the log's (the journal codec's rule), and a size past 10,000 or a field an Audit Log lacks does not fit |
| Settings | one octet, 0 for no written Description or 1 followed by its UTF-8 text; an empty entry (the three logs' marker) does not fit |
| Receipt | inserted as the live path inserts it (retention, then the oldest of 256); one the log already holds does not fit |

`audit/journal_family_tests.rs` holds each row to the function the log
itself makes that change with.

A transaction that leaves a state no slot holds (an image past 64 MiB)
does not fit either. Without that a replay could build a state that no
checkpoint can write: the checkpoint fails into the writer's refusal,
the image from memory fails the same way, and the journal fills behind
it. The journal and the image are each bounded by the slot, so the two
together reach twice that; the log that wrote a journal never served
such a state, but checksums alone do not say who wrote one. The applier
measures the image once, by encoding it before the first transaction
it applies, and keeps the figure exact through each step (a step pays
for encoding the records it drops). A start with an empty journal pays
nothing. The three logs' applier has no such bound; their image is
written from memory after a refusal, which their side bounds.

The undo of a Receipt keeps what taking it took out of the list (those
past their retention, the oldest of a full list) with the index each
was at, and not a copy of the list.

### 18.2 Version 5, and numbers that skip

Version 5 of the image is version 4's payload with one difference: the
Description is preceded by an octet saying whether there is one, so a
log with a journal can hold "none written" as a state and not as the
absence of a field. `decode` reads versions 1 to 5. `encode` (the
public one the old persistence uses) still writes 3 or 4, so nothing a
0.16 build must read changes in this part; version 5 is written only by
the family. A build that reads up to version 4 refuses a version 5
image by its version, with its checksum sound: that is the downgrade
refusal, and `an_image_of_0_16_is_written_again_as_version_5_which_0_16_refuses`
holds it by the pre-5 reader's rule.

The check on record numbers is looser for version 5 only: they must
rise (forward by less than half the cycle), and the newest is at or
before Total_Record_Count. A log that skipped numbers (damage, §18.4; a
failed append, lead decision 5) holds such records. Below version 5
the numbers are consecutive and end at the count, on encode and on
decode, as before: no build that reads those versions takes anything
else, so nothing it would refuse is written under an older version's
number.

For the same reason the journal codec no longer decides whether a
Replace names a held record by counting back from the total
(`snapshot/journal/replay.rs`): with skipped numbers that count is
wrong. It still refuses a Replace into an empty log or ahead of the
count; which numbers are held is the applier's check.

### 18.3 One queue for both families

The writer's input stays one type, `delta::Pending`. Its entries are
now the journal's: Append and Replace with 64-bit numbers, Purge, State,
Settings and Receipt. The other choice was a queue type for each family
behind the trait; it was not taken because the journal has one entry
enum for both, the writer's swap of buffers (§16.6) and its accounting
stay one piece of code, and the three logs' side pays nothing but the
wider number (their golden files and digests are unchanged, §18.7).

The three logs fill the queue through `delta::push` as before. The
Audit Log's side fills it through `Pending::transaction()`, which takes
one entry at a time and ends in `end()`. Three things are refused
there, before anything is queued and with nothing left in the queue: a
transaction longer than the journal's limit of 4 MiB, an empty one, and
one with an entry the codec would refuse (a record or settings past
1 MiB, a record numbered 0, a receipt key that is empty or past its
cap). Each entry is held to the codec's own check as it is pushed, so
what `end()` queues, the writer's codec builds. This answers the
review's point about an oversize batch: for this family it never
reaches `Journal::append`, so it cannot set the writer refusing or
force an image from memory.

The writer, for its part, never joins queued transactions into one
longer than that limit, for any family (`Journal::append`). The first
cut of this part did not hold that: the room for a run was the
journal's alone, so two queued transactions of 3 MiB in a log whose
hard cap is 6 MiB or more were joined into one the codec refused, after
its number was spent, and both failed. The three logs never came near
it only because their queue is bounded at 1 MiB.

For the acknowledged family the writer joins nothing at all
(`Policy::one_transaction_a_change`): one request's change is one
transaction. A transaction applies whole or not at all, so joined, one
request's entry that does not fit at a replay would take another
request's change with it, and damage to the one would lose both. With
one stage at a time (lead decision 3) more than one is seldom queued,
so joining would save little. The three logs' writer still joins a run
it fell behind on.

That limit is new for the Audit Log. Today a batch is bounded only by
the image; from the second part on, the changes of one request have to
fit one transaction of 4 MiB. One record is at most 1 MiB, so a record
always fits; a notification carrying more than about four of the
largest records does not, and is refused whole.

`MIN_HARD_CAP` is the family's floor under the journal's hard cap: for
the Audit Log, the header and one transaction of the limit. Without it
a new log's cap (twice 64 KiB) is under one large record, which could
then never be appended. The three logs' floor is 0: their cap is as it
was.

### 18.4 What a start reads as damage

For this family, by its policy:

- **A blank journal beside an image** (`blank_journal_is_damage`, new).
  The three logs replace a lost journal with a warning. Here every
  transaction in it was acknowledged, so it is `DamageCause::Blank`:
  reported, and answered by an image. There is nothing to read a later
  number from, so the count moves by the journal's bound (maintainer,
  2026-12-12: "Move the count by the journal's bound"): the most
  records a journal under this log's hard cap can have held, which is
  the hard cap less the header, divided by the 13 octets of the
  shortest Append entry (its kind, number and length, with a record of
  no octets, and no transaction framing counted). The hard cap is taken
  beside the longest slot found, sound or not, since the newest image
  sets it and may be the one that failed to load. For a new log that
  is 4 MiB over 13, about 322,000 numbers. No lost record's number is
  given out again and a reader sees the gap. The image and the journal
  header the start writes end it: the next start finds a journal and
  moves nothing. With no octets there is no copy; octets that are no
  journal (erased flash) are kept as one. The three logs' count stays
  where the image left it.
  A damaged newer slot beside a blank journal loses two journals'
  numbers: those the damaged image had folded in, and those written
  after it. The bound covers both through its margin only. No Audit
  record encodes in under 14 octets (its timestamp takes 12 and its
  datum's tags 2), so no Append entry is under 27, and each of the two
  journals, which ran beside an image no longer than the longest slot
  and so under no larger a cap, held at most (cap − header) / 27
  records: fewer together than (cap − header) / 13.
- **A last transaction torn as it was written.** Its header verified,
  so it carries its number. That number is no longer free: the counter
  goes past it (`replay.rs`), so the image the start writes is not
  numbered as the transaction kept in the damaged copy is. The record
  count moves past what the torn transaction's header covered, as §15.4
  has it.
- **The same under a mark older than the image**, where a checkpoint
  wrote its image and not yet the mark. Whole transactions there are
  the image's already and the journal is emptied. A torn one's number
  was never verified with its body, so nothing says the image holds it,
  and the journal is kept as damage. The fuzz target found this case
  read as a journal to empty; its input is the seed
  `audit-torn-write-under-an-older-mark`. A failed append answered by
  an image from memory, with the power lost before the mark, reads this
  way too: a report with nothing lost.
- **A count read out of damage moves the count forward only**, for
  every family. A mark for a later image, or a later transaction, can
  name a count more than half the cycle on, which is behind in numbers
  that come round. The count then stays where the replay left it. Taken
  as read, an Audit Log image under such a count does not encode, and
  the log could not start; the fuzz target found that too (seed
  `audit-count-behind-out-of-damage`). The three logs renumber, so for
  them this only stops a jump of more than 2^31.
- **A tail that was never a whole header** stays an ordinary cut, with
  no copy (lead decision 13); under this policy the cut is logged at
  info with the number of octets dropped.
- **A journal past its limit** refuses the start, and **no marker rule**
  is applied, both as §17.2.

A journal cut at the end of a whole transaction reads as a clean end
under every rule here. Telling it from one belongs to tamper evidence
(#3061).

### 18.5 A copy that cannot be kept

`Starting::finish` now returns `Unfinished` on failure. For a family
whose policy refuses on a failed copy, `Unfinished::CopyOwed` hands the
whole start back, with the storage open and locked, the slots and the
journal as found, and the error. Calling `finish` on it again tries the
copy again and nothing before it. Dropping it closes the storage. The
three logs get `Unfinished::Failed` or start, as before.

This is the piece lead decision 8 needs: the second part holds the
`Starting` while the log serves what was loaded, and retries from its
pass on a timer of its own.

### 18.6 Reading without files

`snapshot::audit_log::recover(object, slots, journal)` is the public,
I/O-free reading of an Audit Log's files as a start reads them: the
state, the count to go on from, and whether damage was found.
`VERSION_JOURNALED` names version 5. The fuzz target
`log_journal_restore` reads its journal that way too, beside a version 5
image built from its setup, when the setup has 64-bit numbers and an
image; the oracle is in the target's module documentation
(`crates/bacnet-objects/fuzz/src/journal.rs`). Five seeds cover a sound
journal of the family's entries and each thing only this family reads
as damage, and two more are the inputs of the two faults the target
found in this part (§18.4).

### 18.7 The three logs

Nothing they write has changed, but for the bound on a count read out
of damage (§18.4): the golden files and digests of §17.3 pass unchanged. Two runs were added and pinned by the code before this
part: a storage call that fails and the image from memory that answers
it, and a start on a journal whose image already holds its transactions
(whole, and with a torn tail), for each of the three logs.
`policy_tests.rs` holds the new switches from both sides. The warning a
damaged start logs says that the count stayed, when nothing was
skipped.

### 18.8 Tests of the family

`audit_tests.rs` drives the family through the shared writer with a
stand-in for the object, one call at a time and no thread. A script of
every kind of change is run with a power cut armed at each storage
step in turn; after each cut, a start on what storage then holds must
load every change that was acknowledged before the cut, and must hand
out no record number or transaction number that storage has seen. The
same script is run with each step failing instead, which is the skipped
number of lead decision 5.

### 18.9 Left for the second part

Not built, and not decided beyond the decisions already recorded on the
issue:

- `AuditLogObject` on `LogStorage`: staging as transactions, one stage
  and one sync a request, the refusing state, the number of a failed
  append skipped on the object's side.
- The memory queue for unconfirmed notifications that arrive while the
  log refuses, and its bound in records and octets. The bound is not
  chosen in this part, because nothing here holds a notification.
- Reliability while a copy is owed or storage has failed; the copy's
  retries from the pass; the error each source of records gets.
- The lock: a file constructor of the Audit Log's own that takes the
  allow-unlocked option, and a storage with no lock and no option
  refused.
- `logs_at_stop`, `holds_storage_lock` and `StorageRelease::finish` for
  the Audit Log.
- Removing `AuditLogPersistence` and `FileAuditLogPersistence`, the
  server and the bindings, the Python option, the changelog's breaking
  entries and the migration note.
- The measurements (octets and syncs a record, allocation calls).

Conditions on the second part, from this part and its review:

- **Acknowledge on the sync, not at the end of the pass.** When a
  pass's sync returns and the checkpoint after it fails, the pass
  reports the failure today, though the transaction is in storage. The
  change must not then be reported as unstored: a notification sent
  again would be stored twice, and its numbers skipped twice. The pass
  has to say which stage failed.
- **No reply held behind a checkpoint.** The request is answered after
  the sync; the checkpoint follows.
- **A copy that can never succeed** (the damaged copies' numbers spent)
  sets Reliability, and is not only a warning.
- **The upgrade from `FileAuditLogPersistence`'s file layout and lock**
  is tested through the object.
- **ReadRange by sequence number over a buffer whose numbers skip** has
  to be read against the gap and tested with one. AuditLogQuery copes
  already.

The blank journal's count (§18.4) is in one place, `recover` in
`store/replay.rs`, beside the other counts read out of damage.

### 18.10 Not verified

- **Windows and Linux** were not run by the author; cross-target clippy
  only.
- **No log runs the family.** Everything here is held by tests that
  drive the writer directly, by the fuzz target and by the applier's
  comparison with the live functions.
- **The upgrade from a 0.16 image** is tested at the family (a version
  3 or 4 slot loads, and the first image written is version 5), not
  through the object.


## 19. As built (PR 5c, second part, first PR): the Audit Log on its journal

The Audit Log runs the family of §18. The second part is cut in two
PRs at the object's constructor: this one moves the object, removes the
old persistence and moves every caller with it, since the object no
longer takes an `AuditLogPersistence` and keeping that trait beside
`LogStorage` would be the shim the greenfield rule forbids. The next PR
adds what the log does while storage refuses, below.

### 19.1 A change, its sync and its answer

`AuditStore` (`store/audit_store.rs`) holds the writer and the start
for one log. The object builds each change, or each request's changes,
as one transaction under its own state, tries it on the applier
(`Replaying::try_apply`, the measure a replay takes, so a change that
would leave the image past 64 MiB is refused before it is queued, not
met by a start as damage), and queues it with a job that appends it and
synchronizes the journal (`Wake::answer_first`). The job's outcome is
the request's: the change is applied to the state served, and the
request answered, only once that job came back `Ok`.

- **Acknowledged on the sync.** A pass now names the step that failed
  (`Stage`: resync, append, sync, checkpoint). A checkpoint that fails
  after the pass synchronized the journal fails the job no more: what
  it was asked to store is stored. The writer refuses from then on, as
  after any failure, and logs the failure itself.
- **No answer behind a checkpoint.** The checkpoint an append makes due
  runs in a job of its own after the answer (`Wake::checkpoint_only`),
  and gives way while a change waits (`Queue::presses`). Under a
  steady stream of changes it therefore runs only when the journal
  reaches its hard cap (4 MiB for a new log), where the append runs it
  through first and that one change waits for a whole image. That is
  the price of never holding an answer behind a checkpoint otherwise;
  PR 6 measures it.
- **Numbers.** A change whose job fails is refused with DEVICE /
  OPERATIONAL_PROBLEM and its record numbers are spent: the object
  moves Total_Record_Count past them, so no later record takes one.
  A change refused before it is queued spends none. The numbers a log
  holds may therefore skip; version 5 allows it (§18.2), and a start
  checks a log's state with the journaled rule. ReadRange by sequence
  number computes the place of a number as if none were skipped,
  checks it, and searches the ring when it holds another, as it does
  past a gap; AuditLogQuery reads newest first below the number given,
  so a gap changes nothing for it. A ReadRange whose reference number
  is a spent one names no record and returns nothing, whichever way it
  counts (lead decision on the review); the object's rustdoc and the
  migration note tell a client that resumes from a number to start
  again from the last one it read, by time, or with AuditLogQuery.

### 19.2 After a failure

The first change after a failure asks for an image of the state served,
from memory, and is queued behind it, failing with it if it fails.
While that image fails the log refuses changes, and the server's pass
(`Timed::advance_monotonic_time`) writes it again after a wait that
doubles from 1 s to 60 s. Once one lands the wait starts from a second
again at the next failure. Each refusal is DEVICE / OPERATIONAL_PROBLEM,
as before; nothing is held yet (§19.5).

That image takes the place of whatever is queued, so it must never
drop a change the log may still answer for (review B1). Two guards:

- **No image while a change is staged.** The pass writes none while a
  staged change is open: its job may have stored it (its sync returned
  before the checkpoint failed) or may yet, and an image of the state
  served, which lacks it, would take it out of storage before the
  request takes it. The pass after it settles, or outlives its
  lifetime, writes the image.
- **A dropped change fails its job.** `AuditStore::resync` counts the
  times it drops queued transactions (`Queue::dropped`), and each
  change's job carries the count from when it was queued
  (`Wake::queued_at`). A job that finds the count moved fails, even
  though the image it wrote landed, so its change is refused and its
  numbers spent; it does not set the writer refusing, since storage
  is sound. The log then queues another image at once, taken after
  the numbers were spent, because the journal's appends must follow on
  from the image's count: without it the next change's numbers would
  leave a gap a start reads as damage.

Tested through the object in `audit/journal_staged_tests.rs` (a staged
batch whose job runs after a failed checkpoint and a pass; a staged
write stored before its checkpoint failed, then a pass; a stray image
queued ahead of a staged batch), and the power-cut and failed-call
matrices of `audit/journal_tests.rs` now run staged batches and staged
Enable writes, with a pass between each job and its request's finish.

Total_Record_Count can go back across a restart in one case: the
log spent numbers in memory (a failed change) and the image that
carries the new count never lands before the device stops. The next
start then serves the count storage holds, and gives out again the
numbers spent in memory. None of them was ever a record served or
acknowledged, so no client can hold one, and no stored record shares a
number; fixing it would need a sync of the count on every failure,
which is the image that just failed.

### 19.3 Storage, the lock and the upgrade

`AuditLogObject::new` takes an `Arc<dyn LogStorage>`;
`AuditLogObject::with_file(.., base_path, lock)` makes a
`FileLogStorage` with the `LockPolicy` given, as the three logs'
storage takes it: `Require` refuses to open on a file system without
locks, `WarnIfUnsupported` opens with a warning (maintainer decision
2026-12-11). Python's `add_audit_log(..., allow_unlocked_storage=False)`
maps the keyword onto the policy. A backend of the application's own
opens whether or not it can keep other writers out; the next PR has
it say which (§19.5). 0.16 kept the log in `<path>.slot0` and `.slot1` and had no
lock file; those slots open as they are, the start writes the log again
as version 5 in the other slot and starts `<path>.journal`, and the log
holds `<path>.lock` from then on. 0.16 refuses the version 5 slot. A
log lets go of its storage at stop as the three logs do
(`holds_storage_lock`, `release_storage`, `StorageRelease::finish`); a
release whose image from memory did not land says so. A log that let go
refuses records, where the three logs take them unstored: an Audit Log
acknowledges nothing it has not stored.

### 19.4 Measured

From `benchmarks/tests/log_persistence_octets.rs`, a record of 92 octets
in its journal entry, over one checkpoint cycle: 114 octets handed to
storage per record in a log of 1,000 records and 136 in one of 10,000
(the image written at the checkpoint spread over the records before
it), with one journal sync per record and two more per checkpoint.
`add_record` makes 55 allocation calls, 7,119 octets, on the caller's
thread, at 100, 1,000 and 10,000 records alike; 0.16 copied every
record held.

Under a steady stream of changes the writer reads a chunk of the
journal that a checkpoint then has no use for (the review's note on
the chunk read). It is left as it is, for PR 6 to measure with the
other checkpoint costs.

### 19.5 The next PR

Built in the next PR; see §20.

- **First: a backend declares how it keeps other writers out**
  (maintainer decision on the review: "Backend declares its
  exclusion"). `LogStorage::open` reports one of three cases, an OS
  lock held, a single-writer device by design, or none, in a small
  public enum such as `WriterExclusion { Locked, SingleWriter, None }`.
  Every backend states its case, with no default: `FileLogStorage`
  reports `Locked`, or `None` when it fell back under
  `WarnIfUnsupported`; the memory and test backends state theirs; the
  medium engine gives a `Medium` a way to say. The Audit Log refuses
  `None` with a clear error unless the application chose
  `WarnIfUnsupported`; the three other logs warn and carry on. It is a
  breaking change to the trait, with a migration line for custom
  backends. It moved out of this PR because this one passed the
  1,500-line bound with the review's fixes (about 1,535 non-test
  inserted lines against dev before it).
- The memory queue for unconfirmed notifications that arrive while the
  log refuses (maintainer decision 2026-12-12), its records numbered
  and written when storage is back. Its bound is one named constant
  of 1 MiB in encoded octets (lead decision on the review). Past it
  the newest notifications are dropped, counted and warned about,
  which keeps the records from the start of the outage and follows the
  maintainer's words that further ones are dropped.
- Reliability UNRELIABLE_OTHER while the log refuses or a copy is owed.
- A start whose damaged-journal copy fails: today the log refuses to
  open (`Unfinished::CopyOwed` becomes an error). The next PR keeps the
  `Starting`, serves what was read, and retries the copy on the same
  timer and at each start; a copy that can never be kept (`NumbersSpent`)
  sets Reliability.

### 19.6 Not verified

- **Windows and Linux** were not run by the author; cross-target clippy
  only.
- **The cost of a checkpoint run through at the hard cap** under a
  steady stream is not measured (§19.1).

## 20. As built (PR 5c, second part, second PR): while storage fails the Audit Log

This PR builds §19.5 in its order, plus two points from the review of
the first PR. Each item is one commit, and so is each fix from this
PR's own review (§20.2, §20.7, §20.8).

### 20.1 A backend says how it keeps other writers out

`LogStorage::open` returns `LogOpened`: the parts' lengths and a
`WriterExclusion` (`Locked`, `SingleWriter` or `None`), which every
backend states, with no default. `FileLogStorage` reports `Locked`, or
`None` where the file system has no locks and
`LockPolicy::WarnIfUnsupported` let it open; the memory and fault
backends report `Locked`; a `Medium` says through `take_lock`.
`LockPolicy` moves out of the std-only lock module into the storage
module. The start reads the report: the three logs warn of `None` and
open, and the Audit Log refuses it (`InvalidConfig`, storage closed)
unless given `WarnIfUnsupported`, which `AuditLogObject::new` now takes.
The warning moves from the file lock to the start, which names the log.
Breaking for custom backends, with a migration note.

### 20.2 Unconfirmed notifications held in memory

While storage fails the log (`AuditStore::storage_fault`: the writer's
fault, cleared only when an image from memory lands, or an owed copy),
a peer's unconfirmed batch is held in memory (`audit/held.rs`),
unnumbered and unstored, and staging it returns `AuditBatchStage::Held`.
That covers the time an image is queued or being written: a batch then
is held, not staged behind an image that may fail, and a failed image
spends no held number. The bound is `MAX_HELD_NOTIFICATION_OCTETS`,
1 MiB measured as each notification's encoding. Memory use is several
times that: each held notification is kept decoded, a struct with its
own allocations, and its length sits in a `VecDeque<usize>` beside it;
a build without std sizes its heap for that. Past the bound the newest
are dropped: a notification that does not
fit is not held, and is counted in `held_notifications_dropped()`. A
warning names the count each time it reaches a power of two, which
limits the rate. Once an image has landed, what is held is staged
ahead of any newer batch, at the server's pass or the next staging, in
chunks of at most one peer batch (256 notifications or 64 KiB, the
server's caps on one request), since each notification is checked
against the records held under the database guard; the next chunk
follows once the one before has settled. If a chunk's job fails, its
notifications go back to the front of the queue, their numbers spent.
Records taken while an image is queued or written, local ones and
confirmed batches (also during the try of an owed copy), are staged
behind that image and so numbered ahead of earlier held notifications.
Held notifications the log no longer takes once storage is back (Enable
turned off, or they no longer fit) are dropped and counted, with a
warning of their own.

Held notifications, once stored, are forwarded to a parent log, as
Clause 12.64.13 has a log with Member_Of do for every record it
collects (#3088; §20.10 has how). In this PR they were not: the server
built a forward only on the request path, which a held batch leaves
before it is stored (maintainer decision 2026-12-13, follow-up #3088).

Nothing held is answered as stored. A confirmed batch is never held and
keeps DEVICE / OPERATIONAL_PROBLEM; the server's request path refuses a
`Held` it gets for a confirmed batch; local and Python calls keep their
error; the server's reporter delivers over the network and keeps its
failure queue. A restart loses what is held: they were never stored.

### 20.3 Reliability

Clause 12.64.7 makes the Audit Log's Reliability optional and names only
forwarding causes for it; 12.64.5 has Status_Flags' FAULT follow it when
it is present. Every Audit Log now serves it (§16.7 point 7, option
(a)), as an optional read-only row after Event_State (Table 12-83's
order): UNRELIABLE_OTHER while storage fails the log, else what the
forwarding reports, else NO_FAULT_DETECTED. A storage fault wins over a
forwarding one. Property_List, the RPM selectors and the PICS rows of
every Audit Log gain the row, a change a client can see.

The storage fault is a flag the writer sets after each pass
(`Queue::fault`, from the journal's refusing state), so it clears only
when an image lands. The refusal flag alone reads false while an image
from memory is queued or being written, which made the value blink
and the clearing warning fire at each retry; a test holds an image at
its start and reads the fault. The writer warns as the fault starts,
and the server's pass warns when it clears.

### 20.4 A copy that cannot be kept

`AuditOpening::finish` no longer turns `Unfinished::CopyOwed` into an
error. It warns, and the store keeps the start (`WriterSide::owing`):
the log serves what was loaded, the files stay as found under the lock,
records are refused with an error that names the owed copy, unconfirmed
notifications are held (§20.2), and Reliability reads UNRELIABLE_OTHER.

The retry is the image from memory a refusing log already asks for, on
its backoff: at once, then waits doubling from 1 s to 60 s, each
counted from the pass that starts it. The writer finishes the start
with that image as the live state, which keeps the copy first and then
writes the image. A copy that fails again keeps the start and fails
what was queued behind the image. One that lands installs the journal,
the pass goes on with what was queued, the fault clears, and what was
held is stored. Each start tries the copy too, by construction. A call
during a try keeps the backoff, where §19.2's reset would start it
from a second. A release while the copy is owed has written nothing,
so it does not report unsaved state.

Spent copy numbers (`NumbersSpent`) are a copy that fails like any
other, so they hold the fault until the operator takes the highest copy
away and the next try lands. They do not clear while the copy is still
owed. The file backend logs the event at each try, at most once a
minute once the backoff is full.

A start whose copy was kept but whose image then fails keeps its
storage open under its lock (#3088, §20.10): the log warns, keeps the
fault, refuses records, and the next image from memory on the backoff
writes the log and clears the fault. In this PR it closed the storage
until the next start, which copied the journal again.

### 20.5 From the review of the first PR

- A tied slot (both slots at one generation) whose image does not
  encode is damage, passed over for the other slot. It no longer
  refuses the start (`snapshot::tie`, used by both families' `newest`
  and by `replay::recover`).
- A debug build checks that an image from memory is queued over one
  change job at most (`AuditStore::resync`). That is the rule §19.2's
  guards rely on.

### 20.6 Tests

Through the object: `audit/exclusion_tests.rs` (a backend reporting
`None` under each policy, a file storage without locks),
`audit/held_tests.rs` (held ahead of newer batches, the
bound with one under and one over, drop-newest, held while an image is
written and through failed images with no number spent, a failed job
held again, chunks at 256 notifications and at exactly 64 KiB),
`audit/storage_fault_tests.rs` (the fault set and cleared for
each cause, held during an image write and a copy try; the copy
retried on the doubling backoff to its cap; spent numbers; a start
failing after its copy; release while owed; an image queued during a
failing copy try; a pass during a failing image keeping the backoff).
Through the server, `unconfirmed_audit_notification_tests.rs` holds an
unconfirmed batch with no reply while the log refuses, refuses a
confirmed one with DEVICE / OPERATIONAL_PROBLEM, and finds the held
one stored by the server's passes once storage is back. Each new rule
was checked by a mutation that a test then failed.
`MemoryLogFiles::set_damaged` and `HeldAuditStorage::fail_images` (test
support) add or remove a copy as an operator would, and fail images.

### 20.7 The backoff while an image is written

`AuditStore::refusing` reset the backoff whenever it found no image
queued and no refusal. Both hold while the writer writes an image it has
already taken from the queue, and the server's pass calls it every
time, so on storage slow enough that a pass falls inside each write the
wait never doubled: every failed image was retried at the next pass,
which rewrote the whole image about once a pass. It now resets only once
no fault stands (`Queue::fault`, cleared when an image lands), no image
is queued and no copy is owed. A test holds an image inside its write,
runs a pass, fails the image, and finds the next try waits its doubled
second.

### 20.8 Not verified

- **Windows and Linux** were not run by the author.
- **Held notifications and forwarding**: forwarded since #3088
  (§20.10).
- **The owed start's two windows are closed by construction**:
  `finish_owed` returns at once on a checkpoint, before it looks at the
  queue, and takes a queued image and refuses when there is none under
  one lock, so no `resync` can fall between the two. A test covers an
  image queued during a failing copy try.
- **A run of held chunks that store nothing**: a chunk merged whole into
  records the log holds is passed over, and the next taken, in the same
  call (`stage_held`'s loop), so a flood of notifications that each match
  a complete record could push the whole 1 MiB through under one hold of
  the database guard. Bounding that would mean holding newer unconfirmed
  batches whenever anything is held, not only while storage fails.

### 20.9 A failure between the check and the queueing

`stage_held` and `stage_notification_batch` ask whether storage fails
the log, then queue their change. A job the writer is running (a
checkpoint after an earlier change) can fail between the two, and the
queueing is then refused while the retry wait runs. A held chunk was
then dropped as one the log no longer takes, and a peer's unconfirmed
batch was refused, which loses it (the second predates this PR). Both
now check again on a refusal: while storage fails the log, the chunk is
held again and the batch is held, and only a real Enable-off or unfit
refusal drops. `stage_notification_batch` also asks about the fault
after staging what is held, so a batch never passes a chunk held again.
When the retry is due instead, the refusal itself starts the image that
answers the failure, and the change that asked used to be queued behind
that image, failing with it. A confirmed batch keeps that path: it is
answered on its own sync, with DEVICE / OPERATIONAL_PROBLEM if the
image fails. An unconfirmed batch or a held chunk now goes through
`queue_holdable`, which starts the image but refuses them, so they are
held until it lands and never queued behind an image that has not.
With the checks above, no path stages either behind such an image: the
writer sets its fault before a failed job's outcome reaches the waiter
(`finish` runs inside the job), and refusing implies the fault.

`AuditStore::before_refusing` (tests only) runs a hook at the next
`refusing`; the tests use it to let a held checkpoint fail inside the
window, with and without the retry wait running, and each fix was
checked by a mutation the test then failed.

The server's `audit_forwarding_unconfirmed_merge_failure_and_no_receipt`
failed once on macOS CI for a reason beside this window: its storage
failed appends but let images land, so the unconfirmed batch after a
failed confirmed one was held or stored depending on whether the
answering image had landed yet (spent numbers +1 or +2). It now fails
images too, so the batch is held, only the confirmed batch's number is
spent, and once storage is back the held one is stored (and,
since #3088, forwarded). It passed 200 runs in a row, as did the held tests.

### 20.10 As built (#3088): held notifications forwarded, and two leftovers

**Held notifications forwarded.** A held chunk whose job succeeds is
owed its forward: the log moves its notifications (no copy) into a
hand-off on its `AuditLogForwarding`, the `Arc` the server already holds
for a log with Member_Of set, with their encoded length. A log without a
parent, or with Buffer_Size zero, owes nothing, as the request path
forwards nothing there. A chunk whose job fails is owed nothing and is
held again; a later pass that stores it owes it then.

The server re-encodes what is owed rather than keeping each held
request's bytes: keeping them would double what a held notification
costs against the 1 MiB bound, and the encoder is the one the codec
already has (`encode_audit_notification`, framed in context tag 0, as
the service request is). The notifications are packed in order into
requests of at most the local max APDU less the four-octet confirmed
header, the bound the request path's forward checks; one longer than
that alone is a request of its own, which the send refuses, a failed
forward as on the request path. Each request is one best-effort attempt
with its own permit and deadline, as a peer batch's forward is.

Every forward starts through `AuditLogForwarding::owed`, which hands
the server what is owed (`OwedForwards`: held chunks and requests not
sent yet, oldest first) and runs the starts under the hand-off's lock,
after the database guard is released: the server's pass (the operation
task, which settles held jobs, about once a second) starts one for the
sink each time, and a batch's own forward sends what is owed before its
own payload. So a held record reaches the parent ahead of a batch stored
after it, as far as concurrent workers keep send order. The order holds
within one start, not across a guard release: each start runs after its
own guard is released, so a batch numbered before a held chunk reaches
the parent after it when the pass's start runs first. A failed send of
a held request sets COMMUNICATION_FAILURE, the same path as any forward.
Delete_On_Forward is fixed FALSE, so nothing is deleted after
forwarding, held or not. The hand-off is bounded at
`MAX_HELD_NOTIFICATION_OCTETS`; a chunk past it is not kept and counts
as a failed forward.

**The Audit permit reserve.** The server's 64 Audit delivery permits
are shared: the device's own reports, the writes mandatory audit covers
(refused when no permit is free), peer batches' forwards and held
forwards. A chunk can be up to 64 KiB, about 45 requests at the usual
1,476-octet APDU, each holding its permit up to the three-second
deadline, so started at once they could refuse audited writes and
count reporter batches as losses. A held request is therefore sent only
while half the pool (`AUDIT_RESERVE`, derived from the pool's size)
stays free after it. A chunk is encoded into its requests when its turn
comes; what is not sent stays at the front of the hand-off, in order,
for the next pass or batch, so one `owed` call sends at most 32
requests. While anything is owed, a batch's own payload is queued
behind it rather than sent, against the same 1 MiB bound, and past it
counts as a failed forward, as a held chunk does. Owed requests count
their encoded length against the bound.

**What is owed and never sent.** `set_member_of` replaces the
forwarding `Arc`, so what is owed to the old parent is let go; it is
logged at warn with the count of records and requests, not counted as a
failed forward, since COMMUNICATION_FAILURE on the new parent's status
would report a fault of a configuration no longer in place. A server
stop or a restart loses what is owed, as it loses any forward in
progress; nothing reports it.

**An unconfirmed batch whose own job fails is held.** The request path
decodes a batch's notifications into an `Arc<[_]>` the staged batch
shares while it is unconfirmed, so nothing is copied under the database
guard; only a batch whose job fails copies them out, to hold them. If
its job fails (storage failed after the batch was staged with no fault
in sight), they are held again ahead of anything held since, under the
same bound and drop-newest rule, with the batch's APDU_Timeout as the
held queue's matching window, and stored once storage is back; the
request ends as a held one does, with nothing stored and nothing to
forward. A confirmed batch keeps its DEVICE / OPERATIONAL_PROBLEM.

**A failed image after a kept copy keeps the lock.** For a damaged
journal the only call after the copy is the image (`write_resync`). When
it fails, the start now hands back its journal, marked refusing, with
the storage still open (`Unfinished::ImageFailed`, `Refusing::keep`).
The owed start's writer keeps that journal as a writer keeps one after
any failed image, so the next image from memory writes the log whole and
empties the journal on the storage already open; nothing is reopened,
and no second writer can take the files meanwhile. Any other start that
gets `ImageFailed` drops it, which closes the storage as before. The
"run of held chunks that store nothing" (§20.8) is unchanged.

Tests: `audit/held_forward_tests.rs` (owed only once stored, not while
a job fails; the bound; an unconfirmed batch whose own job fails held and
stored later, a complementary pair in it still merged; forwards owed to
a replaced parent let go), `audit/storage_fault_tests.rs` (the lock kept across the
failed image, a second writer refused, the fault cleared by the next
image), and through the server `audit_held_forward_tests.rs` (forwarded
by the server's pass, a held job that fails not forwarded until a later
pass stores it, COMMUNICATION_FAILURE on a failed send, held records ahead
of a later batch, requests split at the APDU limit, held forwards
stopping at the permit reserve with a mandatory-audit admission still
free and the rest sent later in order behind which a batch waits) and
the updated `audit_forwarding_unconfirmed_merge_failure_and_no_receipt`.
Mutations checked: dropping the settle's hand-off, dropping the pass's
start, sending the batch before what is owed, dropping the hold-again,
closing instead of keeping the journal, dropping the permit reserve,
sending a batch past what is owed, and dropping the held window each
failed a test.

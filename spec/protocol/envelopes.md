# Envelopes

Every frame ([transport.md](transport.md#framing)) holds one envelope: a request, a response or an event. [envelope.schema.json](envelope.schema.json) defines their shapes, the error object, spans, diagnostics, next steps and output chunks. This document states the rules a schema can't.

## Members

- **Requests are strict.** The runtime rejects a request with a member the schemas don't define, at any depth of the envelope or its parameters, with `invalid_envelope` or `invalid_params` (`ARCHITECTURE.md` §3.7, [errors.md](errors.md#choosing-the-code)).
- **Responses and events are open.** Clients ignore members they don't know in responses, results, events and error details, so adding one is a compatible change.
- **Message IDs.** A request's `id` must differ from every request still in flight in its session. A duplicate is answered with a null `id` and `invalid_envelope`, field `/id`. A response's `id` is null only when the runtime couldn't read one: `invalid_frame`, `approval_channel_rejected`, and an `invalid_envelope` whose `id` is missing, malformed or duplicated.
- **Answers.** The runtime answers every request exactly once, matched by `id`. `deduplicated` is true when the response reports an earlier submission instead of a new one.
- **Event sequence.** An event's `seq` starts at 1 for each subscription and increases by exactly 1 per event. Session events, which have no subscription, count separately from 1.
- **Session and subscription events.** The runtime sends `session.closing` just before it closes a session. Every subscription's last event is `subscription.ended`; reason `access_lost` means the principal no longer holds a capability the subscription needs.

## Identifiers

- **Runtime-assigned IDs** are opaque. Clients compare them byte for byte and read no meaning, such as time order, into them. The runtime never reuses one.
- **Other IDs.** Command IDs belong to the `format` area and schedule IDs to the `scheduling` area.
- **No tokens.** Clients receive request, run and other record IDs, never a confirmation or approval token (`ARCHITECTURE.md` §4.4).

## Request IDs and deduplication

A request ID names one intended submission, so a client can retry after a lost connection without submitting twice (`ARCHITECTURE.md` §5.5). The operations that require one are listed in [envelope.schema.json](envelope.schema.json) as `deduplicated_operation`; every other operation rejects one.

- **Choosing one.** A client uses a new random value, such as a UUID, for every submission it intends. The CLI generates a lowercase UUID unless `--request-id` is given.
- **Scope.** Request IDs are scoped to the principal: the same request ID from two principals names two submissions.
- **Window.** Keep every `request_dedup` row through the global `runs.request_dedup_hours` window from first submission, at least 24 hours. The [retention job](../storage/retention.md#limits) applies the current window to surviving rows, including refusals. A retry never renews it. A longer window cannot recreate a deleted row. A flow’s separate hand-off key keeps its own lifetime.
- **Equal payloads.** Two submissions are equal when their `op` is the same and their `params` are structurally equal as sent, before defaults apply. Objects compare as sets of members regardless of order, arrays element by element in order, strings by decoded code points, and integers by value. Values of different JSON types are never equal, and omitting a parameter differs from sending its default.
- **Consumption.** A submission consumes its request ID when the runtime records it: an accepted or rejected run request, a verification, a write, a schedule proposal or a repair package. A refused run request or verification whose code the registry marks `consumes_request_id` is such a record. A refused write records nothing, whatever its code ([operations.md](operations.md#proposals-and-examples)), and every other refusal leaves the request ID unused too. A `too_large` sent in place of a response too large for a frame ([transport.md](transport.md#framing)) is no refusal: the operation ran as the response says, so a request ID it used stays used, a retry with it reports the earlier submission as below, and a response still too large is answered the same way.

| Submission | Response |
|---|---|
| A request ID the principal hasn't used within the window, or one a refusal left unused | The operation runs, and `deduplicated` is false |
| The same request ID with an equal payload | Nothing runs again: the response reports the earlier submission with `deduplicated` true: an accepted run's ID and current state, a refusal's same error, a write's outcome |
| The same request ID with a different payload | `request_id_conflict`, and nothing runs |

A retry after a recorded refusal, such as `queue_full`, returns the same refusal. Retrying on purpose uses a new request ID (`ARCHITECTURE.md` §5.5).

## Pagination

- **Cursors** are opaque. A cursor is valid only for the operation, principal and non-page parameters that produced it, for at least 10 minutes. Any other use is `invalid_cursor`, and the client starts again without a cursor.
- **The end.** `next_cursor` is null when no items remain.
- **Order.** Each list operation states its order, which always ends in a unique member, so the order is total.
- **Consistency.** During a traversal, no item appears twice, and no item that existed for the whole traversal is skipped. Items created or changed during it may or may not appear.

## Output data

Command output is data inside envelopes and never touches framing (`ARCHITECTURE.md` §5.1).

- **Sequence.** Chunk `seq` starts at 1 for each run and increases by exactly 1 per chunk, across both streams, in the order the runtime captured the bytes. Order between the two streams is approximate, because they are drained concurrently. `offset` counts every byte of the stream before the chunk, omitted bytes included. Offsets, lengths, the capture limit and the process outcome's byte counts all count the stream after redaction, so within a stream each chunk's `offset` is the previous chunk's `offset` plus its `length`.
- **Encoding.** A data chunk is `utf8` when its bytes are valid UTF-8 and `base64` otherwise, in the standard alphabet with padding. The runtime never splits a UTF-8 sequence across two chunks.
- **Redaction first.** The runtime redacts a run's known values from each stream before it stores or sends any of it (`ARCHITECTURE.md` §8.5):
  - The known values are the string form ([parameters.md](../format/parameters.md)) of every input declared `sensitive`, whatever its type, and every secret value the run received. An empty value matches nothing.
  - Matching is byte for byte on the stream as the command wrote it. Each run of bytes covered by occurrences, where occurrences that overlap or touch form one run, is replaced by the ten bytes `[redacted]`.
  - Bytes that could still become part of an occurrence are held until later bytes decide or the stream ends, so a value split across writes, reads or a pause is still found. A run that continues past bytes already sent becomes a second marker.
  - A data chunk holding any byte of a marker has `redacted` true.
  - Redaction is best effort: a value the command transformed, such as encoded, escaped or reversed, isn't recognized, and a command's own `[redacted]` is indistinguishable from a marker except by the flag.

  [fixtures/redaction.json](fixtures/redaction.json) holds cases.
- **Truncation.** At dispatch take the smaller applicable `runs.capture_per_stream` limit ([settings-file.md](../storage/settings-file.md#validation)). Apply it independently to each stream after redaction. At the limit keep the whole stream. Beyond it keep the first and last halves with one gap chunk between them, counting every omitted byte. Continue draining both streams. Metadata-only retention, page bounds and repair package bounds still apply.
- **Live delivery.** A byte in the kept first part of a stream is stored and sent no later than 50 ms after it was captured, or as soon as it fills a 65,536-byte chunk, so a person watching sees a small write as it happens; bytes captured within those 50 ms share a chunk. Two kinds of byte wait longer: bytes redaction holds, and the last part of a stream past its first half, which the runtime can't choose until the stream ends and sends then. A partial UTF-8 sequence waits for the bytes that complete it, or for the end of the stream.
- **Control characters are data.** Chunks carry terminal control sequences and markup unchanged; surfaces escape them when rendering ([cli.md](cli.md#stdout-and-stderr)).

## Streaming

- **Subscriptions.** `run.watch` and `events.watch` open a subscription, and `subscription.cancel` ends one. A session holds at most 16 subscriptions; another gets `session_busy`.
- **Resuming.** `run.watch` starts after a given sequence number and sends the stored chunks first, so a client that reconnects misses nothing retention still holds.
- **Back-pressure.** The runtime buffers at most 4 MiB of undelivered events per session. When a subscription would exceed that, the runtime ends it with reason `client_too_slow`, and the client resumes from the last `seq` it received. An event longer than 4 MiB alone, frame included, can never be delivered, since nothing the client reads makes room for it, and it is never sent in part: the runtime ends its subscription with reason `event_too_large` instead, and the event takes no `seq`. A new subscription can meet it again, a step row at the row's next change, so the client reads what it missed by polling. The buffer is smaller than a [frame](transport.md#framing), so no event reaches the frame bound. Within a subscription, events are never dropped or reordered.
- **Polling instead.** Every stream can also be read by polling `run.status` and `run.output`, and a flow's step rows by polling `run.steps`.

## Errors

[errors.md](errors.md) states how the runtime chooses a code and what the registry's values mean.

- **Spans** locate a range in a source. `source` is `<root name>/<path within root>` for a catalogue file, the path argument as given for `overcoil check`, or `request` for content carried in the request. Lines and columns count from 1, columns in Unicode scalar values from the start of the line; `offset` is the byte offset from the start of the source; `end` is the position just past the range.
- **Diagnostics** carry the `format` area's codes and severities for command file content. An error makes what it names invalid, and a warning or a note never does; a note states a fact and asks for no change, and only the findings `check` adds use it ([checks.md](../environment/checks.md)).

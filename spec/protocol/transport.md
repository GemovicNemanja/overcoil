# Transport, sessions and versions

## Endpoints

The runtime serves two endpoints. Both are Unix domain stream sockets in one directory.

| Endpoint | Path | Who connects |
|---|---|---|
| Protocol endpoint | `<support>/run/protocol.sock` | The CLI, the MCP adapter (`overcoil mcp`), and whatever runs them, such as Raycast shims |
| Approval endpoint | `<support>/run/approval.sock` | Only the app's trusted native backend ([below](#approval-channel)) |

- **`<support>`** is Overcoil's application-support directory, `~/Library/Application Support/Overcoil`, where `~` is the home folder the user database records for the user the process runs as. The runtime, the app and the CLI compute it the same way and never read it from `HOME` or any other environment variable, so an inherited environment can't point a client at another socket.
- **The socket directory** `<support>/run` is created by the runtime with mode `0700` when absent. At startup it must be a directory, not a symbolic link, owned by the runtime's user; otherwise the runtime doesn't start (`runtime_start_failed`, reason `socket_directory_untrusted`). When its permission bits grant anything to group or others, the runtime sets them to `0700` before binding.
- **Sockets** are created with mode `0600`.
- **Path length.** An endpoint's absolute path must be at most 103 bytes, the macOS socket address limit less its terminating NUL. When a path is longer, the runtime doesn't start (reason `socket_path_too_long`), and a client reports `runtime_unavailable` with the same reason without attempting to connect.
- **Peer user.** For every accepted connection, on either endpoint, the runtime reads the peer's user ID from the kernel's record of that connection and closes the connection without reading a frame when it differs from the runtime's own user ID.
- **Client-side check.** Before connecting, a client checks that the endpoint path is a socket, not a symbolic link, owned by the client's own user. Otherwise it reports `runtime_unavailable` with reason `socket_untrusted` and doesn't connect.

## Framing

Both directions of both endpoints use the same framing.

- **A frame** is a 4-byte unsigned big-endian length `N`, followed by `N` bytes holding one JSON object encoded as UTF-8 without a byte-order mark.
- **Bounds.** `N` is between 1 and 8,388,608 (8 MiB). The bound admits a 1 MiB command file even when every byte needs a six-byte JSON escape.
- **JSON rules.** Text follows RFC 8259, with a single object at the top level, no duplicate member names at any depth, and no unpaired surrogate escapes. Version 1 carries no fractional numbers: every number is an integer between -(2^53-1) and 2^53-1. Times are strings in RFC 3339 UTC form with a `Z` suffix and at most millisecond precision, and durations are integer milliseconds.
- **Framing errors.** A length of 0 or above the bound, a payload that isn't valid UTF-8, or a payload that isn't a single JSON object meeting the rules above is `invalid_frame`. The receiver doesn't read a payload whose length is out of bounds. When the runtime detects `invalid_frame`, it sends one response with `"id": null` and the error, then closes the connection. When a client detects it, the client closes the connection and reports `internal_error`.
- **An answer too long for a frame.** A response whose payload would exceed the bound isn't sent, and the request isn't left unanswered: the runtime answers it with `too_large` in its place, with `field` null and `details` naming the bound, `limit` 8,388,608 and `unit` `bytes`, and with the response's `id`, `request_id` and `deduplicated`. What that does to a request ID is in [envelopes.md](envelopes.md#request-ids-and-deduplication).
- **An event too long for a session's buffer.** It ends its subscription instead of being sent, and the buffer is smaller than a frame ([envelopes.md](envelopes.md#streaming)).
- **Data, never framing.** Subprocess output, source text and every other byte string travel inside JSON strings, never between frames ([envelopes.md](envelopes.md#output-data)).
- **Stability.** The framing is the same in every protocol version, so peers of different versions can always complete the `session.hello` exchange.

## Singleton startup

At most one runtime serves a user. The runtime, whether launchd started it or it runs in the foreground under `overcoil serve`, starts in this order:

1. **Check the directory.** Resolve `<support>` and check `<support>/run` as [above](#endpoints).
2. **Take the lock.** Open `<support>/run/runtime.lock`, creating it with mode `0600` when absent, and take an exclusive, non-blocking advisory lock on the open file. The runtime holds the lock for its whole life. The kernel releases it when the process exits, however it exits, so a crashed runtime never leaves a lock behind.
3. **Refuse a second runtime.** When another process holds the lock, exit without touching either endpoint. A runtime launchd started, whose parent process is launchd (process 1), exits 0: the runtime the person needs is serving, and launchd relaunches a helper that exits with any other code, about 10 seconds later, and leaves one that exits 0 stopped ([decision 0004](../decisions/0004-register-the-helper-with-smappservice.md)). Any other runtime, such as `overcoil serve` in a terminal, exits with `runtime_already_running`.
4. **Open the store.** With the lock held, open the SQLite store as the `storage` area's [migrations.md](../storage/migrations.md#opening-a-store) requires. A store that is untrusted, foreign, corrupt, from a newer version or that fails to migrate doesn't start the runtime (`runtime_start_failed`, with a reason from the `storage` area's [refusals.json](../storage/refusals.json)), and no endpoint is bound.
5. **Recover stale sockets.** With the lock held, for each endpoint path in turn:
   - **Absent:** bind.
   - **A socket owned by the user, not a symbolic link:** attempt to connect to it. When the connection is refused, the socket is stale, because only the lock holder serves it: remove it and bind. When the connection succeeds, a process that doesn't hold the lock is serving it: close that connection and don't start (`runtime_start_failed`, reason `endpoint_in_use`).
   - **Anything else** (a symbolic link, a file that isn't a socket, or a socket owned by another user): don't start (`runtime_start_failed`, reason `endpoint_path_blocked`). The runtime never removes such a path.
6. **Record who serves.** After binding both endpoints, write the runtime's process ID, product version, accepted protocol versions and start time to the lock file. `doctor` may show this content. Nothing trusts it.
7. **Finish starting.** Verify the policy chain and reconcile catalogue, jobs and schedules (`ARCHITECTURE.md` §2.4, §4.6). Until this completes, the runtime reports `"state": "starting"` in `session.hello` and `runtime.status`, and answers every other operation with `runtime_starting`, on both endpoints. `runtime.status` needs no authentication then, since `session.authenticate` is refused too. Nothing is dispatched until recovery has finished.

The runtime doesn't start when any step fails, and it reports the reason on standard error and in its log.

**Shutdown.** On logout, an update or an explicit stop, the runtime first asks the process group of every run past its dispatch boundary to end ([baseline.md](../environment/baseline.md#stopping-a-run)), then stops accepting connections, sends a `session.closing` event with a `reason` to every session, answers requests still in flight with `shutting_down`, waits for those groups for at most 4 seconds from when it asked, removes both socket paths, and releases the lock last. `SIGTERM`, `SIGINT` and a quit that ends the session, which the helper's application is asked for, each start the same stop. At logout, loginwindow sends the helper a quit event only because the helper holds off sudden termination, and it waits 5 seconds for the helper to exit before it goes on, which the stop fits inside ([decision 0045](../decisions/0045-stop-the-runtime-at-logout-through-a-quit-event.md)). The helper carries the name Overcoil, so a quit sent to Overcoil by name reaches it whenever the app isn't running. It stops only for a quit event whose `kAEQuitReason` is a logout, restart or shut down, or for any quit once NSWorkspace has posted `NSWorkspaceWillPowerOffNotification`; it cancels every other quit, logs `runtime_quit_refused` ([runtime-log.md](../storage/runtime-log.md)) and goes on serving ([decision 0054](../decisions/0054-stop-the-runtime-only-for-a-quit-that-ends-the-session.md)). Job handling during shutdown follows `ARCHITECTURE.md` §5.6.

### Relaunching

A runtime launchd started also stops by itself once macOS's notification service no longer knows its process, which only a new process mends ([decision 0072](../decisions/0072-relaunch-the-helper-that-lost-the-notification-service.md)). The stop is the one above. The process then ends with status 75, which has launchd start it again within about 10 seconds. A stop someone asked for ends it with status 0, which launchd leaves stopped.

- **What counts.** The helper's settings read `authorized` earlier in this process and read unanswered now. Or a request for the permission is `refused`, and the first refusal since the settings last read answered came once the process had run for 10 minutes. A process that got it earlier keeps showing `refused`.
- **When.** The process has run for 10 minutes, isn't starting, draining, stopping or in lockdown, and nothing would be lost with it: no run is past its boundary, queued or waiting for its confirmation, no verification is in progress, no presence challenge can still be answered, no value typed into the command line is held, no managed write or updater check is under way, and no enabled schedule has an occurrence due within 60 seconds. This is judged in the hold on the store that begins the stop. Until it all holds, the runtime serves as before and looks again every 5 seconds.
- **A stop asked for wins.** A drain, `SIGTERM`, `SIGINT` or a quit that ends the session makes the end status 0, also when it comes while the runtime already stops for a relaunch.

The runtime logs `notification_service_lost` before it stops ([runtime-log.md](../storage/runtime-log.md)). Clients see what any stop shows them, and then `runtime_unavailable` until the runtime serves again.

## Connecting

- **Clients never start the runtime.** launchd starts it, and the person may have switched it off in System Settings (`ARCHITECTURE.md` §2.4). A client that can't reach it reports `runtime_unavailable` and makes no other attempt. The app alone reads the helper's background item, and while the runtime can't be reached it asks launchd, once until the runtime is reached again, to register an item that isn't registered or to start a helper whose job is held but not running ([decision 0004](../decisions/0004-register-the-helper-with-smappservice.md)); it never starts a runtime process itself and never touches an item the person switched off.
- **Failure reasons.** `runtime_unavailable` carries one of these values in `details.reason`:

| Reason | When |
|---|---|
| `socket_path_too_long` | The endpoint path exceeds 103 bytes. |
| `socket_missing` | The endpoint path doesn't exist. |
| `socket_untrusted` | The path isn't a socket owned by the client's user, or it's a symbolic link. |
| `connection_refused` | Nothing accepts connections on the socket. |
| `handshake_timeout` | No `session.hello` response arrived within 5 seconds of connecting. |
| `connection_closed` | The runtime closed the connection before answering `session.hello`. |

- **Next step.** For every reason, the next step is to open Overcoil.app, which starts the runtime or explains how to turn it back on, and to run `overcoil doctor` for detail.
- **While the runtime starts.** A client that gets `runtime_starting` ([step 7](#singleton-startup)) waits 250 ms and sends the same request again, with the same `request_id` when it carries one, as long as that wait ends within 8 seconds of the first refusal; after that it reports `runtime_starting`. The refusal records nothing and consumes no request ID, so sending again is not a second submission. The CLI, the MCP adapter and the app do this on both endpoints. The bound is twice the longest part of recovery, stopping the process groups an earlier runtime left, all at once, in at most about 4 seconds ([baseline.md](../environment/baseline.md#stopping-a-run)); the other half covers the recover transaction, the catalogue and reconciliation, whose single commits can take up to 1.9 seconds on a busy disk ([transactions.md](../storage/transactions.md)). The interval adds at most a quarter of a second once recovery ends and sends at most 32 requests, which the runtime answers without touching the store.

## Sessions

A session is one connection from `session.hello` until either side closes it.

```text
connected --session.hello--> greeted --session.authenticate--> authenticated
    |                          |
    |                          +--enrollment operations only--> (stays greeted)
    +--hello refused--> closed
```

- **Hello first.** The first frame a client sends is a `session.hello` request. When the first frame is anything else, the runtime answers `session_not_ready` and closes the connection. The runtime also closes a connection that sends no frame within 5 seconds.
- **Protocol endpoint.** After a successful hello, the session is `greeted`. It may call `session.authenticate` ([principals.md](principals.md#session-authentication)) or the enrollment operations. Any other operation gets `session_not_ready`, and the connection stays open.
- **Approval endpoint.** The code-signature check [below](#approval-channel) replaces `session.authenticate`. A successful hello makes the session `authenticated` as the app principal.
- **Concurrency.** A client may send a request before earlier responses arrive. The runtime answers every request exactly once, in any order, matched by the request's `id`. At most 32 requests may be in flight in one session; a request beyond that gets `session_busy`.
- **No idle timeout.** An authenticated session stays open until one side closes it, so a long-lived client such as the MCP adapter can keep one session.
- **Disconnecting** ends the session and its subscriptions and abandons responses still in flight. It never cancels a run, and it never reverses a write the runtime has committed (`ARCHITECTURE.md` §5.1). A client that reconnects finds its work by request ID or run ID.
- **A session found ended.** A client learns that the runtime ended an idle session, as a restart does, only when it next sends. When the session had ended before the request was written, because the connection was closed or a `session.closing` event had arrived, or the write failed and nothing of a response followed, the runtime never read the request, and the app sends it once more, unchanged, on a new session; the new runtime's answer is the answer, so a presence assertion for a challenge the earlier runtime issued is refused with `unknown_challenge` ([presence.md](../policy/presence.md#the-assertion)). A request written in full is never sent again, nor one after any part of its response was read or after the wait for its response ran out, since the runtime may have acted on it.
- **Session IDs.** The runtime assigns each session an ID ([envelopes.md](envelopes.md#identifiers)). It appears in logs and in the authentication proof, and it's never reused.

## Version negotiation

- **Versions** are positive integers. This contract defines version 1.
- **The offer.** `session.hello` lists every version the client speaks, in ascending order. An offer out of order is `invalid_params`.
- **The selection.** The runtime selects the highest version that both it and the client speak. Every later frame in both directions carries the selected version in its `protocol` member.
- **The hello exchange is frozen.** The `session.hello` request and its response always carry `"protocol": 1` and keep their version 1 shape in every protocol version, so any client can learn which versions a runtime speaks.
- **No common version.** The runtime answers `incompatible_runtime` and closes the connection. `next_step.action` is `update_runtime` when the runtime's highest version is below the client's lowest, which means updating Overcoil.app, and `update_client` otherwise, which means using the CLI installed with the running app.
- **Product versions are informational.** `runtime_version` and `client_version` are shown to people and logged. Neither decides compatibility.
- **One product version.** A product version is the workspace version in `Cargo.toml` (`[workspace.package] version`, `<major>.<minor>.<patch>`), which every executable compiles in: the runtime reports it as `runtime_version`, the CLI and the app send it as their `client.version`, `overcoil --version` and `overcoil-runtime --version` write it, and a bundle carries it as its `CFBundleShortVersionString`, with the count of commits behind the build as `CFBundleVersion`. An installation refuses a bundle whose executables report another version than its property list names, and an update refuses a release of the installed version, because the update knows the new runtime from the previous one by the version it answers with (`scripts/bundle-checks.sh`, `scripts/update.sh`; the release walk's `update` and `update-failure` scenarios).
- **Earlier versions.** A contract that defines a later protocol version states whether version 1 is still accepted, as `spec/README.md` requires.

## Capability discovery

- **What a session may call.** The `session.hello` result lists the operations the session may call in its current state. The `session.authenticate` result, and the `session.hello` result on the approval endpoint, list the operations and capabilities of the principal. Clients read these lists instead of probing.
- **Operations outside the list.** An operation the runtime doesn't know gets `unknown_operation`. A known operation the principal lacks the capability for gets `capability_denied`. A human-decision operation called on the protocol endpoint gets `approval_channel_required`.

## Approval channel

These are the transport requirements for the approval endpoint. What a human decision contains, which decisions need a presence assertion, and how the runtime checks one belong to the `policy` area.

- **Same protocol.** The approval endpoint uses the framing, envelopes, sessions and version negotiation above.
- **Verify before reading.** Before the runtime processes any frame on an approval endpoint connection, `session.hello` included, it establishes the identity of the connecting process from the kernel's record of that connection, not from a process ID lookup that a reused ID could defeat, and verifies that process's code signature:
  1. The signature is valid for the process's executable and its enclosing app bundle.
  2. It was made with the same Team ID as the runtime's own signature, by that team's Developer ID Application or Apple Development certificate, as the one designated requirement every Overcoil executable carries says ([decision 0047](../decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md)).
  3. Its signing identifier equals the app's expected identifier.
- **Rejection.** When any check fails or can't be completed, the runtime sends one response with `"id": null` and `approval_channel_rejected`, closes the connection, and records the rejection. It never falls back to accepting the connection as an ordinary client.
- **Re-verification.** Before acting on each frame, and again immediately before accepting each human decision, the runtime confirms that the process holding the connection is still the process it verified. When the process has been replaced or its identity can't be established, the runtime answers the frame with `approval_channel_rejected` and closes the connection.
- **No bypass.** An ad-hoc signed build carries no Team ID and can't pass these checks. Tests reach the approval endpoint through a verifier substituted behind the platform interface, never through a flag, environment variable, request member or build setting in a build that can ship (`AGENTS.md` §4).
- **The protocol endpoint never accepts a human decision.** It answers every human-decision operation, and `run.pending`, `client.pending`, `request.pending`, `settings.pending`, `admission.forecast` and `settings.set`, with `approval_channel_required`, whatever the principal, its capabilities or its credential.
- **Scope.** The approval endpoint serves every operation in this area to the app principal, plus the operations the `policy` area defines for it: the human decisions, `run.pending`, `client.pending`, `request.pending`, `settings.pending`, `admission.forecast` and `settings.set` ([decisions.md](../policy/decisions.md)). The app connects only to the approval endpoint.

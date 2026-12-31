# Core screens

Every surface of the app: the menu bar icon and its menu, the decision window and each page it
pages through, the Secrets window, the Schedules window, the Commands window, the Connections window, the notifications, a run's result with Fix with, first-run
setup, the question a copy outside the Applications folders asks, the Stream Deck keys and their settings, and the two files a person or their agent edits.
[visual-system.md](visual-system.md) is the look they share and [flows.md](flows.md) the paths
through them. Together they close the loop in `ARCHITECTURE.md` §1.2: an agent's command arrives in the
decision window, one tap approves it, it runs from the agent, Raycast, a Stream Deck key or a
schedule, its result opens from a notification, and Fix with hands a failure back to the agent.

The deliverable is the canvas page **Engine app (Graphite)** in the owner's
design canvas, with every
app surface's dark design on the page **Engine app (Graphite dark)** ([visual-system.md](visual-system.md#appearance)), in
Inter ([decision 0034](../decisions/0034-restyle-the-app-to-the-graphite-design-in-inter.md)). Each
section below names the artboards it describes. Copy in quotation marks is the copy a screen shows,
with the canvas's example names standing for real ones. A word the person reads for a contract
value is mapped to its identifier in [Words for contract values](#words-for-contract-values); the
identifier is the contract. Where an artboard shows something no contract reports, the section
says so under [Where the canvas and the contracts differ](#where-the-canvas-and-the-contracts-differ),
and the contract decides.

There is no main window: no library, runs list, flow screen, review screen or Settings sheet. Every human decision is a page of the decision window or an action of the Commands
window, and every preference is a member of the settings file
([settings-file.md](../storage/settings-file.md)). Profiles, saved examples and verification,
artifacts and routine state have no screen: the person's agent reaches them through Overcoil's MCP
tools and the CLI, and asks for what only the person decides with a request that the decision
window shows as a page ([decision 0027](../decisions/0027-place-what-the-main-window-held.md)).

## The contracts behind the screens

| Behavior | Where the rule lives |
|---|---|
| One Touch ID approves a version with its run setting, its schedules and the saved secrets it uses, and a changed command runs nothing until then | `spec/policy/approval.md` (What an approval covers, Saved secrets) |
| A low-risk command runs without approval, with the access its file names, setup shows that choice as the default with why to turn it off, and the window never calls it safe | `spec/policy/approval.md` (Commands that need no approval) |
| A `touch_id` command asks on every run, with Touch ID | `spec/policy/approval.md` (The run setting) and `spec/policy/dispatch.md` (Confirmations) |
| A schedule is in the command file and turns on with the version's tap, or by itself for a version that needs no approval; pausing and resuming take no Touch ID | `spec/policy/approval.md` (Schedules) and `spec/scheduling/schedules.md` (Schedules in the command file) |
| Fix with hands over the redacted package and starts only the person's own agent | `spec/policy/fix-handoff.md` |
| Connecting an agent host, Raycast or a Stream Deck is one press and one Touch ID | `spec/protocol/principals.md` (Enrollment), decisions 0012 and 0023, and `spec/export/stream-deck.md` |
| Preferences come from the settings file and fall back to their defaults | `spec/storage/settings-file.md` |
| Run in the Commands window is an ordinary run request by the app, with each input's default, and a `touch_id` command asks for Touch ID on its decision window page | `spec/policy/gates.md` (Caller) and `spec/policy/approval.md` (The run setting) |
| Disable and Archive take no Touch ID; Enable and Restore take it | `spec/policy/decisions.md` (A command's lifecycle) and `spec/policy/presence.md` (In the Commands window) |
| Removing a folder takes no Touch ID, stops its commands and leaves its files where they are | `spec/policy/decisions.md` (`decision.remove_root`) and `spec/policy/presence.md` (In the Commands window) |
| Saving a secret under a name the person types takes Touch ID, whether or not a command names it yet, and replaces a value saved under that name | `spec/policy/decisions.md` (`decision.secret_set`) |
| The file's `buttons` puts a command on Raycast or Stream Deck; adding one to a command that needs approval asks again and taking one away doesn't; a switch on an approved command approves its own write | `spec/policy/approval.md` (Buttons) and `spec/policy/decisions.md` (`decision.set_buttons`) |
| A client's request for a profile change, a scheduled-runs grant, an artifact's deletion or protection, a state reset, a folder's registration or a reduction of retention decides nothing until the person answers it, and expires after 7 days | `spec/policy/decisions.md` (Requests) |
| Raycast and Stream Deck reach only the commands whose file lists their button | `spec/protocol/principals.md` (Capabilities) |
| Disconnecting a client and withdrawing a grant take no Touch ID; connecting and granting do | `spec/policy/decisions.md` (Enrollment, Capabilities granted apart) |

## Facts the screens read

Each screen reads what the runtime reports and derives nothing it can't back.

| Fact | Where it shows | Read from |
|---|---|---|
| What waits for the person: proposals, changed commands, a name with no saved secret, runs waiting for Touch ID, enrollments, clients' requests, waiting steps and offers, lockdown | The menu's Needs you, the decision window's pages, the icon's badge | `command.list` (review state, `needs_approval`), `command.show` and `secret.list` (the secret names a waiting command uses), `command.graph` (the children a waiting flow names), `run.pending`, `client.pending`, `request.pending`, `offer.list` and `runtime.status` |
| What an approval would cover: the file, what changed since the approval in force, the saved secrets it names and whether each is saved, the profiles it names, its folder and file, the schedules its file holds with their next due instants, the buttons its file lists, its run setting, its saved examples' status, and for a flow its steps and the flows it re-acknowledges | A review page | `command.show`, `secret.list`, `example.list` and `admission.forecast` |
| Every command with its state, its run setting, its first schedule, its buttons and whether a button can carry it, and the archived commands with when each was archived | The Commands window, and the count on the menu's Commands | `command.list` (`catalogue_state`, `review_state`, `needs_approval`, `effective_policy`, `disabled_at`, `archived_at`, `buttons`, `raycast_refusal`) and `schedule.list` |
| The registered folders, each with its name, its path and whether Overcoil can read it, and the folder each command is in | The Commands window's folder headers, the Remove question and each archived row | `root.list` (`root_id`, `name`, `path`, `state`) and `command.list` (`root`, the folder's name) |
| The clients' requests waiting for an answer | The decision window's pages | `request.pending` |
| How many runs are running and queued, and the running cap | The icon, the menu's Running | `runtime.status` (`runs`) |
| Every schedule with its command, its timing, its state and its next due instant, and how many are on and how many paused | The Schedules window, and the count on the menu's Schedules | `schedule.list` and `schedule.show` (`timing`, `admission_generation`), and `command.list` and `root.list` for whether its command's file is gone |
| The full-file revision an edited timing is saved against, and the flows whose pin of the command its save carries | The Schedules window's edit panel | `command.list` (`full_file_revision`) and `command.dependents` (`review_state`, `pin`) |
| Each connected client, the capabilities it holds and the ones granted apart | The Connections window, and the count on the menu's Connections | `client.list` (`capabilities`, `capability_grants`) |
| Latest runs, who asked for each, how each stands and how it ended | The menu's Running and Recent, a command's row in the Commands window, a result | `history.list` (`requested_by`), `run.status` and `result.get` |
| The saved secrets, when each was saved, and the commands whose files name each | The Secrets window | `secret.list` |
| The settings file's values and problems | The menu, notifications | `runtime.status` |
| Which agents are installed for Fix with, and the person's default terminal, detected at each use | A failed result's Fix with, setup's connect step | The app's own reading of the Mac ([fix-handoff.md](../policy/fix-handoff.md#targets)) |

Where a fact isn't reported, the screen leaves it out.

## Words for contract values

### Command states

What the menu and the decision window say for a command's state (`spec/protocol/operations.md`,
review state), matching the protocol's error codes where a surface refuses to run it:

| Said | Condition | Protocol error |
|---|---|---|
| "Proposed by <client>", or "Added to your folder" when no client wrote the file | valid, never approved, and it needs approval | `not_approved` |
| "Changed by <client>", or "Changed in your folder" when no client wrote the file | a new-generation trigger fired (`spec/policy/policies.json`) | `not_approved` |
| "A step changed" | a flow whose approval still names its file is back to review because a pin it records no longer holds (`spec/policy/flows.md`, child revisions) | `not_approved` with reason `child_changed` |
| "Needs secret <secret name>" | its file names a secret nothing is saved under | none until it runs; then `secret_unavailable` |
| "Has errors" | current source fails checks | `command_invalid` |
| "Duplicate" | two files claim one identity | `identity_conflict` |
| "<folder> is offline" or "File missing" | source unreachable | `command_unavailable` |
| "Turned off" | a disable record is current, or the file says `enabled: false` | `command_disabled` |

A command that needs no approval has no state word: it is simply there to run.

### Run outcomes

What Overcoil saw, from the run's state (`spec/protocol/operations.schema.json`, `run_state`):

| State | Row word | Outcome card |
|---|---|---|
| `requested`, `queued`, `starting` | Waiting to start | Waiting to start |
| `awaiting_confirmation` | Waiting for you | Waiting for you |
| `running` | Running | Running |
| `succeeded` | Finished | Process finished |
| `failed` | Failed | Process failed |
| `cancelled` | Cancelled | Cancelled |
| `timed_out` | Timed out | Timed out |
| `interrupted_unknown` | Interrupted | Interrupted |
| `rejected` | Didn't start | Didn't start; "You declined it" when the rejection is `confirmation_declined` |

A run that is stopping reads "Stopping" in place of "Running": a flow's run that a stop has
reached, and any run under way whose cancellation the runtime recorded, until it ends.

What the routine reports, from the task outcome (`task_outcome`): `complete` is "Task done" and
"reports done"; `incomplete` "Task incomplete" and "reports incomplete"; `failed` "Task failed"
and "reports failed"; a result file `missing` "No report" and "no report"; `invalid` "Report
unreadable" and "report unreadable". A run whose process never started has no task outcome, and its
card is absent.

### Run settings

| Identifier | Said on a review page | Said elsewhere |
|---|---|---|
| `automatic` | "Automatically, without asking" | "Runs automatically" |
| `touch_id` | "Asks for Touch ID on every run" | "This command asks for Touch ID on every run." |

An approval carried over from a run policy is said as the run setting it maps to
([approval.md](../policy/approval.md#admissions-recorded-under-the-run-policies)); an `exact` scope
adds "only with the inputs you approved", and a `confirm_target` admission's run page names its
target. A command that needs no approval is said "Runs without approval", with [the access its file
names](../policy/eligibility.md#what-a-run-without-approval-gets) beside it, never "safe".

### Low-risk commands

Words that say a low-risk command runs or uses something without asking are true only while no
stricter [approval setting](../policy/approval.md#the-approval-settings) says otherwise. The app
reads what is in force in `runtime.status`'s `settings.approval`: `always`, `access` and `secret`
for the keys of those names everywhere, and `other` for any other stricter value, such as one for a
single folder or client. The words a page then shows:

- **The person's one choice** (`access`, setup's own included): the words that say every command
  that uses a saved secret, a profile or a protected folder asks.
- **Any other** (`always`, `secret` or `other`): the default's sentence with ", except where you
  chose to be asked" after "without asking you", or after "right away" where it says that, in place of a
  switch's "including ones that use your saved secrets or protected folders".

[approval.md](../policy/approval.md#registries-that-follow-the-engine) lists the states no
artboard has words for.

| Where | While `access` asks | While any other value asks |
|---|---|---|
| [Setup's switch](#step-2-of-4-connect-your-tools) | "… without asking you, except ones that use your saved secrets or protected folders. They run outside the agent’s own sandbox." | "Lets Claude Code and Codex run your low-risk commands without asking you, except where you chose to be asked. They run outside the agent’s own sandbox.", also while both ask |
| The one-agent switch, on an agent's [Connect page](#connect) and in the [Connections window](#the-connections-window) | "Lets Codex run your low-risk commands without asking you, except ones that use your saved secrets or protected folders. They run outside its own sandbox." | "Lets Codex run your low-risk commands without asking you, except where you chose to be asked. They run outside its own sandbox.", also while both ask |
| [Save a secret](#save-a-secret) | "Kept in your Keychain. Only approved commands that name <name> get it, while they run." and "Commands that name it can use it once you approve them." | The default's notice, and "Low-risk commands that name it can use it right away, except where you chose to be asked. Others wait for your approval." |
| [An import](#saving-secrets) | "Overcoil copies each value into your Keychain. <Client> never sees them, and a command still needs your approval to use one.", or for one entry "Overcoil copies the value into your Keychain. <Client> never sees it, and a command still needs your approval to use it." | "… Low-risk commands can use them without asking you, except where you chose to be asked.", with "it" for one entry |
| [A typed value](#saving-secrets) | "Overcoil saves the value into your Keychain. Nothing else keeps it, and a command still needs your approval to use it." | "… Low-risk commands can use it without asking you, except where you chose to be asked." |
| [The Secrets window](#the-secrets-window) | "Kept in your Keychain. A command you approve can use one by its name. Values are never shown." | "Kept in your Keychain. Low-risk commands can use one by its name without asking you, except where you chose to be asked. Values are never shown." |
| [A folder's request](#other-pages) | The other column's | "Overcoil reads command files from it. Low-risk commands in it run without asking you, except where you chose to be asked, and high-risk ones wait for your approval." |
| Setup's [Full Disk Access](#step-3-of-4-permissions) and [review](#step-4-of-4-ready-to-set-up) | The words each gives for the box unticked | The same while `always` asks; otherwise the default's |

[Welcome](#welcome)'s second step describes the default, before any choice; while `always` asks it
says "Ask your agent to save it as a command, and approve it with Touch ID."

### Client names

Every screen names a client by the name it goes by, never by its enrollment name when that name
is one of these (`spec/protocol/principals.md`):

| Enrollment name | Said |
|---|---|
| `claude-code` | Claude Code |
| `codex` | Codex |
| `raycast` | Raycast |
| `stream-deck` | Stream Deck |
| `cli`, the command-line tool's default | Terminal (overcoil command); "Terminal" in the line that says who asked a request, in [who started a run](#who-started-a-run) and in the Connections window |
| `mcp`, the default of `overcoil mcp` | MCP client (overcoil mcp) |
| any other | the enrollment name, which the person or the client chose |

A client's claimed display name is never its name here: claims are metadata. The app principal,
`app`, is the person: a run it asked for says "You", and a run a Stream Deck key started says "You
pressed it on Stream Deck".

### Capabilities

A connect page and a client's request read capabilities as these sentences, the one home of what
each lets a client do in the app's words. The sets each kind is offered are
[capabilities.json](../protocol/capabilities.json)'s, and what each allows is the operations'
([principals.md](../protocol/principals.md#capabilities)). A connect page lists what the client can
do with a check and what it can't with a cross, as [Connect](#connect) shows.

| Identifier | Sentence |
|---|---|
| `catalogue.read` | See your commands, schedules and settings, never a secret's value |
| `proposals.write` | Add and change command files in your folders. High-risk changes wait for your review |
| `runs.request` | Ask to run commands. Each run passes every check, and asks you first when the command needs it |
| `runs.observe_own` | Read the runs it asked for and their results |
| `runs.observe_all` | Read every run, scheduled ones included |
| `runs.cancel_own` | Stop the runs it asked for |
| `runs.cancel_all` | Stop any run |
| `schedules.propose` | Nothing: a schedule is part of its command file |
| `repair.build` | Gather a run's evidence into a repair package |
| `repair.read_shared` | Read the repair packages you share with it |
| `repair.read_own` | Read the repair packages of the runs it can read |
| `repair.read_all` | Read every repair package |
| `diagnostics.read` | Read Overcoil's diagnostics |
| `diagnostics.probe` | Run Overcoil's diagnostic checks |
| `exports.write` | Write Raycast scripts for your commands |
| `app.open` | Bring Overcoil forward to show you something |
| `runs.observe_scheduled` | Read the runs your schedules started, and their results |
| `runs.without_approval` | Run commands that need no approval without asking you |
| `keys.record` | Record which commands its keys name |

A Raycast or Stream Deck client reaches only the commands on its button, so its connect page reads
`runs.request` as "Run the commands whose file lists its button. Each run passes every check, and
asks you first when its approval says so". `schedules.propose` is retired and no kind is offered it
([principals.md](../protocol/principals.md#capabilities)); an enrollment recorded before it retired
still holds it, so it has a sentence.

No client gets `runs.observe_scheduled` when it connects. A connected MCP or command-line client asks for it with a
request, the decision window shows it as [Scheduled runs access](#scheduled-runs-access), and the
person allows it with Touch ID (`ARCHITECTURE.md` §4.7) or declines it. Withdraw in the
[Connections window](#the-connections-window) takes it away, with no Touch ID.

A Raycast or Stream Deck client reaches only the commands whose file lists its button
([principals.md](../protocol/principals.md#capabilities)); its row in the
[Connections window](#the-connections-window) says so.

### Timings

A schedule's timing ([schedules.md](../scheduling/schedules.md)) reads in one set of words on
every screen that names it: the Schedules window, the Commands window, the decision window, a
result and the notifications. "Weekdays at 7:00", "Every day at 9:00", "Saturdays at 10:00",
"Every 2 hours". Inside a line or a sentence the first word is lowercase, except a weekday's name
("· every day at 9:00 blocked").

### Days and times

Every instant reads in one of five forms, in the person's time zone and the system's clock. A form
that starts a line or a sentence is capitalized ("Today at 8:30 · by its schedule").

| Form | Reads | For |
|---|---|---|
| Time | "10:31" | An instant of today on a line that already places it in the day: "Asked 10:31", "Started 10:42 by you". Elsewhere an instant before today reads as day and time; a run row under a date group that names its day, today, yesterday or a date, shows the time alone whatever the day, and one under "Earlier this week" its day and time |
| Day | "today", "yesterday", "tomorrow"; a day within six days of today by its weekday alone, "Monday"; otherwise the weekday and the date, "Saturday, Oct 4" | When a line names the day alone: "Yesterday · nothing runs until you approve it", "Since Thursday, Oct 2" |
| Day and time | the day, "at", and the time: "today at 8:30", "tomorrow at 7:00", "Monday at 8:30", "Sunday at 9:00", "Saturday, Oct 4 at 10:00" | Every other instant with its time: a last run, a next run, a revision's writing, when a lockdown was observed |
| Date | "Sep 18", with the year when it isn't this year's, "Sep 18, 2025" | The day a decision or a record dates from: an approval, a connection, a slot's value, a pause, an artifact's expiry |
| Recent | the time for an instant of today, "9:00"; the short weekday within six days before today, yesterday's included, "Fri"; otherwise the short date, "Sep 8", with the year when it isn't this year's, "Sep 8, 2025" | When a run in the menu's [Recent](#the-menu) ended: "Fri · Claude Code" |

### Who started a run

The menu's Recent and a result always say who started a run, by its source alone:

| The run | Its line adds |
|---|---|
| Asked for by the app principal, an offer the person took included | "manually" |
| Asked for by a Raycast client | "Raycast" |
| Asked for by a Stream Deck client | "Stream Deck" |
| Asked for by an agent host or the command line | the [name it goes by](#client-names): "Claude Code", "Codex", "Terminal" |
| Started by a schedule | "scheduled" |
| A detached run | "handed off by" and the title of the flow that handed it off |

A run the record ties to none of these adds nothing; the line never guesses where a run came from.
In a Recent row these words come last, after when the run ended. A run that didn't start has none
there: its row says only that it didn't.

### A run made for one item

A flow can run or offer one command once for each item of a list, so several runs of it stand side
by side. A run taken from such an offer, and a detached run a flow handed off for one item, is named
by the item: `run.status`'s [`item_label`](../protocol/operations.md#where-a-run-came-from), at most
80 characters, with its hidden characters [escaped](#escaped-characters) as an offer's row writes
them. The label is the row's title in the menu and its result's heading, and its command's title
stands beside it. No sensitive input ever gives one. Every other run is named by its command.

## Escaped characters

The output log, wherever it shows (a run's [result](#run-result) and the whole log, and what Copy
details carries), the text of a file a result shows, by the output log's rule, and what the [Run with Touch ID](#run-with-touch-id) page shows will run (its
inputs, its target and the invocation), set apart every character that
would draw as nothing or change how the text around it reads, by one rule. Each is written as an
escape, drawn apart from the text around it where the text is a token or a log line, and escapes
side by side read as one run:

- **A control character,** general category `Cc` (U+0000 to U+001F, U+007F and U+0080 to U+009F),
  is written `\xHH` per UTF-8 byte, in lowercase hexadecimal: `\x1b`, `\xc2\x85`. In the output
  log a line feed ends its line and a tab is kept as it is; the Run with Touch ID page escapes both,
  `\x0a` and `\x09`.
- **A format character or a default-ignorable code point,** general category `Cf` or the
  `Default_Ignorable_Code_Point` property in Unicode 17.0, and the line and paragraph separators
  U+2028 and U+2029, is written `\u{hhhh}`, its code point in lowercase hexadecimal of at least
  four digits: `\u{200b}`, `\u{e0041}`. These are exactly U+00AD, U+034F, U+0600 to U+0605,
  U+061C, U+06DD, U+070F, U+0890 and U+0891, U+08E2, U+115F and U+1160, U+17B4 and U+17B5, U+180B
  to U+180F, U+200B to U+200F, U+2028 to U+202E, U+2060 to U+206F, U+3164, U+FE00 to U+FE0F,
  U+FEFF, U+FFA0, U+FFF0 to U+FFFB, U+110BD, U+110CD, U+13430 to U+1343F, U+1BCA0 to U+1BCA3,
  U+1D173 to U+1D17A and U+E0000 to U+E0FFF. Among them are the zero-width characters (U+200B to
  U+200D, U+2060), the byte-order mark U+FEFF, the bidirectional marks, embeddings, overrides and
  isolates (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069), which can make an
  argument read in an order it doesn't hold, the variation selectors and the tag characters. An
  emoji joined by U+200D shows its parts with each joiner escaped between them, and one with a
  variation selector shows the selector escaped after it.
- **A byte that isn't UTF-8,** in the output log, is written `\xHH`.

Every other character, other combining marks and spaces among them, is drawn as it is. The rule
changes only what is shown: Run allows the invocation as the runtime prepared it.

## Where Touch ID is asked

Every word and mark that says Touch ID is asked follows what the safety values in force ask of
presence, as `runtime.status` reports them in `settings.presence`
([presence.md](../policy/presence.md#what-the-settings-file-changes)), and the screens below
describe the defaults. A button carries the Touch ID mark, and a screen reader hears
"Asks for Touch ID", exactly while the decision it sends asks for Touch ID: a key turned off takes
the mark off its decisions' buttons, and `presence.also_ask_for` puts it on the buttons of the
decisions it lists (Disable, Archive, the Schedules window's Pause all, the stop question's "Stop them" and "Let them
finish" for the decision they send, Disconnect, Withdraw, Skip clean-up, an offer's and a waiting
step's decision, and a folder's Remove). A window's note names only its actions that ask, in its
own order, as "<actions> ask for Touch ID." ("… asks …" for one), and the window shows no note
while none does. The Schedules window's notice also names the actions that don't ask, and its
row Pause buttons, as icon buttons, carry no mark but announce it
([the Schedules window](#the-schedules-window)). A line that says a decision takes Touch ID says so only while it does:

| Where | While it asks | While it doesn't |
|---|---|---|
| [Approve changed](#approve-changed)'s note (`presence.approve_version`) | "It now reads a secret, so it needs your Touch ID." | "It now reads a secret, so it needs your approval.", and so for "It now has a schedule" and "It’s now on a button" |
| A profile request's footer (`presence.approve_version`) | "The commands that use it ask for your Touch ID again before their next run." | "The commands that use it ask for your approval again before their next run." |
| [Fix with](#fix-with)'s box (`presence.approve_version`) | "… If its fix needs approval, it comes back to you for one Touch ID." | "… If its fix needs approval, it comes back to you." |
| Approving unchanged commands again (`presence.approve_version`) | "One Touch ID covers the commands selected." and, under the choices, "macOS asks for Touch ID or your password. Cancelling makes no decision." | Neither |
| Setup's [connect step](#step-2-of-4-connect-your-tools) while no folder is registered, and its [review](#step-4-of-4-ready-to-set-up) (Set up asks for Touch ID) | "Choose what to connect. One Touch ID at the end connects them all." and "One Touch ID sets up everything you chose." | "Choose what to connect. They all connect when you finish." and "Set up sets up everything you chose." |
| Setup's [connect step](#step-2-of-4-connect-your-tools) once a folder is registered (`presence.connect_client`) | "Each one connects in one press with Touch ID. Overcoil installs what’s missing." | "Each one connects in one press. Overcoil installs what’s missing." |

While `presence.allow_password` is false, every sentence that names the password drops it: the
Touch ID area's "Use Touch ID in the macOS dialog.", the re-approval's "macOS asks for Touch ID.
Cancelling makes no decision." and recovery's "Select an option to recover with Touch ID." and
"Recover asks for Touch ID.". Recovery, a run's confirmation, a capability other than
`runs.observe_scheduled`, retention and a settings page's approval always ask, whatever the file
says.

## The menu bar icon

Artboards: **Menu Bar Icon Idle**, **Menu Bar Icon Running**, **Menu Running Row**, **Running Option C Flowing Coil**,
**Menu Bar Icon Needs You**.

The icon is the app's home. Its three states:

- **Idle:** the Overcoil glyph, the [spring](visual-system.md#the-brand) as one line, alone and
  still.
- **Running:** while any run is past its dispatch boundary, the coil flows: drawn at 30% with a
  solid segment a third of its length travelling along it, one loop about every 1.8 seconds,
  linear and repeating. **Running Option C Flowing Coil** draws three moments of the loop,
  **Menu Bar Icon Running** the one shown where nothing moves. With the Mac's Reduce Motion on, the
  icon stays on that one. The icon carries no number and keeps the idle icon's width; how many
  runs is said in the menu's Running and to a screen reader ([Accessibility](#accessibility)).
  Once nothing runs, the coil is solid and still again.
- **Needs you:** the glyph with the attention badge, while anything waits in the decision window,
  whatever runs: on a flowing coil, the badge stays still on it.

It shows while the settings file's `menu_bar.show` is true. Its states are words to a screen reader
([Accessibility](#accessibility)), never color alone.

## The menu

Artboard: **Menu Bar Menu**, in [glass](visual-system.md#glass) as **Menu Bar Menu Glass**, the one
glass surface. Clicking the icon opens it. So does the settings file's
`menu_bar.shortcut`, Option-Command-O unless the file names another, from any app, which closes it
again while it shows, and the link `overcoil://menu` ([links](#links)). Neither adds anything to
the menu, and with the icon hidden there is no menu for either to open.

- **The head:** "Overcoil", the wordmark after the [brand's](visual-system.md#the-brand) bare
  spring. While the runtime answers it holds nothing else, so nothing there reads as a run under
  way. Only while the runtime doesn't answer does a chip for it follow, with what to do under the
  head: "Stopped" while launchd doesn't hold its helper, "Not responding" while it does or the
  app can't tell. The head is as tall with the chip as without it.
  A copy opened from anywhere but `/Applications/Overcoil.app` or `~/Applications/Overcoil.app`
  leaves the background item alone ([layout.md](../storage/layout.md#installing)), and its head
  says so under the chip's place: "This copy of Overcoil isn’t in the Applications folder, so it
  leaves the background item alone." The note names no path, since the installed copy may be in
  either folder, or nowhere yet.
- **Running** (**Menu Running Row**): each run past its boundary, laid out as a Needs you row is, the spinner where its tile stands, with no fill behind it. Under
  its title one line says how long it has run ("48s", "1m 12s"), after a flow's place among its
  top-level steps ("Step 1 of 4 · 48s") or after "Stopping" for a run that is
  [stopping](#run-outcomes) ("Stopping · 48s"). A run made for [one item](#a-run-made-for-one-item)
  is titled by the item on one line, cut short at its end ("Invoice emails arrive too late"), and
  its line starts with its command's title ("Resolve one issue · Step 1 of 4 · 48s"), which is cut
  short before the step and the time are. Artboard **Menu Named Runs Dark**. A row opens the run's [result](#run-result), except
  a stopping flow's while one of its clean-up steps is left, which opens the decision window at
  [Skip clean-up](#skip-clean-up). At its end, a run that isn't stopping has Stop, an icon button
  with the square and the tooltip "Stop", which asks [whether to stop it](#stopping-a-run) under its
  row; a stopping run has none.
- **Needs you · N:** one row per page waiting in the decision window, in the window's
  [order](#the-order-of-what-waits), each with its command's title and its
  [state words](#command-states) ("Needs secret slack_token", "Changed by Codex"); a row opens
  the decision window at its page, and a waiting run's row with its Touch ID dialog up
  ([Run with Touch ID](#run-with-touch-id)). An offer a flow made for one item of a list is named
  by the item ("Search times out on large files"), as `offer.list` labels it, with the command and
  the flow under it ("Fix issue · Weekly triage offers it"); any other offer is named by its
  command, with "Weekly triage offers it". One flow's offers take at most three rows, then one row
  for the rest, titled "5 more" with "Weekly triage offers them", which stands where the next
  offer's row would and opens its page; a single one left over keeps its own row. N still counts
  every offer. Their tile is the neutral one with the play glyph. An offer whose command's file, or whose flow's, is gone has no row and no page
  ([flows.md](../policy/flows.md#offers)). Artboards **Menu Rows Offers Dark** and **Menu Rows
  Offers Light**.
  While macOS lets the helper post nothing, a row about that is the section's first (**Menu
  Notifications Off Dark**, **Menu Notifications Refused Dark**, **Menu Notifications Blocked
  Dark**), titled "Notifications are off", as `runtime.status` reports `notifications`
  ([operations.md](../protocol/operations.md#runtimestatus)):

  | `notifications` | Its line | At its end |
  |---|---|---|
  | `not_asked` | "You won’t hear when a run fails" | Allow, which asks for the permission (`decision.request_notifications`) and leaves the menu open |
  | `asking` | "You won’t hear when a run fails" | "Asking", with nothing to press |
  | `refused` | "macOS refused the request" | Try again, which asks once more as Allow does |
  | `off` | "Turned off in macOS" | Open System Settings, which opens its notifications pane |
  | `authorized`, `unavailable` | No row | |

  N and the icon count it once. It has no page in the decision window and opens none; its button is
  all it does, which the arrow keys reach and a screen reader calls "Allow notifications",
  "Try again to allow notifications" or "Open System Settings for notifications". The app reads the
  settings again as the menu opens with the row in it, while it shows, and for 10 minutes after its
  button was pressed, so the row goes by itself once the person allowed them. There is no row, and
  nothing is counted, while the settings file has both `when_a_run_finishes` at `none` and
  `when_something_needs_you` at false
  ([settings-file.md](../storage/settings-file.md#what-a-key-means)).

  **Asking shows for at least a second.** macOS can answer within milliseconds, so once Allow or Try
  again is pressed, here or in [setup](#step-3-of-4-permissions), the row says "Asking" for at least
  1 second, whatever `runtime.status` reports meanwhile, an authorization included, and also when
  the menu closes and opens again. Then it says where notifications stand, which is still "Asking"
  while the request waits. A second press within that second does nothing. The request is sent at
  once and nothing but the row, with the one it adds to N and the icon, waits for the second. While
  no runtime answers there is no row; one that started meanwhile is followed from its own report
  once the second has passed.
- **Recent:** the latest runs that ended, newest first, each with its mark, which says how it
  ended: a check for a run that succeeded, a red cross for one that failed, with its line in
  `danger`, and a grey cross for one a stop cancelled. Its line is when it ended in the
  [Recent form](#days-and-times) ("9:00"), then [who started it](#who-started-a-run) ("9:00 ·
  scheduled", "8:52 · Codex", "Fri · Claude Code", "Fri · manually"). A run that didn't start
  takes the failed row's red cross, and since nothing else tells the two apart, its line says
  "didn't start" after the time and no more ("16:10 · didn't start"): its [result](#run-result)
  says why and who started it. A run made for [one item](#a-run-made-for-one-item) is titled by the
  item. The routine's summary is no part of the line: the result shows it. A long title is cut
  short at its end and the line isn't ([long content](visual-system.md#long-content)). A Recent or
  Running row's whole name, an item's label with its command after it, shows as its
  [tooltip](visual-system.md#long-content) and is what a screen reader says.
  A row opens its [result](#run-result).
- **Commands** with the number of rows under the folders' headers in the
  [Commands window](#the-commands-window), which it opens. It leaves out the archived commands,
  which the window lists apart, and the files it lists no row for: a file that declares no ID and
  a command whose file is gone from a folder Overcoil can read.
- **Secrets** with the number saved ("3"), opening the [Secrets window](#the-secrets-window).
- **Connections** with the number of connected clients, opening the
  [Connections window](#the-connections-window).
- **Schedules** with the number of schedules on and paused ("2 active · 1 paused"), each part only
  when it is above zero and no count when there is no schedule, opening the
  [Schedules window](#the-schedules-window). It counts the schedules that window shows, so not one
  whose command's file is gone. A schedule under review counts in neither part: it runs
  nothing until its command is approved again ([states.json](../scheduling/states.json)). Artboard
  **Menu Row Schedules Paused** draws the row with none on ("2 paused").
- **Appearance:** a small three-way switch, System, Light and Dark, that sets the settings file's
  `appearance` at once with no Touch ID ([visual-system.md](visual-system.md#appearance)), as
  `settings.set` ([decisions.md](../policy/decisions.md#preferences-the-app-writes)).
- **Settings** (⌘,), opening `~/Overcoil/overcoil.yaml` in the person's editor. ⌘, opens it while
  the menu shows. Lines of the file that aren't applied wait in Needs you
  ([the settings file's problems](#the-settings-files-problems)).
- **Quit Overcoil** (⌘Q), which quits the app and never the runtime: runs and schedules go on.

The shortcuts of Settings and Quit sit at the row's end in a column 24 wide, aligned to its right.

Artboard: **Menu Separate Sections**. Running, Needs you and Recent stand in that order between the
head and the rows from Commands down, which always show. A section with nothing in it is absent,
its label and its rule with it. Each has a list of its own, which shows at most 3, 4 and 5 rows and
scrolls past them under its label, and shows fewer on a low screen
([long content](visual-system.md#long-content)). The label's count and the icon count everything
that waits, in view or not. The arrow keys move through every row in the order shown, from one
section into the next, and bring the row they reach into view in its own list. Each time the menu
opens, every list is at its top.

### The stop question

Artboard: **Stop Running Flows Question**. Pausing schedules in the
[Schedules window](#the-schedules-window), one or all, and Disconnect in
the [Connections window](#the-connections-window), ask it once while a flow the schedules or the
client started is running, or while the app couldn't read every run that could be one. "Stop the
running flows too?", then what is running: "Pausing schedules started 1 flow that is still
running." ("… 2 flows that are still running.") or, disconnecting, "Codex started 1 flow that is
still running." with the client's [name it goes by](#client-names); when no such flow was found but
a run went unread, "The schedules may have started flows that are still running." or "Codex may have
started flows that are still running." The buttons are Cancel, which decides nothing, "Stop them"
and "Let them finish". The default is "Stop them" when disconnecting, since disconnecting a
client usually means the person no longer trusts it, and "Let them finish" when pausing the
schedules, which is routine, as the settings file's `flows.when_disconnecting_a_client` and
`flows.when_pausing_schedules` say ([settings-file.md](../storage/settings-file.md)). The choice goes
with the decision as `running_flows`
([decisions.md](../policy/decisions.md#decisionrevoke_client)), and neither asks for Touch ID
under the defaults; while the settings file adds Touch ID to the pause or the disconnection,
both carry the Touch ID mark and the choice goes with it.

The menu decides nothing itself but the appearance, a preference, and a running row's Stop, which
stops a run as a client with `runs.cancel_all` can and is no human decision
([stopping a run](#stopping-a-run)). Its notifications row only hands the question to macOS, whose
own prompt or System Settings takes the answer. Every other row opens a page of the decision window,
a result or a window of the app, so the approval channel stays the app's.

A row that opens something closes the menu first, as a macOS menu does, whether it is clicked or
pressed with Return: a Needs you, Running or Recent row, the notifications row's Open System
Settings, Commands, Secrets, Connections, Schedules and Settings. The Appearance switch acts at once and leaves it open, and so do a running row's
Stop and the question it asks. The menu is the one surface that closes when
the keyboard leaves it, as it does when a window it opened comes forward; every window stays open
until the person closes it, but the decision window, which closes itself once nothing waits
([the windows](visual-system.md#the-windows)).

### A run's time so far

A run under way says how long it has run in the menu's Running, on its
[command's row](#a-commands-run-on-its-row) and in its [result](#run-result), and the time counts
every second there, at the run's own second, so no number is skipped or shown twice. From an hour
on it is said in hours and minutes and changes with the minute. It counts from the start the app
already read, asking the runtime nothing, and only while a surface that shows one is on the
screen: with the menu closed and no such window in sight, nothing counts.

### Stopping a run

Artboards: **Menu Bar Menu Stop Question**, **Commands Running**, **Result Running**, **Result
Running Stop Question**. Stop on a running row of the menu, on a command's row in the
[Commands window](#the-commands-window) while a run of it is under way, or in the footer of a
[result](#run-result) under way, asks first, in place: in the menu a box under the run's row in
Running, in the Commands window a band under the command's row, as Remove asks under a folder's
header, and in the result a strip across the window above its footer, while the footer's Stop is
hidden. The question is "Stop
<title>?" with the run's title as the row or the result shows it ("Stop Deploy staging?"), then "Overcoil stops it now. What it already did
stays done.", with Cancel, which decides nothing, and Stop, on the danger fill. One question asks
at a time, and it goes once its run ends.

Stop takes no Touch ID, whatever the settings file asks of presence: it only narrows, as Disable
and pausing do, and it is no human decision. The app sends [`run.cancel`](../protocol/operations.md#runcancel)
for the run as the app principal, which holds `runs.cancel_all`, the same cancellation an agent's
`run_cancel` asks for: a flow stops and still runs its clean-up steps
([flows.md](../policy/flows.md#clean-up-steps-after-a-stop)), and a run past its boundary is
[stopping](#run-outcomes) until its process group ends, then ends with the outcome its stop gave
it, "Cancelled" for a run the stop ended. Skip clean-up names the person as the one who stopped it
("you stopped it 1 min ago"). A run that ended before the answer came stops nothing, and the
question closes as it does for a stop the runtime recorded; a refusal is the footer line of the
result or the Commands window, whichever asked, and in the menu the question closes and the menu reads its runs again.

## The decision window

Artboards: **Decision Approve New Command**, **Decision Approve Changed Command**, **Decision Run
With Touch ID**, **Decision Give Secret**, **Decision Scheduled Runs Access**, **Decision Every
Run Access**, **Decision Waiting Step**, **Decision Skip Clean-up**, **Decision Connect Stream
Deck**.

One window, titled "Needs you", opens from any Needs you row, a notification or a link; with
nothing waiting it doesn't open, and a link to something answered meanwhile opens it at what waits
now, or not at all. It opens on its own only while the settings file's
`app.decision_window_opens_itself` is true, or `menu_bar.show` is false
([settings-file.md](../storage/settings-file.md#what-a-key-means)): then something new waiting, one
no read before it listed, opens it at its page, without the keyboard, unless the person is in the
middle of another page; an open window adds it to its pager. By default nothing opens it but the
person. It pages through everything waiting in [its order](#the-order-of-what-waits), with "N of
M" and arrows in its title bar while more than one page waits; with one page the pager's place
is empty. Every page has the same parts: a line naming who
asked and when, the title, the facts, and a footer with one sentence of what the decision covers
and two buttons: the decision's, and the one that dismisses it, Decline for a proposal, a connection
or a client's request, Cancel for a run and Not now for a secret. The decision's button carries the Touch ID mark when the decision takes Touch ID
([approval.md](../policy/approval.md#what-takes-touch-id)); pressing it shows the system's Touch
ID dialog, and the page shows "Waiting for Touch ID" until it answers. The dialog takes the
keyboard from the window whose button showed it, so once it answers, whether the person touched,
cancelled or it failed, that window comes forward again with the keyboard while it is open: the
decision window, the Secrets, Commands or Connections window, or setup. While the dialog is up
that window stays where it is, above other apps' windows and under the dialog, so it never goes
behind the app macOS makes active when the dialog goes and comes back. Only a waiting run the
person opens presses its button by itself ([Run with Touch ID](#run-with-touch-id)); the window
opening on its own and the pager press nothing. Closing the window or
Escape decides nothing: every page stays waiting. Each dismissal says what it does and decides
only that. The window has no empty state.

The person closes the window with its close button or Escape, or a dismissal that leaves nothing to
show, the clean-up's Let it clean up and the recovery's and the re-approval's own dismissals, which
set aside the one page they show. A page's decision, any other dismissal, a refusal, the Touch ID
dialog's answer and a change in what waits move it on to the first page waiting, in its order,
while one does.
Once nothing waits, the window closes itself, the one exception to
[only the person closes a window](visual-system.md#the-windows): whether its last page was decided
on the page, with or without Touch ID, in another window, such as Reject request on a tool's row
in the Connections window, or resolved or expired by the runtime. A page that stays to say why,
a run whose confirmation ended when it was pressed and an import that left entries unsaved, keeps
the window open until the person moves on from it. A refusal leaves the page open, saying why.

The window is as tall as its page, up to 800, as every window is, and never taller than the
screen ([long content](visual-system.md#long-content)). A taller page scrolls once, between the
title bar and the footer; nothing inside it scrolls on its own. The footer, with its sentence and
its buttons, always shows.

### The order of what waits

The menu's Needs you and the window's pages are in one order: a page that blocks another comes
before it, and the pages that block it before it in turn, and every other page keeps its place,
oldest first. A page that blocks another comes up to just before the first page it blocks, and no
further. A page blocks another in two ways, each one the contracts state, and nothing else
orders a page:

- **A secret name with nothing saved** blocks each waiting command whose file uses it: it is asked
  for before the version's tap ([approval.md](../policy/approval.md#saved-secrets)).
- **A command or sub-flow that needs approval of its own** blocks each waiting flow that names it
  as a step or service, or that runs it inside a sub-flow, at any depth: the flow can't be approved
  until it is
  ([flows.md](../policy/flows.md#children-approved-with-the-flow)). A child the flow's tap
  approves with it has no page, and blocks nothing.

So a flow waits after the steps it needs, even when it was proposed before them. Flows whose steps
lead back to each other, which only a composition error makes and nothing can approve, are cut
where the order reaches a page again, so each page is listed once.

### The Run block

A command's page ends with its Run block, a panel below every other the page shows, the facts and
a flow's Steps among them, so showing its code moves nothing above it. Its heading row holds the
block's head, "Run · bash", and at its end, 16 apart, the code's toggle and "Open file", each at 12
with a 14 point glyph 6 after it: the toggle at 12 medium in `body` with a chevron, "Open file" in
`muted` with its arrow. The code is hidden each time a page is shown, when the window opens at it
and when the pager or a decision brings it back, and the panel is that row alone, with no rule
under it; the toggle reads "Show code · 5 lines", or "Show code · 1 line", with a chevron down.
Pressing it shows the code inline below a rule, at its full length, and it reads "Hide code" with a
chevron up; pressing that hides the code again. Showing or hiding it decides nothing.

The code sits on `inset`, 20 across and 12 down, monospaced at 12 in `body` on lines of 24. Each
line follows its number, counted from 1 at the block's first line, right-aligned in `muted` in a
column 12 wide, or as wide as its widest number, 16 before the code; the numbers are never part
of the code's text. A line wider than the panel wraps: its rows after the first start where its
text does, its leading spaces kept as an indent every row keeps, so a wrapped line stays to the
right of its number, which it has one of, on its first row. Nothing scrolls sideways.

### Review

A new command (**Decision Approve New Command**): "<Client> proposed a new command · <when>", or
"A new command was added to your folder · <when>" when no client wrote it, the title, the author's description, at most 480 wide, then the facts the runtime reports in a
panel headed "Details", each a row:

| Row | Shows |
|---|---|
| Risk | Only when the version's run setting is `automatic` and its file's `risk` [means `high`](../format/parsing.md#the-risk): "High, as its file says", the author's statement, never the engine's verdict |
| Runs | The [run setting](#run-settings) |
| Folder | The command's working folder and each path parameter's `within`, as paths with `~` for the home folder ("~/Feedback") |
| Schedule | Each schedule the file holds, as its [timing](#timings) with its missed-run policy beside it in `muted` at 12 ("a missed run is skipped"), the timing whole on its line and the policy wrapping beside it where the row is too narrow for both, and under them, on a line of its own, right-aligned in `muted` at 12, "next" and its next due instant in the Day and time form ("next tomorrow at 9:00") when the runtime lists one; or "None" |
| Buttons | The buttons its file lists, "Raycast", "Stream Deck" or both; the row is left out when the file lists none |
| Uses secret | Each saved secret the file names, with a badge beside it: "Saved" in `ok`, or "Not saved yet" in `warn`, 6 across and 2 down |
| Uses profile | Each [profile](../environment/profiles.md) the file names, once each in the order it lists them, in the monospaced face like a secret's name, with no badge; the row is left out when the file names none |
| Examples | The saved examples' status for this version, when it has saved examples, as a badge: "Passed · 2 of 2" in `ok` with a check, the cases that passed of all of them, "Failed" in `danger` with a cross, or "Not verified". With "Failed", Approve reads "Approve anyway" and records the override ([decisions.md](../policy/decisions.md#decisionadmit)) |
| File | The file's path, opening it in the person's editor |

Last, the [Run block](#the-run-block). The footer says "Approves this
exact version. Changing the file asks again." with Decline and Approve, which takes Touch ID.

A version whose run setting is `automatic` while its file's `risk` means `high`
(**Decision Approve High Risk**, in light and dark, [decision 0052](../decisions/0052-let-a-command-of-any-risk-run-automatically.md))
shows, under the description and above the Details, the notice a window puts at its top, led by
the warning glyph: "Its file marks it high risk. Once you approve it, it runs without asking you,
on its schedule too.", or, when its file holds no schedule, "Its file marks it high risk. Once you
approve it, it runs without asking you." Its Details lead with the Risk row. A version its file
marks low risk, and one that asks for Touch ID on every run, shows neither.
Decline rejects the proposal, with an optional note for the agent. A file that schedules a
`touch_id` command shows "It asks for Touch ID on every run, so it can't run on a schedule" in
place of Approve, and the agent changes the file. So does a file whose approval can't be put
together, in the footer's attention treatment: a profile it names that is neither saved nor
shipped, "It uses the profile node-tools, which Overcoil doesn't have, so it can't be approved";
profiles the runtime didn't report, "Overcoil couldn't read the profiles it uses, so it can't be
approved"; a flow that runs a command with no approval in force that its tap can't approve with it,
the first such step's child by its title, "“Clear developer caches” isn't approved yet, so this
flow can't be approved until it is", or for a sub-flow "“Weekly digest” is a flow that isn't
approved yet, so this flow can't be approved until it is", but for a sub-flow that needs no approval
of its own, the first command inside it, at any depth, that needs one and has none, "“Delete old
branches” needs your approval first, then you can approve this flow."; a flow whose steps the runtime didn't
report, "Overcoil couldn't read this flow's steps, so nothing was asked"; a flow whose
`admission.forecast` it didn't answer, "Overcoil couldn't read how this flow's steps would run, so
nothing was asked", which comes before any step's child is named, since without the forecast no
child is known to be approved with the flow; a step the forecast derives no grant for, by its
child's title, "Overcoil couldn't tell how “Clear developer caches” would run in this flow, so
nothing was asked"; and any other fact the approval records that the page lacks, "Overcoil
couldn't read everything this decision records, so nothing was asked". A press of a page's buttons that does nothing never passes silently: the footer shows
why in the failure ink, in the refusal's own words, one of these sentences, or "Overcoil
couldn't reach its runtime. Try again in a moment." when the runtime didn't answer, and the
buttons stay offered. A version's approval the runtime refuses for anything but presence says
so in its box instead ([below](#a-refused-approval)). A name the file uses
with no secret saved shows the [Save a secret](#save-a-secret) page first. A flow shows its steps
in a panel headed "Steps", above its Run block, each with its number in a ring, its child and
whether it "runs automatically" or "asks for Touch ID"; a step whose child needs no approval and has
no approval in force that admits its file, never approved or changed since, reads "approved with
this flow", since the same tap approves that child
([flows.md](../policy/flows.md#children-approved-with-the-flow)), and a step whose child needs its
own approval first reads "not approved yet". Under a step whose child is a sub-flow approved with
this flow, as **Decision Approve Flow Inner Flow** draws it in light and dark, a list names the
commands inside it that the same Touch ID approves: 12 under the step's row, behind a 1 point line in
`edge` 10 from the row's left, its text 21 past the line, in line with the steps' names, and its rows
8 apart, each the command's title at 12 in `body` and, at its end at 12 in `muted`, the saved secrets
and then the profiles its file names, separated by commas, "uses slack_token", or nothing for a
command that names none. The list runs in the written order of the steps at any depth, each once, a
sub-flow inside it before what it runs, and leaves out a command approved already. A step reads "not approved yet" too when the tap would approve its child with the flow but the saved examples of that child, or of a
command inside it, failed on its file, and the footer says so in place of Approve,
from the forecast, before the person presses anything: "“Prune worktrees” failed its saved examples,
so this flow can't be approved until they pass". Below the Steps, in a panel headed "Decided at
run time", it lists every dynamic edge of the step grants the tap records
([flows.md](../policy/flows.md#step-grants)), then each input of a detached step bound to a value
decided at run time, which its command's own approval covers: one row each, at 12 in the
monospaced face in `body`, wrapping, the input as `step.input` and, after an arrow, what decides
it: a flow input by its name ("scan.min_age_days ← min_age_days"), an earlier step's output,
collection or deliverable by the step and its pointer or name ("caches.kinds ← scan
/clearable_kinds"), a fan-out's item by the step and output its list comes from
("events.date ← days /days"), a readiness value as "the readiness of server" and a lease as "a
lease of port". A row an agent's output decides, as `command.graph` marks it, ends with "from an
agent" at 12 in `muted`. Approving the flow accepts every row: nothing on the page is ticked or
chosen, and the grants the one Touch ID covers carry exactly these edges. A flow with no dynamic
edge leaves the panel out. Below it, in a panel of their own, the page lists the flows the same
tap re-acknowledges. When the tap approves children with the flow, the footer counts
the steps it marks: "Approves this flow and 2 steps with it. Changing the flow asks again.",
"1 step" for one, and for a changed flow "Approves version N and 2 steps with it. Changing the flow
asks again." Once a sub-flow is among them it counts every command the tap approves instead, the
sub-flow and those inside it, each once: "Approves this flow and 3 commands with it. Changing the flow
asks again.", "1 command" for one, and for a changed flow "Approves version N and 3 commands with
it. Changing the flow asks again."

### Approve changed

A changed command (**Decision Approve Changed Command**): "<Client> changed this command · <when>",
or "This command’s file changed · <when>" when no client wrote it, the title, a line naming the
version approved and when and that the command runs nothing, from any surface or schedule, until
this version is approved ("You approved version 3 on Nov 18. Until you approve version 4, it won’t
run."), "What changed" at 12 in `muted` followed by a badge for each change, in `warn` for one
that needs the person and neutral otherwise, in `body` on `raised`: the Run block's changed lines
("Run block · 3 lines", or "Run block changed" when only its runner changed), a secret it now uses
("Now uses ga_api_key"), a schedule added, changed or removed, a button added, whether its run
setting changed, and one badge for each other kind of change to what an approval covers
([digests.md](../format/digests.md#executable-digest)): "Inputs changed" (a parameter
declaration, its default included), "Environment changed" (`env` beyond a secret it now uses),
"Profiles changed", "Folder changed" (`cwd`), "Time limit changed" (`timeout_seconds`), "Outputs
changed", and "Settings changed" for any other member, such as `risk`, `success_exit_codes` or
`effects`. "Description changed" names a new description, which no approval covers. So every
change that makes a new version, or adds a button, has at least one badge. Then the change as a
diff in a panel headed by the file's name, monospaced at 12 medium in `ink`, with "Open file". The
diff compares the whole file, frontmatter and body as the file reads, so every line that changed
is in it, and shows it in hunks: each run of changed lines with one kept line before and after it,
as the canvas draws `tags: [reports]` and `params:` around an added schedule. Two runs that
would leave a single kept line between their hunks share one hunk; between two hunks, a row with
no mark holds "⋯" in `muted`, which a screen reader reads as "Unchanged lines left out", and no
such row comes before the first hunk or after the last. Each line after its mark on `inset`,
removed lines on `danger-bg` with a minus in `danger`, added lines on `ok-bg` with a plus in `ok`,
wrapping as the Run block's code does ([visual-system.md](visual-system.md#long-content)). When
the file the approval in force covered is no longer kept, there is nothing to compare: "Earlier
version not kept" is the badge, and the panel shows the whole file as it reads now, every line
unmarked. The page lists no fact rows: What changed names a secret, schedule or button the change
adds. A changed version whose run
setting is `automatic` while its file's `risk` means `high` shows the review
page's notice under that line. A note in the attention treatment says
when the change makes a command need approval that didn't before: for a version its file doesn't mark high risk, a secret it now reads, a schedule added or a button
added while the [approval settings](../policy/approval.md#the-approval-settings) ask for that and not for every command, such as "It now reads a secret,
so it needs your Touch ID", or "… so it needs your approval" while approving a version takes no
Touch ID ([Where Touch ID is asked](#where-touch-id-is-asked)). The footer: "Approves version N. Changing the file asks again." with
Decline and Approve. Decline rejects the new version with an optional note for the agent, and the
command stays refused until a version of it is approved.

A flow whose own file is the version approved, back to review because a command it runs changed
([flows.md](../policy/flows.md#child-revisions)), shows this page with "A step of this flow changed ·
<when>", when being the latest change among those commands' files, and the line naming the version
approved. What changed names each such step's command as a chip ("“Prune worktrees” changed"), the
Run block shows unchanged, since the flow's own file is the one approved, and the Steps list and Decided at run time follow as on a flow's review
page, a changed child the tap approves with the flow again reading "approved with this flow". The footer is a changed
flow's: "Approves version N and 1 step with it. Changing the flow asks again.", or "Approves version
N. Changing the file asks again." when the tap approves no child with it.

A flow whose own file changed too, such as a version that adds a schedule, shows the page as any
changed command does, and What changed names each command it runs whose pin no longer holds as a
chip after the flow's own changes. On either page, each such command the tap approves with the
flow again ([flows.md](../policy/flows.md#child-revisions)) gets a panel below the flow's diff and its note,
headed "Also approves “Prune worktrees”" with "changed" as a neutral badge at its end, holding
its file's diff against the file its approval covered in the diff's treatment, hunks included, or
its whole file unmarked when that earlier file is no longer kept, so the one
Touch ID approves no change of a child the page didn't show. Such a child has no page of its own
while it needs no approval: the flow's page is the one place it is decided. A command inside a
sub-flow the tap approves shows its change the same way, at any depth: its own chip and panel, in
place of a chip for the sub-flow, which has them only when its own file changed too.

### A refused approval

When the runtime refuses a version's approval or its challenge (**Decision Approve Refused ·
Schedule**), the page says so in a box at the top of its body, under the heading, in place of the
footer's failure line: on `danger-bg` inside a `danger-border` edge at radius 6, 16 across and 12
down with 8 between its parts; the 16 point warning mark and the title "It can't be approved
yet" at 13 medium in `danger`; the words at 12 in `body` on a line of 1.6; and, 2 below them, the
one next step that helps as a small button. The words come from the refusal's code and details,
from the core's strings, and say what happened, why and what to do, naming the command, the
schedule entry or the step by its command's title, as "Its schedule runs it with nobody there, but
the step Pick the issues waits for you to answer, so it can only be started by hand. Remove the
schedule or the waiting step from the file." with Open file. Each `schedule_refused` reason
([errors.json](../scheduling/errors.json)) and each other refusal of an approval has words of its
own; a refusal the app has no words for shows the runtime's own sentence, with no button. The next
step is one of:

- **Open file**, when the change belongs in the command's file;
- **Read it again**, which shows the page again, when the page was read before a change it didn't
  show;
- **Review**, which shows the page of the command a step runs when that page waits in the window,
  and otherwise **Show in Commands**, which opens the Commands window, when that command must be
  approved first.

The box stays until the page is shown again or Approve is pressed again, and Approve and Decline
stay offered. A refusal for presence is never a box: the Touch ID area says it, as for every
decision. The box names what stops the approval and never says the command, its steps or its
schedule are safe.

### Run with Touch ID

A run of a `touch_id` command (**Decision Run With Touch ID**): who asked ("You pressed it on Stream
Deck · just now"), the title, "This command asks for Touch ID on every run." after the Touch ID
mark, the bound inputs in a panel headed "Inputs", sensitive ones masked, and a panel headed "What
will run": the prepared invocation in the code treatment, with
[escaped characters](#escaped-characters). A `confirm_target` approval carried over
names its target values above the inputs. The footer says how the run reports back ("Runs once.
The key shows its progress." for a key, "Runs once. The menu bar shows its progress." otherwise)
with Cancel, which declines the run, and Run, which takes Touch ID. The Touch ID dialog's reason
names the command: "run “Print a message”", which macOS puts after the app's name.

Opening a waiting run's page directly, from its Needs you row, its notification or an
`overcoil://item` link to it, presses Run at once: the window opens at the page and the Touch ID
dialog comes up over it, with the page showing "Waiting for Touch ID" behind it. One touch runs it.
Cancelling or failing the dialog leaves the page with Cancel and Run and sends nothing, as a
cancelled dialog does after Run. The window opening on its own, the pager and a page whose Run takes
no Touch ID press nothing, and no dialog comes up while another decision's dialog is up, so that
dialog's answer reaches only its own decision. No other page presses its button when it opens.

Cancel declines the run with no Touch ID and moves the window on to the next page waiting, or
closes it when nothing else waits; a result window showing the run stays open, and reads as the
run's history does. Nothing says the run
was declined afterwards: no result, notification or page, and the run's waiting notification
leaves Notification Center ([Notifications](#notifications)). The run's history keeps it, as "Didn't
start" with "You declined it" ([Run outcomes](#run-outcomes)).

A run whose confirmation `run.pending` reports under `automatic`, such as an opened waiting step's
run inside its step's grant ([decisions.md](../policy/decisions.md#runpending)), says "Runs
automatically" in place of that line, and its Run takes no Touch ID.
The page ends when the confirmation does ([dispatch.md](../policy/dispatch.md#confirmations)), and
says why, except after the person's Cancel, which moves on to the next page whether or not the run
had already ended.

### Save a secret

A secret name a command uses with nothing saved (**Decision Give Secret Low Risk**, in light and dark): "Save a secret named
<name>", which command uses it and that nothing is saved under that name yet, then the notice
with a key, "Kept in your Keychain. Commands that name <name> get it while they run.", and under it one secure field under the label "Value", whose content is never read aloud
or shown unless the person reveals it. The footer says "Low-risk commands that name it can use it
right away. Others wait for your approval." with Not now, which sets the page aside until Overcoil next opens and lets the review show
the name as "not saved yet", and Save, which takes Touch ID.

### Scheduled runs access

A client's request for `runs.observe_scheduled` (**Decision Scheduled Runs Access**), with the
client by the [name it goes by](#client-names), Claude Code on the canvas: "Let Claude Code see
scheduled runs?", then "Claude Code can see the runs it started. It’s asking to also see the runs
your schedules start." Below, a box like [Connect](#connect)'s: with a check, "See each scheduled
run and its outcome"; with a cross, "Can’t start, change or stop them", "Can’t read their output"
and "Can’t see secrets", since the grant never reads a scheduled run's output or files
([principals.md](../protocol/principals.md#reading-scheduled-runs)). The footer has Decline, which
declines the request, and Allow, which takes Touch ID and grants exactly that capability to that
client ([decisions.md](../policy/decisions.md#requests)).

### Every run access

A command-line client's request for `runs.observe_all`, access to every run
([principals.md](../protocol/principals.md#capabilities)), which `overcoil client request-access`
asks for (**Decision Every Run Access**): "Let the command line see every run?", then "The command
line can see the runs it started. It’s asking to also see every other run, including the ones you,
your schedules and other tools start." Below, the same box: with a check, "See every run and its
outcome" and "Read their output and the packages Fix with hands an agent"; with a cross, "Doesn’t
change which commands it can run" and "Can’t see secrets". The footer has Decline and Allow, which
takes Touch ID, as [Scheduled runs access](#scheduled-runs-access)'s does. A request for any other
capability granted apart has no page of its own, so it is never shown on one of these, which would
say less than it allows; it waits unanswered until it expires.

### Waiting step

A flow's waiting step (**Decision Waiting Step**): the flow, when it started and how long it has
waited ("Release · started 9:02 · waiting 4 min"), the step's child as the title, and the flow's
steps as a list, each its child's title with its state: done with its routine's summary when it
reported one and its duration otherwise ("1m 12s"), "Failed", the waiting step marked "Waiting",
the steps after it numbered. The footer says what skipping does ("Skipping step 5 runs the
clean-up.", or "Skips step 5." when no clean-up step is left) with "Skip step", the second
choice, and "Run step". Opening raises the step's run, which asks for Touch
ID when its child's run setting is `touch_id`. An offer shows the same way, with its child, its
inputs and why it needs the person, and Dismiss beside Run. One a flow made for an item of a list is
titled with the item, under "Fix issue · Weekly triage offers it", as [its row](#the-menu) names it.

### An offer while its command runs

Artboard: **Offer Already Running Dark**. A command that runs one at a time can't take a second offer
while a run of it is active: the runtime answers `already_running` and
[leaves the offer open](../policy/decisions.md#decisiontake_offer). The page then stays, and its footer
says "<command title> is already running." over "Run both to allow several at once.", each [on a
line of its own](visual-system.md#type), at 12 in `muted`, at most 270 wide. A title too long for the
first line is cut at its end with an ellipsis, so the footer is always two lines. It has two buttons:

- **Later,** the second choice, closes the window. The offer stays in Needs you.
- **Run both** allows the command [several runs at once](#several-runs-at-once) and then takes the
  offer again. It carries the Touch ID mark only while taking an offer asks for Touch ID, which is
  asked first, so a dialog the person cancels changes nothing. A refusal of either decision is said
  as [any other](#refused-decisions); when the second is refused, the command keeps allowing several.

The page shows this footer from the start when the app already reads a queued, starting or running run
of the command and the command doesn't allow several. Once that run ended, or the command allows
several, the page has its ordinary footer again. An offer holding a sensitive input keeps its ordinary
footer.

### Skip clean-up

A flow that a cancellation or a withdrawn requester stopped while one of its clean-up steps is
left (**Decision Skip Clean-up**; [flows.md](../policy/flows.md#clean-up-steps-after-a-stop)).
It waits for nothing, so it is no page of Needs you: it opens only from the flow's row in the
menu's Running, never by itself, and the window shows it alone, titled "Stopping", with no
pager. The line names the flow, when it started and who stopped it and when ("Release · started
9:02 · Codex stopped it 1 min ago"): the client that cancelled it by the
[name it goes by](#client-names), or "you" for the person's cancellation
([Stop](#stopping-a-run)) and a requester the person withdrew. The cancellation's principal is the
app's when `client.list` doesn't list it, since that listing leaves out only the app principal and
principals that never connected ([operations.md](../protocol/operations.md#clientlist)). The title is "<flow> is cleaning up". Below, the flow's top-level steps as a list
like the [waiting step](#waiting-step)'s: done with its routine's summary when it reported one and
its duration otherwise, "Failed", "Stopped" on a grey cross for a step the stop cancelled or kept
from starting, then under the label "Clean-up" its clean-up steps, numbered, the one that runs in
on `raised` with the loader and "Running · 12s", the rest numbered in a ring
([visual-system.md](visual-system.md#a-flows-steps)). The footer says "Skipping stops the
clean-up and ends <flow> now." with "Skip clean-up", the second choice, which sends
`decision.skip_cleanup` with no Touch ID
([decisions.md](../policy/decisions.md#decisionskip_cleanup)), and "Let it clean up", the primary
button and the dismissal, which closes the window and decides nothing. Once the runtime took the
skip, or once no clean-up step is left, the window moves on to the next page waiting, or closes
when nothing waits, and the flow's row opens its result.

### Connect

A connection (**Decision Connect Stream Deck**): the client's icon, "Connect <name>", who asked
and what connecting gives ("Once connected, commands with a Stream Deck button can be put on keys in
the Stream Deck app."), then, for a request the client began itself, a quiet box with its pairing
code on `inset`: "Check that <name> shows this code." at 12 in `muted` and the code right-aligned
in the monospaced face at 20 semibold ("123-456"), so the person approves the request in front of them
([principals.md](../protocol/principals.md#enrollment)). A request the app began from a Connect
press has no box, since nothing else shows its code. Then a box listing what it can do, each with a check, and what it can't, each with a cross,
from its kind's [capabilities](#capabilities). What connecting gives reads, for an agent host,
"Once connected, it can write commands and ask to run them.", and
for Raycast "Once connected and its folder added in Raycast, commands with a Raycast button
appear there.", since Raycast shows them only from the folder the person adds
([raycast.md](../export/raycast.md#where-raycast-finds-the-shims)); the checks are
the capability sentences of what it is granted, and the crosses "Can’t approve anything: high-risk commands wait for you" and "Can’t see secrets". Stream Deck's page has words of its own for the set
its kind is proposed, as **Decision Connect Stream Deck Low Risk** draws them, in light and dark: for the plugin's own request,
what asked and what connecting gives, "The Overcoil plugin asked to connect a moment ago. Once
connected, commands with a Stream Deck button can be put on keys in the Stream Deck app." (a request
the app began says only what connecting gives); the checks "List and run the commands that have a
Stream Deck button", "Show each run on its key: running, done or failed" and "Record which commands
its keys name"; and the crosses "Can’t approve, change or schedule
commands" and "Can’t see secrets, or runs it didn’t start". Any other set a `stream_deck` request
names reads in the capability sentences. The footer says "Disconnect it any time in
Connections." with Decline and Connect, which takes Touch ID. Raycast connects the same way, from setup, the [Connections window](#the-connections-window) or its own request, and an agent host from its own request only: its Connect in setup or the Connections window is its one press and has no page ([step 2](#step-2-of-4-connect-your-tools)).
An agent's own request (kind `mcp`), as **Decision Connect Agent Low Risk** draws it in light and
dark, sets the box's rows 8 apart, where every other page's are 12, so the whole page shows without
scrolling, and adds, under the box, the row of setup's [connect
step](#step-2-of-4-connect-your-tools), "Let agents run low-risk commands", with a switch of its
own and a sentence that names the client on the page: "Lets <Client> run your low-risk commands
without asking you, including ones that use your saved secrets or protected folders. They run
outside its own sandbox." The switch starts on, whatever setup's was, shows only when the request asks to run commands, which
the grant requires, and speaks for the client on the page alone:
its Connect reads the switch, and while it is on the one Touch ID, always asked for then, grants
that client `runs.without_approval` with the connection. Turned off, the client connects without the grant, and
the person can allow it later in the [Connections window](#the-connections-window)
([approval.md](../policy/approval.md#agents-the-person-allows)).

### Other pages

Recovering from a tampered policy store, approving unchanged commands together after it, and a
client's request to change or delete a profile an approved command uses, to delete or protect an
artifact, to reset a command's routine state, to add a command folder or to keep less run history
([decisions.md](../policy/decisions.md#requests)) are pages of the same window with the same parts.
A request's page names who asked, "<Client> asked · <when>", and what the decision changes: a
profile's paths and variables as the request holds them and the approved commands that name it,
an artifact by its run and name, a command whose state is emptied. Its button takes Touch ID when
the decision does, which a profile's, a folder's and retention's always do. A request that
expires, 7 days after it is made, leaves the window and decides nothing. A profile no approved
command uses has no page: the agent changes it itself, and the review page of a command that names
it shows it, so that command's one tap covers it. Decline answers the agent, with an optional note.

- **A folder** (`register_root`, **Decision Folder Request Low Risk**, in light and dark): "Add
  <path> as a command folder?", the line "Overcoil reads command files from it. Low-risk commands in
  it run without asking you, and high-risk ones wait for your approval.", the
  rows "Folder", the path in the monospaced face with "Overcoil creates it" beside it as a neutral
  badge when the request asks to create it, and "Name", the root's name. The footer says "Adds this folder only."
  with Decline and "Add folder", which takes
  Touch ID. It registers the folder as setup's folder step does, writing neither the example nor
  the settings file.
- **Retention** (`retention`): "Keep less run history?", or "Keep less run history for <command>?"
  for one command's limits, the line "Overcoil removes what the new limits no longer cover as soon
  as you allow it.", and, in a panel headed "New limits", one row for each limit the request sets: "Runs kept" ("the last 50
  runs"), "Kept for" ("30 days"), "Output per run" and "Space for files" as sizes, "Files kept
  for" and, for one command, "Details only", "Keeps only when each run happened and how it ended".
  Durations read in days, or in hours under a day. The footer says "Removed history can’t be
  brought back." with Decline and "Keep less", which takes Touch ID. A request can only reduce
  what is kept ([decisions.md](../policy/decisions.md#decisionretention)).

- **Safety settings** (`settings.pending`), artboards **Decision Settings Change Light** and
  **Decision Settings Change Dark**: the safety values one read of the settings file asks for
  that wait for the person ([decisions.md](../policy/decisions.md#safety-values-the-settings-file-asks-for)).
  The heading, 8 apart: "Your settings file asked · <when>", the read's time, at 12 in the muted
  ink; "Change a safety setting?", or "Change <N> safety settings?", at 22 semibold with -0.5
  tracking; and "Your settings file asks for these values. What is in force stays until you
  allow them." at 13 in the muted ink on a 1.6 line. Then a panel on the surface fill with the
  edge border at the large radius, headed "Changes" at 13 semibold, 20 across and 12 down over
  an edge rule, with one row per change in the page's order, 20 across and 16 down, 6 apart
  within, and an edge rule between rows:
  - the top line: the scope at 12 in the muted ink ("Everywhere", "For <command>" by the
    command's title, "For the folder <name>", "For <client>" or "For the schedule <ID>"), and
    at its end the badge at 11 medium, 8 across and 2 down at the small radius: "Looser" in the
    warning ink on the warning fill, or "Stricter" in the muted ink on the raised fill;
  - the key in the monospaced face at 13 in the ink;
  - "From <in force> to <asked>" at 13 in the body ink, the values as the file writes them, a
    list as its items joined by commas or "none" when empty, and "none" for a folder not yet
    added, whose `path` has no value in force;
  - what the key does, the catalogue's `comment.what`, at 12 in the muted ink on a 1.5 line;
  - for a looser value of an `approval` or `presence` key "Reaches commands not yet written
    too", or for a stricter value of a key marked `tighten_needs_presence` "Removes what can’t
    be brought back", at 12 medium in the warning ink.

  The footer, on the surface fill under an edge rule, 24 across and 16 down, says "Nothing
  changes until you allow it. One Touch ID covers every change on this page." at 12 in the muted
  ink, at most 240 wide, with Decline and "Change settings", or "Change setting" for one, which
  carries the Touch ID mark. Decline declines every change on the page, asks for no note and
  leaves the file as it is; a declined line isn't asked about again until it changes.

### Saving secrets

A client's request to import secrets from a file (`secret_import`) and the command line's request
to save a value typed into it (`secret_add`) are pages of the same window
([decisions.md](../policy/decisions.md#decisionsecret_import),
[decisions.md](../policy/decisions.md#decisionsecret_add)). Each names who asked, "<Client> asked ·
<when>", with the command-line tool named "Terminal", and an instant under a minute past reading
"just now". Under the title and its line, one panel holds "From", where the values come from,
then a header row on `inset`, 11 medium in `muted`, and one row per secret, a rule between rows:
the name it is saved under in the monospaced face at 12 in `ink`, then its key in the monospaced
face in `muted`, each column half the row, and under the key a note at 12. No value is ever shown.

- **An import** (**Decision Secret Import Low Risk**, in light and dark): "Save <n> secrets from
  <file name>?", or "Save 1 secret from <file name>?" for one entry, and the line "Overcoil copies
  each value into your Keychain and doesn’t show them to <Client>. Low-risk commands can use them
  without asking you.", or for one entry "Overcoil copies the value into your Keychain and doesn’t
  show it to <Client>. Low-risk commands can use it without asking you." "From" holds the file's path in the monospaced face, under
  the home folder as "~"; the header reads "Saved as" and "Copied from"; an entry that saves the
  whole file reads "whole file" in place of its key, in the text face. A name the person already
  saved reads "Replaces the saved value" under its key, in `warn`. The footer says "Values
  are never shown. Replace or delete each one in Secrets.", or for one entry "The value is never
  shown. Replace or delete it in Secrets.", with Decline and "Save secrets", or "Save secret",
  which takes Touch ID.
- **A typed value** (**Decision Secret Typed Low Risk**, in light and dark): "Save 1 secret from
  the command line?", the line "Overcoil saves the value into your Keychain. Nothing else keeps it.
  Low-risk commands can use it without asking you.", and a panel of two rows, "From" reading "Entered on the command
  line" in the text face and "Saved as" with the one name in the monospaced face, with "Replaces
  the saved value" under it when it is saved already. The footer says "The value is never shown. Replace or delete it in Secrets." with
  Decline and "Save secret", which takes Touch ID. A second request for the same name while one
  waits holds its newer value, so the page saves what was typed last.
- **An import that saved some entries** (**Decision Secret Import Partly Saved**): after the
  touch, when the runtime reports entries it couldn't save, the page stays: "Saved <saved> of
  <total> secrets from <file name>", the line "<Count> couldn’t be saved. Fix the file and ask
  again to add it; the other two are ready for your commands." with "it" or "them" and "the other
  one is" or "the other <count> are" as the counts read, counts up to ten in words, the same panel
  with each row led by a check in `ok` for an entry saved or a cross in `danger` for one not saved,
  which reads "Not saved: <why>" under its key in `danger`, the import's footer, and Done alone,
  the primary button, which closes the page and decides nothing more. An import
  that saved every entry leaves no page, and one that saved none is refused and waits, as any
  refused decision does.

| Why an entry wasn't saved | Words after "Not saved: " |
|---|---|
| `file_missing` | "the file isn’t there" |
| `file_unreadable` | "Overcoil can’t read the file" |
| `file_too_large` | "the file is larger than 1 MB" |
| `format_unparseable` | "the file’s format can’t be read" |
| `key_not_found` | "the key isn’t in the file" |
| `value_not_scalar` | "the key holds a list or a group, not a value" |
| `value_empty` | "the value is empty" |
| `value_not_text` | "the value isn’t text" |
| `value_too_large` | "the value is longer than 16 KB" |

The canvas holds no artboard for the recovery, the re-approval, a profile, an artifact or a state
reset; they draw with the same heading, panels and footer, and keep the facts and refusals their
contracts give ([chain.md](../policy/chain.md#recovery),
[decisions.md](../policy/decisions.md)), and each decision's button takes Touch ID where its
contract says.

### Refused decisions

A decision the runtime refuses leaves its page waiting, with its choices offered again and the
refusal's sentence in place of the footer's own, at 12 in `danger`, at most 240 wide
(**Decision Refused · Touch ID Missing**, **Decision Refused · Touch ID Expired**, **Decision
Refused · Touch ID Used**, **Decision Refused · Touch ID Unknown** and **Decision Refused ·
Changed Meanwhile**, each over the Run with Touch ID page). A `presence_required` refusal says what
happened to the person's Touch ID by its `reason` ([presence.md](../policy/presence.md#the-assertion)),
on every decision that takes Touch ID, here and in the windows and setup:

| `reason` | Sentence |
|---|---|
| `missing` | "Your Touch ID didn’t reach Overcoil. Try again." |
| `expired` | "Your Touch ID came too late to count. Try again." |
| `used` | "That Touch ID was already used for an answer. Try again." |
| `unknown_challenge` | "Overcoil restarted while you answered. Try again." |
| `decision_mismatch` | "This changed after you looked. Check it again, then answer." |

Any other refusal, and a reason not in the table, shows the runtime's own sentence. Pressing the
decision's button again asks for Touch ID with a new challenge. A failed Touch ID dialog's sentence
([visual-system.md](visual-system.md#the-touch-id-area)) takes the same place and treatment.

A decision never waits for longer than could still end it. One whose Touch ID dialog could no
longer be open, or whose secret's value never came after Touch ID, stops waiting, sends nothing
and says "Overcoil stopped waiting for this answer, so nothing was sent. Try again." A secret's
save that Touch ID answered but whose field gave no value says "Overcoil didn’t get a value, so
nothing was saved. Type it, then save again." After the app recovers from an internal fault, a
decision that was under way says "Something went wrong in Overcoil while this was under way. Check
whether it took effect, then try again." Each takes the same place and treatment, here and in the
windows and setup, and pressing the button again asks for Touch ID with a new challenge.

## The Secrets window

Artboards: **Secrets Window**, **Secrets Replace** and **Secrets Delete**, and, in light and dark,
**Secrets Window Low Risk**, which decides the summary's words. "Secrets" in the menu
opens it, titled "Secrets".

"Kept in your Keychain. Low-risk commands can use one by its name without asking you. Values are
never shown." Under it the notice: "Saving, replacing and deleting a secret ask for Touch ID.", which the window
leaves out while `presence.secrets` is off, when its Saves and Delete carry no Touch ID mark
([Where Touch ID is asked](#where-touch-id-is-asked)). Then the list:
the add row at its top in every state of the window, then one row per saved secret, by name: its
name in the monospaced face, the commands whose files name it ("Used by …", or "Not used by any
command"), and when it was saved in the Date form ("Used by Weekly metrics report · saved Nov
24"), with Replace and Delete as icon buttons at its end ([visual-system.md](visual-system.md#buttons)):
a pencil named "Replace value" and Wonder's delete in `danger` named "Delete", each name its tooltip and what
a screen reader says. While none is saved, "No secrets saved yet." follows the list. The
footer has Done, which closes the window and takes Escape, on the right.

- **The add row** sits above the saved rows, on `inset` with a rule under it: a name field with
  the placeholder "secret_name" in the monospaced face, the secure field "Secret value" and Save,
  and under them the hint "A name of lowercase letters, digits and underscores, as a command file
  names it." Save takes Touch ID and saves the value under the name with `decision.secret_set`
  ([decisions.md](../policy/decisions.md#decisionsecret_set)), whether or not a command's file
  names it yet; a command that names it later uses it as
  [approval.md](../policy/approval.md#saved-secrets) says. Once the value
  is saved, both fields empty and the row stays. Save stays off until both fields hold something
  and the name is one a command file can name: the name is checked as the person types it against
  the `secret` member of `secret_reference` ([frontmatter.schema.json](../format/frontmatter.schema.json)),
  and the hint says why it isn't one, in `danger`: "A name starts with a lowercase letter.", "A
  name holds only lowercase letters, digits and underscores." or "A name is at most 64 characters
  long." A name a secret is saved under already keeps Save on, and the hint says, in `warn`, "A
  secret is saved under this name already. Save replaces its value.": Save then replaces that
  value, as Replace does. The row never closes, and nothing but its own Save or closing the window
  empties it.
- **Replace** opens the [Save a secret](#save-a-secret) field for that name, under its row, with
  Save and Cancel.
- **Delete** asks once, under the list, "Delete slack_token?", "The commands that use it stop
  until you save it again.", with Cancel and Delete, and then takes Touch ID.

Replace's field and Delete's question each close the other; the add row stays beside either. The
Touch ID mark sits on the buttons that ask, the add row's and the field's Save and the question's
Delete; Replace and Delete only open them and carry none. No value is ever shown, copied or read
aloud.

## The Schedules window

Artboards: **Schedules Window** and **Schedules Edit**. "Schedules" in the menu opens it, titled
"Schedules".

"Every schedule in your commands. Pausing one stops it until you resume it." Then a notice on
`inset`, led by the clock (Wonder's recent): "Saving a changed timing asks for Touch ID. Pausing and
resuming don’t." Then one row per schedule `schedule.list` reports, in its order, except a
schedule whose command's file is gone from a folder Overcoil can read, as the
[Commands window](#the-commands-window) decides it, which has no row until the file comes back:
its command's title at 13 medium, and under it one line at 12 in `muted`, the schedule's [timing](#timings), " · "
and its state:

| State ([states.json](../scheduling/states.json)) | The line ends with | The row's buttons |
|---|---|---|
| `enabled` | "next" and its next due instant in the Day and time form ("next tomorrow at 9:00"), or nothing when it has none | **Edit timing**, then **Pause** |
| `paused` | "Paused", in `warn` | **Edit timing**, then **Resume**, each off while its command has no approval in force |
| `needs_review` | "Waiting for your approval", in the attention treatment | **Review**, while its command's version waits in the decision window: it opens that version's page, as its Needs you row does, and decides nothing |

Edit timing, Pause and Resume are icon buttons ([visual-system.md](visual-system.md#buttons)), a
pencil, the pause glyph and the play glyph, 6 apart, each named in full as its tooltip and what a
screen reader says, none asking for Touch ID under the defaults; Review is a small button on the
action fill.

"None of your commands has a schedule." shows in place of the list while there is none. The footer
has **Pause all**, led by the pause glyph, on the left, and Done, which closes the window, on the
right. While no schedule is on and some are paused it reads **Resume all**, led by the play glyph;
while none is on or paused it is off. Pause all and Resume all, and what the footer reads, take
only the schedules the window shows.

Pause and Pause all pause with `decision.schedule` and no Touch ID under the defaults: pausing
narrows reach. When a
schedule they pause has started a flow that is running, they ask once whether those flows stop or
finish: the [stop question](#the-stop-question). Resume and Resume all resume with
`decision.schedule` and the `admission_generation` of the approval in force, with no Touch ID:
resuming restores only what that version's tap approved
([schedules.md](../scheduling/schedules.md#pausing-resuming-and-removing)). A refusal shows on the
footer's left, as the other windows' do.

Artboard: **Schedules Pause Asks Touch ID Light**. While `presence.also_ask_for` lists
`pause_schedules` ([Where Touch ID is asked](#where-touch-id-is-asked)), the notice is led by the
Touch ID fingerprint in place of the clock and reads "Saving a changed timing and pausing ask for
Touch ID. Resuming doesn’t."; Pause all is led by the Touch ID mark in place of the pause glyph and
announces that it asks for Touch ID; and each row's Pause stays the pause glyph, announces that it
asks for Touch ID, and asks for it, one Touch ID for each schedule paused, as Pause all's do.
While `presence.approve_version` is off, the notice leaves saving a changed timing out of what asks
and names it among what doesn't ("Pausing asks for Touch ID. Saving a changed timing and resuming
don’t."), the edit panel's Save carries no Touch ID mark, and while neither asks the window shows
no notice.

### Editing a schedule's timing

Artboard: **Schedules Edit**. Edit opens a panel directly under its row, on `inset`, 20 across and
12 down, with its two lines 12 apart and their parts 8 apart; while it is open the row shows neither
Edit nor Pause or Resume. One row is edited at a time: Edit on another row moves the panel there,
and closing the window closes it. The controls start from the schedule's timing
([schedule.schema.json](../scheduling/schedule.schema.json), `timing`).

The first line is "Repeat", at 12 medium in `muted`, then a select 32 high on `surface` inside the
control edge, its value at 12 medium and a chevron after it, offering **Weekly**, **Daily**,
**Interval** and **Once**, the timing kinds `weekly`, `daily`, `interval` and `once`. The controls
after it follow the kind, each 32 high and 8 apart, and wrap onto another line when more times than
fit share it:

| Kind | Controls |
|---|---|
| `weekly` | Seven day chips, 28 square and 4 apart, M T W T F S S from Monday; a chosen day is filled with `action` and its letter in `action-text`, the others on `surface` inside the control edge. Then "at" and a time field 64 wide in the monospaced face ("09:00") |
| `daily` | "at" and the time field |
| `interval` | "every", a number field, and a select of the unit, "minutes" or "hours" |
| `once` | A date field ("YYYY-MM-DD"), "at" and the time field |

A timing that lists several times shows each in its own time field; adding and removing times is
the agent's edit of the file. A kind chosen in place of another keeps the times, and a time field
that had none reads "09:00"; an interval counts from the instant the person chose it, or keeps its
own anchor; and the timing keeps its zone, or for an interval made into a kind that names one, takes
the Mac's.

The second line is the hint, "Saving writes it into the command file and approves it.", at 12 in
`muted`, taking the room left, then **Cancel**, a small button, and **Save**, a small button on
`action` led by the Touch ID mark. Save is off while the controls make no timing the schema allows
(no day, a time that isn't one, an interval of a minute or less or past 366 days, a date its month
doesn't have) and while they make the schedule's own timing, the same days and times in any order.
Cancel closes the panel and changes nothing; Edit again starts from the schedule's timing.

Save sends [`decision.set_schedule_timing`](../policy/decisions.md#decisionset_schedule_timing)
with the timing, the full-file revision the window read when Edit opened the panel, and Touch ID,
through the same dialog as the window's other decisions. Its `reacknowledge` names the flows the
new version carries, read from `command.dependents`: each approved flow whose pin of the command
holds, then each approved flow whose pin of one of those holds, every flow after the flows it pins,
so the one Touch ID re-acknowledges them all. A saved timing closes the panel, and the row reads
the new timing.

A refusal shows as a line between the two, at 12 in the attention ink, and the panel stays as the
person left it:

| Refusal | The line |
|---|---|
| `schedule_refused` with `file_changed` | "This command changed since you approved it. Approve its new version in Needs you, then change the timing.", with **Review**, a small button that opens the decision window at the command's page |
| `schedule_refused` with `approval_differs` | "This command’s approval isn’t the one its run setting asks for, so only approving a new version can change it. Ask your agent to change the timing, then approve it in Needs you." |
| `examples_failing` | "This command’s saved examples fail, so the new timing wasn’t saved. Approve a version in Needs you to decide it." |
| `revision_conflict` | "The command file changed while you edited it. Check the timing and save again.", and the next Save goes against the file the window read again |
| `schedule_refused` with `generation_not_current` | "This command has no approval in force. Approve it in Needs you first." |
| `schedule_refused` with `policy_not_allow_scoped` | "This command asks for Touch ID each time it runs, so it can’t run on a schedule." |
| `schedule_refused` with `scope_does_not_cover` | "Its approval doesn’t cover the saved inputs of every schedule in its file." |
| `schedule_refused` with `state_mismatch` or `revision_stale` | "The schedule changed while you edited it. Check the timing and save again." |
| `schedule_refused` with `flow_waits_for_person` or `flow_not_unattended` | "This flow needs you while it runs, so it can’t run on a schedule." |
| `reacknowledgment_refused` | "A flow that uses this command can’t move to the new version: " and the runtime's sentence |
| Any other, such as `invalid_params` | The runtime's sentence |

A cancelled Touch ID dialog sends nothing, and a failed one says so on the same line.

## The Commands window

Artboards: **Commands Window**, **Commands Remove Folder**, **Commands Running**, **Commands Several Runs Dark** and, in light and dark, **Commands Window
Low Risk**, which decides the note's words. "Commands" in the menu opens it,
titled "Commands" ([decision 0027](../decisions/0027-place-what-the-main-window-held.md)).

"Every command in your folders, folder by folder. Disabling or archiving one stops it at once."
Directly under it, above the list, a note: "Turning on Raycast or Deck for an approved command,
enabling, restoring and adding a folder ask for Touch ID." It names, in this order, each of "turning
on Raycast or Deck for an approved command",
"enabling", "restoring", "disabling", "archiving", "adding a folder" and "removing a folder" whose
decision asks for Touch ID under the settings in force, and the window shows no note while none
does ([Where Touch ID is asked](#where-touch-id-is-asked)). Then one list with the columns
"Command", "Raycast" and "Deck", each switch's head its mark and its name centred over its
switches: under the column heads, a header row for each registered folder, in the order
`root.list` lists them, each followed by a row per command in it, then "Archived · N" and a row per archived
command. The footer has "Add folder" on the left and Done, which closes the window, on the right.

A command whose file is gone from a folder Overcoil can read, its catalogue state `missing` and
its review state not `archived` while `root.list` reports its folder `available`, has no row and
counts nowhere: it leaves the window by itself, and when its file comes back it is listed again as
it is. An archived command is `missing` too, and is listed under "Archived · N". A command in a
folder Overcoil can't read keeps its row with its line ("<folder> is offline"), so a folder that is
briefly out of reach doesn't hide its commands; one whose catalogue state is `missing` while its
folder isn't reported `available` reads "File missing". A file that declares no ID has no row
either.

- **A folder's header** reads the folder's name, its path in the monospaced face with "~" for the
  home folder, cut short at its end when it can't fit, and its count, "· 3 commands", "· 1
  command" or "· No commands", with "Show in Finder" and then "Remove" at its end. The path's
  help, shown on hover and announced as its hint, is the folder's full path as `root.list` gives
  it. A folder holding no command still shows its header. The count is the folder's rows: it
  leaves out the archived commands, which are listed apart, and the commands whose file is gone.
  A folder a command names that `root.list` doesn't list has neither a path, Show in Finder nor
  Remove.
- **Show in Finder** opens the folder in Finder, as the app opens the other files it shows. It
  decides nothing, so it takes no Touch ID and stays available while a decision waits for one.
  When the folder is gone from the disk, nothing opens and nothing is said.
- **Remove** opens a question under that folder's header: "Remove the folder Work?", "Overcoil
  stops reading ~/Code/work-commands, and its 2 commands stop and leave this list. The folder and
  its files stay where they are.", or for one command "and its 1 command stops and leaves this
  list", and for none "Overcoil stops reading <path>. The folder and its files stay where they
  are."; with Cancel, which decides nothing, and Remove, which sends `decision.remove_root`
  ([decisions.md](../policy/decisions.md#decisionremove_root)) with no Touch ID, so neither
  the header's Remove nor the question's carries the mark. The folder's commands leave the
  window with it.

- **A command's row** has its title and one line for its state, the first of these that holds:

  | The command | Its line |
  |---|---|
  | Invalid, duplicate or unreachable | Its [state words](#command-states) |
  | Disabled | "Turned off" |
  | `proposed`, `needs_review` or `rejected`, and it needs approval | "Waiting for your approval · version N", in `oc/attention`, with N the admission generation its tap would record, as [Approve changed](#approve-changed)'s footer numbers it |
  | Approved, running as `touch_id`, or it needs no approval and its file's run setting is `touch_id` | "Touch ID on every run" |
  | It needs no approval | "Runs without approval" |
  | Approved, running as `automatic` | "Runs automatically", then " · " and its first schedule's [timing](#timings) when its file has one ("Runs automatically · weekdays at 9:00") |

  A command that needs no approval has no admission to record its run setting, and every run of a
  `touch_id` file still asks for Touch ID ([approval.md](../policy/approval.md#commands-that-need-no-approval)),
  so the window reads that file's setting from its source (`command.source`) while it is open,
  again only for a file that changed, as the decision window reads a waiting version's, and says
  it and puts "Asks for Touch ID" after its Run's name; a source it can't read or parse reads as
  `touch_id`.

- **The switches** show the file's `buttons`: Raycast for `raycast`, Deck for `stream_deck`
  ([approval.md](../policy/approval.md#buttons)). Turning one on for a command whose approval in
  force covers its file takes Touch ID, and that one Touch ID approves the file as the switch
  writes it. For any other command it writes the line with no Touch ID, and a version that needs
  approval waits in the decision window for its one tap. Turning one off takes no Touch ID and keeps the approval;
  the Deck switch turned off leaves every key that names the command, and its record
  ([stream-deck.md](../export/stream-deck.md#key-records)). A switch whose button can't carry the
  command, by its `raycast_refusal` or, once `command.list` reports it, a `key_refusal` other than
  `button` ([stream-deck.md](../export/stream-deck.md#what-a-key-is)), is off and can't be
  turned on, and its help says why. A disabled command's switches work as any other's.
- **The actions** sit at the row's end in a column 144 wide, each switch centred in a column 76
  wide, so the switches stay under their heads and a title and its line fit on one line: Run,
  then [Allow several runs at once](#several-runs-at-once), then Disable, or Enable on a disabled command, then Archive, each a square icon button ([visual-system.md](visual-system.md#buttons)), Wonder's play, copy, minus-circle, circled check
  and archive, whose name is its tooltip and what a
  screen reader says: "Run now", "Allow several runs at once", "Disable", "Enable · asks for Touch ID" ("Enable" while
  `presence.enable_or_restore` is off) and "Archive". Disable
  and Archive take effect at once with no Touch ID; Enable takes Touch ID
  ([decisions.md](../policy/decisions.md#a-commands-lifecycle)). A command whose file says
  `enabled: false` and that no person disabled has no Enable, since only its file turns it on.
  There is no Revoke: Disable stops every run and keeps the approval, and Archive withdraws the
  approval and takes the file out of its folder.
- **Run** requests a run of the command as the app with no input, so each input takes its declared
  default, as a Stream Deck key's press does: an ordinary run request through every gate
  ([gates.md](../policy/gates.md), the caller gate holding for the app principal). A `touch_id`
  command's run waits for the person, and its page opens in the decision window asking for Touch
  ID at once, as its Needs you row opens it ([Run with Touch ID](#run-with-touch-id)). Nothing else
  opens: the run shows [on its row](#a-commands-run-on-its-row) and under Running and then Recent in the menu, a refusal is the window's line
  in `oc/attention`, and the window stays open; only Done closes it. Run is off, at 40 percent,
  with why as its tooltip and its hint, while the command is invalid, duplicate or unreachable,
  turned off or not approved (the row's line), or while its file declares an input with no default
  ("Needs inputs: run it from your agent or Raycast", or "Needs inputs: run it from your agent"
  while the command carries a `raycast_refusal`), which the window reads from `command.show` while
  it is open, again only for a file that changed. A Stream Deck key gives no input
  ([stream-deck.md](../export/stream-deck.md#what-a-key-is)), so the words never name it. A
  `touch_id` command's Run is said with "Asks for Touch ID" after its name.
- **A command's run shows on its row**, as [below](#a-commands-run-on-its-row) says.
- **A version waiting for approval** (`proposed` or `needs_review`, needing approval) has Review,
  a small button on the action fill, and Archive, and no Run, Allow several runs at once or Disable, since nothing runs
  it until it is approved. Review opens the decision window at the command's page, as its Needs
  you row does, and decides nothing.
- **An archived row** has the command's title, "Archived", the day it was archived in the Date
  form and the folder it was archived from ("Archived Nov 2 · from Commands"), and Restore with the
  Touch ID mark, which puts the file back where it was. It has no switches. Its line's help, shown
  on hover and announced as its hint, is that folder's full path while `root.list` lists it.
- **Add folder** opens the folder panel, so it carries no Touch ID mark, and the folder chosen is
  registered with Touch ID, named after its last component, as
  [setup](#step-1-of-4-the-command-folder) registers one (`decision.register_root`). Each command in
  it that needs approval still asks for it.
- **Every decision is the person's,** sent on the approval channel; Run is a run request, which
  decides nothing. A switch and Archive name the full-file revision the window shows, so a file
  changed since conflicts and the row shows it as it is now.

### A command's run on its row

Artboard: **Commands Running**. A command's row shows its runs whoever started them, the runs the
menu lists: a flow's step is its flow's.

- **The press.** From the moment Run is pressed until the runtime answers, its button shows the
  loader in place of play and takes no second press. A refusal brings play back beside the window's
  line.
- **Under way.** While a run of the command is queued, starting or running, a line about it stands
  in place of the row's own: the loader, then "Waiting to start" until it runs, "Running · 12s"
  with its time so far, "Running · step 1 of 4 · 48s" for a flow, its place among its top-level
  steps, or "Stopping · 48s" once a stop reached it. Of several the row shows the newest. A run
  that waits for the person shows once it is confirmed.
- **Stop** stands in Run's place, an icon button with the square and the tooltip "Stop", and asks
  [whether to stop that run](#stopping-a-run) under the row. It stops a run that waits for a free
  place too, which then never starts. While the run is stopping it stays, off, its tooltip
  "Stopping". A version waiting for approval has no Run, so its row keeps Review and has no Stop:
  the menu stops its run.
- **The end.** A run that ends while the window is open says how for 6 seconds, in the
  [row word](#run-outcomes) for its state: "Finished · took 7s" with a check, "Failed", "Timed out",
  "Interrupted" or, for a queued run the gates refused, "Didn't start" with a red cross, or
  "Cancelled" with a grey one. Pressing the line opens the run's [result](#run-result). Then the
  row's own line returns. A run that ended before the window opened, and one that never got under
  way, says nothing.

The row's own line keeps its room under the run's, so nothing in the row moves and its height never
changes; each change crossfades.

### Several runs at once

Artboard: **Commands Several Runs Dark**. A command runs one at a time until the person allows it
several, with the button between Run and Disable on every row that has Run. Off, it is named "Allow
several runs at once"; on, it is filled and named "Run one at a time". A press sends
[`decision.command_settings`](../policy/decisions.md#decisioncommand_settings) at once, with no
Touch ID and no question, whatever the settings file asks of presence. It works on a disabled
command too, and what is running goes on.

While it is on, a row with Run differs in these ways:

- **The row's own line** is the ordinary one: at rest only the filled button and its tooltip say the
  setting, so a row is as high with it on as off.
- **Run stays Run** while runs of the command are under way, and starts another. The row has no
  Stop: each run has its own row in the menu, with [Stop](#stopping-a-run). Turning the setting on
  drops a stop question the row asks.
- **Under way,** the line says how the one that runs does, "Running · 12s · several at once", without a
  flow's step, which the menu says, or "Stopping" in place of "Running", or how many run, "2 running · several at once". One that
  waits for a free place isn't counted; while none runs yet the line says "Waiting to start · several
  at once". A run's time stays when both don't fit: from 10 minutes on, or from 1 minute for
  "Stopping", the line leaves out "several at once" ("Running · 21h 49m").
- **The press** shows the loader in Run's place until the runtime answers, as on any row.
- **The end** of each run, whoever started it, says how for 6 seconds in place of the line about the
  runs still under way, with the words, the mark and the press of any row and without "several at
  once", so the person who started a run beside a longer one sees how it went. The newest end shows.
  It gives way at once to a run asked for after it.

## The Connections window

Artboards: **Connections Window**, **Connections Window Agent Grants**, **Connections Window Not
Connected**, **Connections Agent Connect Light** and **Connections Agent Connect Dark**. "Connections" in the menu opens it, titled "Connections", and so
does the command-line tool's `client manage`, whose `app.open` view `clients` it is
([decision 0027](../decisions/0027-place-what-the-main-window-held.md)).

"The tools that can reach Overcoil, and what each can do." Then a row for each tool setup's
[connect step](#step-2-of-4-connect-your-tools) lists, Claude Code, Codex, Raycast and Stream
Deck, in that order, connected or not, Stream Deck's only while it is connected or the Stream Deck
app is on the Mac, as that step decides it; then a row per other connected client. A connected
client is an enrolled principal `client.list` reports; a pending or revoked one has no row of its
own, and a pending one waits in the decision window. The notice sits under the summary, above the
rows: "Connecting and allowing ask for Touch ID. Disconnecting and withdrawing don’t." It names,
in the order "connecting", "allowing", "disconnecting" and "withdrawing", first those that ask for
Touch ID under the settings in force, then, as "<actions> don’t." ("… doesn’t." for one), the
rest; allowing always asks, and so does connecting while the agents' switch below is on
([Where Touch ID is asked](#where-touch-id-is-asked)). Done closes
the window. Opening the window reads which agent hosts and whether the Stream Deck app are on the
Mac, and what Stream Deck holds, as the connect step does.

- **A tool not connected**, as **Connections Window Not Connected** draws it, has its name, a
  "Not connected" pill in the muted ink on `inset`, shaped as "Connected" is, a line for what
  connecting it gives, and, where Disconnect sits on a connected row, its connect step card's one
  action with that card's words: "Connect" with the Touch ID mark, or "Install" for an agent host
  that isn't on the Mac. The line is "Puts commands with a Raycast button in Raycast" for Raycast,
  "Puts commands with a Stream Deck button on its keys" for Stream Deck and "Runs commands and
  reads its own runs" for an agent host. Each press is the card's own, and while it runs or after
  it fails the pill takes the card's status and the card's note sits under the line, as for a
  request begun elsewhere. Once connected, the tool's row is a
  connected one, in the same place.
- **The switch under an agent host not connected**, as **Connections Agent Connect Light** and
  **Connections Agent Connect Dark** draw it, is a line inside the host's row, under its line, on
  `inset` inside the edge at radius 6: "Let Codex run low-risk commands" at 12 medium in `ink`,
  "Lets Codex run your low-risk commands without asking you, including ones that use your saved
  secrets or protected folders. They run outside its own sandbox." at 12 in `muted`, with the host's
  own [name](#client-names) in Codex's place, and the switch at its end, on until the person turns it
  off. The host's press reads its own switch, and while it is on the press's one Touch ID, always
  asked for then, grants that host alone `runs.without_approval` with the connection
  ([approval.md](../policy/approval.md#agents-the-person-allows)). Turned off, the press grants
  nothing, and the connected row reads "Runs only commands you approved" with Allow, below. Raycast
  and Stream Deck have no such line.
- **A connected row** has the client's [name it goes by](#client-names), a "Connected" pill, and a line for
  what it can do, by its kind: "Runs commands with a Raycast button" for `raycast`, "Runs commands
  with a Stream Deck button" for `stream_deck`, since each reaches only the commands on its button
  ([principals.md](../protocol/principals.md#capabilities)), and "Runs commands and reads its own
  runs" for an agent host and every other kind.
- **Raycast's folder** is a box across the row's width under Raycast's connected row, 10 below
  its line, as **Connections Window** draws it: setup's
  [Raycast's folder](#step-2-of-4-connect-your-tools), with the same parts and words.
- **A capability granted apart** is a line of its own under the row, "Sees scheduled runs" for
  `runs.observe_scheduled`, with **Withdraw**, which withdraws that grant
  (`decision.withdraw_capability`) at once with no Touch ID
  ([decisions.md](../policy/decisions.md#decisionwithdraw_capability)).
- **An agent host's runs without approval** are a line of their own under every `mcp` row, after
  the scheduled-runs line when it has one, as **Connections Window Agent Grants** draws them:
  "Runs commands without approval" with **Withdraw**, which withdraws `runs.without_approval` at
  once with no Touch ID, while the grant is in force, and "Runs only commands you approved" with
  **Allow**, with the Touch ID mark, which grants it (`decision.grant_capability`) with Touch ID
  and no page ([approval.md](../policy/approval.md#agents-the-person-allows)). Every other kind
  reads no such grant and has no such line.
- **A command-line client's access to every run** is "Sees every run" under its row while it holds
  `runs.observe_all`, with **Withdraw**, which withdraws it at once with no Touch ID; the client
  asks for it again with `overcoil client request-access`
  ([principals.md](../protocol/principals.md#capabilities)).
- **Disconnect** is an icon button at the top end of every connected row, Wonder's unlink named
  "Disconnect" as its tooltip and what a screen reader says; the lines under the row keep their
  width and their text buttons. It disconnects the client (`decision.revoke_client`) at once with no
  Touch ID ([decisions.md](../policy/decisions.md#decisionrevoke_client)). When it has started
  flows that are running, it asks once whether they stop or finish: the
  [stop question](#the-stop-question).
- **The Stream Deck plugin** is a line of its own under the Stream Deck row while Stream Deck holds
  no Overcoil plugin or another version than the bundle's, as the app reads them
  ([stream-deck.md](../export/stream-deck.md#the-plugin)): "The plugin isn’t installed in Stream
  Deck" with **Install plugin**, or "The plugin in Stream Deck is out of date" with **Update
  plugin**. Either opens the bundle's installer with the Stream Deck app, with no Touch ID. Opening
  the window reads what Stream Deck holds again.
- **Connecting and granting.** A tool's Connect is setup's: an agent host's connects in its one
  press with Touch ID, and Raycast's and Stream Deck's open the decision window at their
  [Connect](#connect) page. The one grant the window makes itself is Allow, above, with Touch ID. A
  client's own request to connect is a Connect page and its request for a grant a [request's
  page](#scheduled-runs-access), each with Touch ID.

## Notifications

Artboards: **Notification Run Finished**, **Notification Run Failed**, **Notification Needs You**.

The runtime helper posts every notification (decision 0009), only while the person authorized it,
and as the settings file says ([settings-file.md](../storage/settings-file.md#what-a-key-means)):

| Notification | Posted when | Says |
|---|---|---|
| Run finished | `when_a_run_finishes` is `all` and a run reaches an end | The command, or for a run made for [one item](#a-run-made-for-one-item) the item's label as the title and then the command, and its [row word](#run-outcomes), with the task word beside it when the run has a task outcome, and below them the routine's summary when it reported one, on one line and cut short past 200 characters with an ellipsis (a run that doesn't end well posts Run failed, without it) |
| Run failed | `when_a_run_finishes` is `all` or `failures` and a run doesn't end well | The command and how its run ended |
| Needs you | `when_something_needs_you` is true and one of these joins the decision window: a run waiting for its confirmation, a flow's waiting step or offer, a new or changed command waiting for approval, a client's request, a client asking to connect, or a schedule an occurrence found blocked for review; one notification per page | What waits: the command, the flow, or for an approval the command and whether it is new or changed ([state words](#command-states)); for a request or a connection nothing a client claims, which its page shows |

Integrity lockdown and missing Full Disk Access are posted whatever the file says. A notification
never carries a run's inputs or output, except the label of the one item a run was made for, which
names it in its finish and findings notifications and in the one asking for its confirmation
("“Invoice emails arrive too late” · Resolve one issue is waiting for your confirmation in
Overcoil."). A flow posts one notification for its own run, never one
per step, and a run never posts twice for one end. A notification carries no instruction
of its own, such as "Click to…". Its click opens `overcoil://item/<item>`: a notification about one
run, finished, failed or with findings, opens `overcoil://item/<run ID>` of that run, its
[result](#run-result), even when a later run of its command ended since, though each still replaces
the last one delivered for its command; anything waiting opens the decision window at its own
page, a command waiting for approval its command's, a client's request its request's and a client
asking to connect its Connect page, a waiting run's with its Touch ID dialog up ([Run with Touch
ID](#run-with-touch-id)), and a flow's item at the page of what that flow left first, its
waiting step or its offer. Integrity lockdown opens the recovery page, and missing Full Disk Access opens
System Settings at Full Disk Access with the drag-in panel, as setup's Open System Settings does. A
link only selects what to show; it never confirms, approves, runs or grants anything. A waiting run's
link raises the Touch ID dialog as Run does, and only the person's touch confirms the run.

### Links

Two links open a surface without naming an item, for a launcher such as Raycast
([decision 0043](../decisions/0043-open-the-menu-by-a-shortcut-and-by-link.md)).
`overcoil://menu` opens [the menu](#the-menu), as clicking the icon does, and leaves it open while
it shows; with `menu_bar.show` false it opens nothing. `overcoil://needs-you` opens [the decision
window](#the-decision-window) at the first page waiting, as that page's Needs you row does, a
waiting run's with its Touch ID dialog up, and with nothing waiting it opens nothing. When the app
isn't running, a link starts it, and it then opens what the link names. Like an item's link, each
only selects what to show; any other link opens nothing.

A notification about something that waits for the person leaves Notification Center once it stops
waiting, wherever that happened: a waiting run once it is confirmed, declined, cancelled, expired or
ended by a restart; a flow's once nothing of it waits or is offered; a command's once its version is
approved, declined, archived or no longer needs approval; a client's request once it is answered,
declined or expires; a client asking to connect once it is let in, rejected or its request expires;
a blocked schedule once its version is approved or a later occurrence runs; integrity lockdown once recovered; missing Full Disk
Access once granted; and the schedules or Raycast commands a move couldn't write once their files
list them. So a stale one is never there to click. A finished, failed or findings notification
reports what happened and stays until the person dismisses it or the next one for its command
replaces it.

A scheduled run that doesn't end well also opens its command's failures item, which
`attention_items` counts ([operations.md](../protocol/operations.md#runtimestatus)); its
notification ("Fetch Slack feedback failed") posts only when the item opens, so a command that
keeps failing updates one item. The item stands until a later run of the command succeeds with its
routine reporting its task neither failed nor incomplete, whoever started it: a scheduled run, the
person's own from the app, Raycast or a key, an agent's or a flow's step, though not a
verification's, which only the examples sheet reports. So a command the person fixed and ran by
hand stops counting at once, and its next scheduled failure posts again. A run that fails by hand
opens no item. Opening the failed run's result clears nothing, and the notification stays as any
failed one does.

When macOS's notification service no longer knows the helper, as after that service restarted, the
settings read as never asked although the person allowed them. The runtime then restarts by itself
once nothing runs or waits for the person ([transport.md](../protocol/transport.md#relaunching)),
which takes about 1 to 10 seconds, and every open window stays open. Until it has, and when it
doesn't help, the menu's row about notifications stays, as "macOS refused the request" once the
person asked and macOS refused.

A runtime that starts removes what an earlier one left about anything it doesn't find
waiting once its start has run, and posts once again for what it does, a schedule still blocked for
review included.

## Run result

Artboards: **Result Success**, **Result Message**, **Result Flow**, **Result Flow Running**, **Result Long Step**, **Result Failure**, **Result Running**. A notification, a Recent or Running row or
`app.open` opens a run's result in its own window, titled "Result".

- **The back row,** first in the body, only for a step's result opened from the Steps panel of
  its flow's: a chevron to the left and the flow's title. Pressing it shows the flow's result
  again, from its top. In a flow inside a flow it leads out one level a press. A result opened any
  other way, by Run again included, has none.
- **The head:** the outcome chip with the [row word](#run-outcomes) ("Failed"), then when it
  started, [who started it](#who-started-a-run) and how long it ran: "took 14s" for a run that
  succeeded and "stopped after 31s" for any other ("Fri 9:00 · scheduled · stopped after 31s").
  A run under way, starting or running, has the loader the menu's Running row shows in its chip
  ("Running", or "Stopping" while it [stops](#run-outcomes)) and how long it has run so far, as
  that row says it ("9:00 · manually · 1m 12s"); the window reads it again as the menu does, and
  shows its result once it ends.
- **The title** is the command's, or for a run made for [one item](#a-run-made-for-one-item) the
  item's label, with the command's title then first in the head's line ("Resolve one issue · 12:18 ·
  manually · took 12m"), and below it the routine's summary when it reported one, apart
  from what Overcoil saw.
- **The outcome pair** ([visual-system.md](visual-system.md#the-outcome-pair)) only when what the
  routine reports differs from what Overcoil saw: what Overcoil saw and what the routine reports,
  side by side, never merged. They differ when a run that succeeded reports its task incomplete or
  failed, a run that didn't succeed reports it incomplete or done, or the report can't be read
  ("Report unreadable"). When they agree, done for a run that succeeded and failed for one that
  failed, the outcome chip and the routine's summary say it. With no report the chip alone states
  the process outcome, so the pair never reads "No report". The core keeps the two facts apart
  either way.
- **Output:** in the output treatment, with the exit code or signal, standard error lines in
  `danger`, and a line wider than the panel wrapped inside it. Output of 1 to 12 lines shows every
  line; longer output shows its last 12 lines first, since the newest matter there, over the
  [row](visual-system.md#folded-text) that shows it whole ("Show all 240 lines") and folds it again
  ("Show less"). Its header is "Last lines of output" while lines are left out, and "Output" once
  every line shows, for a run that failed too. A run that succeeded shows it as "Output" with its size
  ("18 lines"): open and whole when it wrote 1 to 12 lines, and folded, opened by a press, when it
  wrote 13 or more. A run that wrote nothing shows no output panel, under way or once it
  succeeded. One that ended any other way keeps the panel when its exit code, its signal or why
  it didn't start is known, since that is the one clue: "Output", with it as the caption, over
  "It printed nothing." in `muted`. No panel shows either for a run whose output is the text of a
  file the window shows in full: every line on standard output, none lost, and the same text, line
  feeds at the end aside. [Copy details](#what-copy-details-carries) carries how it ended. A "Checks"
  panel captioned
  "2 of 2 passed" lists the routine's checks above it when it reported any.
- **Files:** the deliverables and the routine's links, each opened through the operating system
  with its Open. A deliverable in the run's artifact directory that is text shows its
  [whole text](visual-system.md#a-files-text) in the window, under the label the routine gave
  it, or its name when it gave none; every other one is a [card](visual-system.md#file-cards), and so is each [link](visual-system.md#link-buttons).
  - **Read through the runtime,** with `artifact.read`
    ([operations.md](../protocol/operations.md#artifactread)), once the run has ended, never from
    the disk. A file in an output folder isn't an artifact, so it keeps its card.
  - **A long text is [folded](visual-system.md#folded-text).** In a flow's result, whose steps
    follow, a text of up to 8 drawn lines, counted after wrapping, shows whole and a longer one its
    first 6; in a command's own result, up to 20 whole and a longer one its first 16. Its row says
    how many lines the file has ("Show all 41 lines", or "Show the whole line" for one that wraps)
    and then "Show less". Each text keeps its own fold while the window shows the run, going into a
    step and back included, and a result opened anew starts folded. Open always opens the file.
  - **Text** is a whole file of valid UTF-8 that holds more than white space. Its extension
    decides nothing.
  - **At most 65,536 bytes** of files show in one window, taken in the result's order. A file
    that would pass what is left keeps its card, and a later one that fits still shows.
  - **Untrusted and inert.** The text is drawn as the characters the file holds, never as
    Markdown, with no address in it pressable, its line breaks kept and its other control and its
    invisible characters [escaped](#escaped-characters).
  - **Never past redaction.** Overcoil redacts output and not files
    ([run-directories.md](../results/run-directories.md#what-an-artifact-carries)), so no file's
    text shows for a run that was given a value its output is redacted of, a saved secret or a
    sensitive input, or whose record doesn't say which variables it was given. Its files keep
    their cards.
  - A file the runtime refuses to read, such as one whose content is no longer kept, keeps its card.

  An artifact is deleted or kept past its expiry only on a client's request the person answers
  ([Other pages](#other-pages)).
- **A run that didn't start** shows no output: in its place, under the title where a summary
  would be, the runtime's refusal says why ("This version of walk-input hasn't been approved."),
  and Copy details carries it too. Its chip takes the failed tone's cross.
- **A flow's run** has no output panel. Below its title show the [composed summary and
  links](../results/flows.md#the-flows-task-outcome-summary-links-and-outputs) as for a command.
  Show its steps from the moment it opens, and once it ends what they produced:
  - **The files and links of the steps it keeps,** or of the steps its `result` names when it
    keeps none, in step-row order: first the texts, then the cards and links, by the same rules
    and the same bound for the window as a command's. A kept step that is a flow shows what that
    flow shows. A link the flow's own links already hold shows once. An artifact the runtime no
    longer holds has no card, so a step the flow doesn't keep shows only its links and its files
    in an output folder: its artifacts are removed when the flow ends
    ([flows.md](../results/flows.md#artifacts-and-keep)).
  - **Steps,** a panel below them with the flow's top-level steps in step-row order
    ([operations.md](../protocol/operations.md#step-rows)), the ones that haven't begun among them.
    A scope that runs once gives its place to its services and then its inner steps, each a row as
    any step's, so its own name never shows; a step inside it that never began settles as the scope
    did. A step or a scope that runs once for each item is one row, a scope's titled by its first
    service's or inner step's command. Each row has the step's title, how it stands and, once
    it settled, its routine's summary when it reported one. While the flow is under way the panel's
    caption counts the settled steps, skipped and offered ones included, "1 of 4 done"; it goes
    once the flow ended. The rows never change places. Pressing a step whose run exists, one that
    runs included, opens its run's result in the window, under the [back row](#run-result), which
    leads to the flow as it stands by then. The menu's and the Commands window's "Step 1 of 5"
    counts the same rows and names the first whose work is under way, or the one after those that
    settled where none's is.
  - **A running step's latest line** stands under its title until it settles: the last line its run
    wrote to either stream that holds more than blanks, with terminal control sequences removed and
    hidden characters [escaped](#escaped-characters), on one line cut short at its end. It is
    output, redacted before it was stored, and a run whose output can't be read has none, nor has a
    flow's or a row that stands for items. Once it is a minute old its age follows, never cut, "3
    min ago" or "2 hours ago", counted from when the app saw the output come. A line that was
    already there when the app first read the run has no age, since `run.output` doesn't say when
    it was written. The app reads at most the run's last 8 chunks, in one `run.output`, as it reads
    the window again and only when the run's record says it wrote more.
  - **The version that runs** says which steps there are, which command each names, how often a poll checks and which it
    keeps, not a file edited since: `command.graph` while its executable digest is the run's, and
    otherwise the flow block of the run's revision. With neither there, the file as it is now is
    all there is. A step whose artifacts outlived the flow shows them either way.

    | A step not settled | Reads |
    |---|---|
    | Hasn't begun | "Not started" |
    | Has a run under way, a service's included | "Running" and its time so far, "Running · 6s", "Running · 1h 1m" |
    | Runs once for each item | "Running" and how many of them settled, "Running · 3 of 8" |
    | Waits for its turn: a place, a lease, a run ahead of it | "Waiting to start" |
    | Waits for the person, to open it or to confirm its run | "Waiting for you" |
    | Polls, once a check went well and until the next one fails | "Checks every minute", "Checks every 30 seconds", "Checks every 5 minutes", from its `every_seconds`, with the mark of a step that hasn't started and nothing to open |
    | Is between two attempts, the last of which failed | "Trying again" |
    | Is being stopped | "Stopping" |

    A step inside a scope that waits for the scope's services to be ready hasn't begun. A scope or
    a fan-out waits once everything under way inside it waits for something but a poll's next
    check, and is never "Waiting to start" while anything there runs. The time so far counts
    each second as every running time does ([a run's time so far](#a-runs-time-so-far)).

    | A settled step | Reads |
    |---|---|
    | Ran and didn't fail | "Finished" |
    | Failed or was refused | "Failed" |
    | Its run was cancelled | "Stopped" |
    | Made an offer | "Offered to you" |
    | Handed off its run | "Started as a run of its own" |
    | `condition` | "Skipped, nothing to do" |
    | `input_unavailable` | "Skipped, nothing to work on" |
    | `stopped_by_failure` | "Skipped after a failure" |
    | `flow_stopped` | "Didn’t run" |
    | `flow_deadline` | "Skipped, the flow ran out of time" |
    | `flow_interrupted` | "Skipped, the flow was interrupted" |
    | `wait_expired` | "Skipped, the wait for you ended" |
    | `person_skipped` | "Skipped by you" |
    | `unattended` | "Skipped, the flow ran unattended" |
    | `deduplicated` | "Skipped, already handed off" |
    | `service_not_ready` | "Skipped, its service wasn’t ready" |
    | Has no settlement | "Didn’t run" |

  Once the flow ends, name the first failed step in step-row order below the summary too, by its
  command's title as its row does ("“Fix the issue and open a pull request” failed: Exit code 1"),
  with its row's number where another row has the same title ("“Send a message” (step 3) failed").
  The name the flow's file gives a step shows only where its command has no title or name to show.
  Prefer a concrete step or item to its enclosing scope or fan-out. A refused step keeps its place.
  Use the item's one-based number, never its value. Say when the step didn't start and quote
  the refusal or launch error. Otherwise use the recorded timeout, cancellation, interruption
  or unavailable outputs, then the child's reported summary, failed task or process exit.
  If only the row survives, keep the name and what its state establishes. Never infer a cause
  from missing evidence.
- **Run again**, an ordinary run request that asks for Touch ID when the command's run setting is
  `touch_id`, with the Touch ID mark then and the circular arrow otherwise, and **Copy details**.
  A run that ended offers it, and the window then follows the run it asked for: a run that
  starts at once shows in the window straight away, under way as above. One that waits for the
  person opens its page in the decision window with the Touch ID dialog up, as its Needs you row
  does ([Run with Touch ID](#run-with-touch-id)), and the window shows it once it is confirmed,
  wherever that happened; declined, expired or cancelled, it never started, and the window keeps
  the run it showed. A refusal is the footer's line, and the window keeps its run.
  When the run ends while the window shows it under way, Run again takes Stop's place and
  ignores presses for its first second, drawn as usual, so a second press meant for Stop starts
  nothing. A window opened on a run that had already ended takes the first press.
  A run that didn't start offers Run again only where asking again could start it: not for
  `not_approved`, except with reason `client_not_allowed`, which the person's own run never
  meets, and not for `command_disabled` or `integrity_lockdown`, which only the person's decision
  lifts.
- **Review**, in Run again's place, for a run refused with `not_approved` while its command's
  version waits for approval: it opens that version's page in Needs you, as its Needs you row
  does, and decides nothing.
- **Stop**, a secondary button with the square before Done, for a run under way that isn't
  stopping: it asks [whether to stop it](#stopping-a-run) in a strip above the footer, and the
  footer then holds Copy details and Done alone.

### What Copy details carries

Everything the window can show, whole, as plain text that reads well in a chat, in the window's own
words. A part with nothing to say is left out, and a blank line parts the others, in this order:

1. The title, and for a run made for [one item](#a-run-made-for-one-item) its label before it on a
   line of its own; then the row word, when the run started, [who started it](#who-started-a-run) and how
   long it took, or has run so far; then "Run" and its ID. The day is in full and the time in the
   Mac's time zone, "Finished · Dec 25, 2026 at 12:54 · manually · took 1m 24s", or in UTC, saying
   so, where the zone isn't known. A run that didn't start adds why.
2. The summary, and for a flow the first failed step and why. The outcome pair, while it shows.
3. "Checks" with how many passed, each "Passed: <name>" or "Failed: <name>".
4. "Steps", each numbered: its title, how it stands, and how long one that ran took, over its
   summary. A flow under way says how each stands so far, a running one over its latest line. A step that failed adds why, its exit
   code or signal when its process is what failed, and the last lines its run wrote, 40 at most. A
   failed fan-out or scope names the ones that failed inside it, 20 at most, an item by its number
   and never by its value.
5. Each text the window shows, whole though it is folded there, under its heading.
6. "Files": the path of each file that has a card.
7. "Output" with how the process ended, over all of it; "It printed nothing." for a failure that
   wrote nothing, and "The same as <heading> above." for output that is a file's text.
8. "Links", each its label and its whole address.

- **Redaction holds as in the window,** step by step: a file whose text the window doesn't show,
  because its run was given a saved secret or a sensitive input among the reasons, is named by its
  path and nothing of it is read. Output is the runtime's, redacted before it was stored.
- **As written,** but for the characters [escaped](#escaped-characters) in output and in files.
- **At most 262,144 bytes.** Only the lines of failed steps' output, of texts and of output are
  cut to it, in that order of what gets the room, never the facts, the summaries, the steps, why
  one failed, an exit code or a link. A text keeps its first lines and output its last, and the
  text says how many are missing: "[12 lines left out]", "[12 earlier lines left out]".
- **Nothing is sent anywhere.** The text goes on the pasteboard. What Fix with hands an agent is
  its own package and prompt ([fix-handoff.md](../policy/fix-handoff.md)), and carries none of it.

### Fix with

Artboards: **Fix With Menu** and, in light and dark, **Result Failure Low Risk**, which decides the
box's words. A failed run, one whose process didn't succeed or whose routine
reported its task incomplete or failed, adds a box saying what is sent ("Your agent gets this run’s
output and the command. If its fix needs approval, it comes back to you for one Touch ID.", or "…
If its fix needs approval, it comes back to you." while approving a version takes no Touch ID) with an optional note, and
the footer's split button ([fix-handoff.md](../policy/fix-handoff.md)):

- **The main part** reads "Fix with" and the default's agent, "Fix with Claude Code", for the
  target the settings file's `agent` names; its help names the target in full with the terminal
  detected when the view is shown ([fix-handoff.md](../policy/fix-handoff.md#the-terminal)), "Opens
  a new iTerm window with Claude Code already working on it". With `ask_each_time`, or no default installed, it
  reads "Fix with" and opens the menu.
- **The arrow** opens the menu: "Starts working right away" over the terminal targets, each named
  with the terminal detected when the menu opens ("Claude Code in iTerm", "Codex in iTerm"), "Opens with the fix ready to send" over the apps ("Claude app",
  "ChatGPT app"), the default marked "Default"; then "Copy fix prompt"; then one "Ask me each time"
  checkbox. Picking a target hands the run to it and makes it the default, writing `agent.use`
  and `agent.open_in`, and the checkbox writes `fix_failed_runs.ask_each_time`, each with
  `settings.set` ([decisions.md](../policy/decisions.md#preferences-the-app-writes)).
- **After the press** the box says what happened in the past tense, "Asked Claude Code in iTerm",
  or, for a desktop target, "Opened in Claude. Review the request and press Send there." It never
  says the command is fixed. A target that falls back to copying says "Copied. Paste it in <app>.",
  <app> the terminal or "Claude" or "Codex", after why: "<target> isn't on this Mac any more.",
  "A path holds a character a terminal or a link can't take.", "The command's folder path is too
  long for <app>'s link." or "<app> didn't open." Warp, which can't be told to run a command, says
  "Copied. Paste it in Warp.", and "Copy fix prompt" says "Copied. Paste it in your agent." The
  prompt names the package file the press had the runtime write; a command whose file Overcoil
  can't find says "Overcoil can't find this command's file, so there's no folder to open the
  agent in." and hands nothing over.
- A run that succeeded shows no Fix with.

## Onboarding

Artboards: **Setup Welcome**, **Setup Command Folder**, **Setup Connect**, **Setup Permissions**,
**Setup Review**, **Setup Ready**, and, each in light and dark, **Setup Welcome Low Risk**, **Setup Command Folder Low Risk**,
**Setup Connect Low Risk Switch**, **Setup Permissions Low Risk** and **Setup Review Low Risk**,
and, for the [folder step's](#step-1-of-4-the-command-folder) box unticked, **Setup Connect Ask
First**, **Setup Permissions Ask First** and **Setup Review Ask First**,
which decide the words on low-risk commands. Setup opens on first launch, before the menu bar icon is the app's only surface.

Each step's window bar reads "Step 1 of 4" over a stepper of four segments, filled up to the
step shown, and its footer has Back and the step's forward button. Closing the window undoes
nothing it set up, and withdraws what Set up began and hasn't set up.

While no folder is registered, setup asks for Touch ID once, at the end
([decision 0049](../decisions/0049-set-up-with-one-touch-id.md)): steps 1 and 2 only record what
the person chooses, step 4 first lists it as [Ready to set up](#step-4-of-4-ready-to-set-up), and
its Set up decides all of it with one Touch ID as `decision.setup`
([decisions.md](../policy/decisions.md#decisionsetup)). Once a folder is registered, by Set up or
anywhere else, setup has no review and its cards connect one at a time, each with its own Touch
ID, as the Connections window's do.

### Welcome

What Overcoil is, how it is used, and Get started. The heading is one line: "Welcome to" before
the [brand's](visual-system.md#the-brand) bare coil and wordmark, which read "Welcome to Overcoil".
Under it, "Overcoil runs the commands your agent writes, right here on your Mac. You stay in
control: high-risk ones never run without your approval, and you see every run." Then four numbered steps: "Do a
task once, yourself or with your agent.", "Ask your agent to save it as a command. Low-risk ones run
right away, and high-risk ones wait for your Touch ID.", "Run it whenever you need it: ask your agent, or press it in Raycast or on a
Stream Deck key." and "Put it on a schedule, and it runs on its own." "Get started" is the
footer's one button, at its end.

### Step 1 of 4: the command folder

"Where should commands live?", "One Markdown file per command. Your agent writes here, and you can
read or edit any file yourself." The folder Overcoil reads commands from, `~/Overcoil` by default or
one the person chooses with "Change", shown by its name and its path from the home folder, with
"· new folder" while nothing is there; then "Add an example command", checked, with "“Print a
message”, so you can try a run at the end." The forward button is "Continue", with no Touch ID: it
records the choices, and Set up registers the folder and writes the example and the settings file
when they are absent ([decisions.md](../policy/decisions.md#decisionsetup),
[settings-file.md](../storage/settings-file.md#where-it-is-and-when-it-is-read)). Once a folder is
registered, the step shows it, with neither control. Below the folder, whether or not it is
registered, a second checkbox row under "Add an example command", drawn as that one is, checked:
"Keep Overcoil up to date", with "Each night it installs the newest signed release, once nothing is
running." While no folder is registered it only records the choice, and Set up writes
`auto_update: false` with `settings.set` when the person turned it off. Once a folder is
registered, left checked it writes nothing, since on is the setting's default in force; turned off,
it writes `auto_update: false` with `settings.set`, which applies at once; turned on again once the
runtime recorded it off, it opens the page a looser safety value waits on, which asks for Touch ID
([updates](#updates)).

**Setup Command Folder Low Risk** adds the step's last checkbox row, drawn as those are, checked: "Run low-risk
commands without asking", with "The default for everyone, even when a command uses your saved
secrets or protected folders. High-risk commands always ask. Whoever writes a command sets its risk,
and Overcoil doesn’t check it." and, 8 below on a line of its own, "Turn it off if other people can edit this folder. They could
add a command that uses your secrets, and Overcoil wouldn’t ask you." The words stay the same
unticked. It is the person's one choice
about the rule, and [eligibility.md](../policy/eligibility.md#the-setting-and-setup) says what each
answer records, and what the box shows once a folder is registered.
Ticked again then, it opens the [page](#other-pages) the looser value waits on, which asks for
Touch ID, and stays unticked until the person allows it there. The step leaves the row out while
`approval.needed_when.always` is true in force, when the choice changes nothing.

### Step 2 of 4: connect your tools

"Connect your tools", and while no folder is registered "Choose what to connect. One Touch ID at
the end connects them all.", or "Choose what to connect. They all connect when you finish." while
Set up asks for no Touch ID; once a folder is registered, "Each one connects in one press with
Touch ID. Overcoil installs what's missing.", or "Each one connects in one press. Overcoil installs
what's missing." while `presence.connect_client` is off ([Where Touch ID is asked](#where-touch-id-is-asked)). A card for Claude Code, Codex, Raycast and Stream Deck, each with where it stands
("Connected", "Not on this Mac", "Not connected") and its one action: "Connect", or "Install" for an
agent host that isn't on the Mac ([decision 0023](../decisions/0023-connect-agent-hosts-in-one-press.md)).
While no folder is registered, Connect, with no Touch ID mark, only chooses the tool: its card then
reads "Connects when you finish" in the muted ink with the check in its button's place, and the
check, named "Don’t connect" as its tooltip, takes the choice back. Nothing is begun until Set up.
Install still installs a host that isn't on the Mac, since installing grants nothing, and the host
it installed is chosen. A tool connected before setup still shows "Connected · …", and a request
begun elsewhere keeps its card's own words and action. What follows describes the cards once a
folder is registered, and the cards' words for a connected tool in both. While
`connections.install_missing_hosts` isn't true in force, as `runtime.status` reports it, a host that
isn't on the Mac offers no action and its card's detail line says "Your settings file keeps Overcoil
from installing agents. Install <host> yourself, then connect it here." Stream
Deck's card shows only while the Stream Deck app is on the Mac, and the step reads what Stream Deck
holds each time it opens; once the app has opened the plugin's installer, it reads it again every
refresh and each time setup's window becomes active until Stream Deck holds the bundle's plugin,
since the installer says nothing when the person installs it. Its Connect begins the plugin's enrollment and opens the decision window
at [Connect](#connect), as Raycast's does; once that connection is approved, the app opens the
plugin's installer when Stream Deck holds no Overcoil plugin or another version than the bundle's.
Connected, the card reads "Connected", or "Connected · no plugin" with "Install plugin",
or "Connected · old plugin" with "Update plugin", which open the installer with no Touch ID.
While the plugin's own request holds the name, the card adds "Stream Deck already asked to connect.
Approve that request by its code, or decline it to connect here in one press." and its Connect opens
that request's page, which shows the plugin's pairing code.
A connected card says what the connection covers: Claude Code's reads "Connected · Claude app and
Terminal", since the Claude app's Code tab and the `claude` program share one configuration
([principals.md](../protocol/principals.md#connecting-an-agent-host-in-the-app)), and Codex's
"Connected · ChatGPT app and Terminal", since the ChatGPT app (`com.openai.codex`) and the `codex`
program share `~/.codex/config.toml`. Every card is the same height, its status on one line. Claude's chat and
Cowork aren't connected, and the card doesn't say they are. A note says to
restart open sessions and the host's app to use it: "Restart open Claude Code sessions and the
Claude app to use it." An agent host's Connect is its one press: the enrollment it begins is the
app's own, so it is no client's request, never a Needs you row or page, and it opens no decision
window, badges no menu bar icon and shows no pairing code
([principals.md](../protocol/principals.md#connecting-an-agent-host-in-the-app)). Raycast's begins
its enrollment and opens the decision window at [Connect](#connect), in front of setup with the
keyboard even when the window was open behind it, as Stream Deck's does; its Touch ID connects it,
and the window then closes unless something else waits.
Raycast runs script commands only from folders the person adds in Raycast's settings, and no other
app can add one ([raycast.md](../export/raycast.md#where-raycast-finds-the-shims)), so while Raycast
is connected the step shows **Raycast's folder** across the step's width, below the cards and above
the restart notes, as **Connections Window**'s box under Raycast's row draws it: on `inset` inside
the edge at radius 8, 12 across and 10 down, its parts 8 apart; the step at 12 in `body`, one
sentence per line, "One step in Raycast: Settings, Extensions, the + button, Add Script Directory."
and "Then choose this folder."; the path row on `surface` inside the edge at radius 6, 10 before and
4 after, 4 down, with the export folder's path at 12 in the monospaced face in `ink`, `~` for the
home folder ("~/Library/Application Support/Overcoil/exports/raycast"), cut at its end with an
ellipsis where it doesn't fit, and **Copy path**, the 28 point icon button with Wonder's copy glyph
named "Copy path" as its tooltip, which puts the whole path on the pasteboard with no Touch ID; and
"In the folder panel, press ⇧⌘G and paste the path." at 12 in `muted`. Overcoil reads nothing of
Raycast's, so it shows the folder whether or not the person has added it. Below them, on
the quiet fill as **Setup Connect Low Risk Switch** draws it, the row "Let agents run low-risk
commands" with its switch, on until the person turns it off
([decision 0067](../decisions/0067-start-the-switch-for-agents-low-risk-runs-on.md)), and "Lets Claude Code and
Codex run your low-risk commands without asking you, including ones that use your saved secrets or
protected folders. They run outside the agent’s own sandbox."; while the folder step's box is unticked,
"Lets Claude Code and Codex run your low-risk commands without asking you, except ones that use your
saved secrets or protected folders. They run outside the agent’s own sandbox." (**Setup Connect Ask
First**). While no folder is registered,
Set up reads the switch and its one Touch ID grants `runs.without_approval` with each agent host it
connects; once one is, an agent host's Connect reads the switch when it is pressed, and its one
Touch ID grants it with the connection ([approval.md](../policy/approval.md#agents-the-person-allows)).
The switch reaches only the hosts connected from this step: one connected already keeps the grant it
has or lacks, which the [Connections window](#the-connections-window) shows and changes. Below that,
the row "Your agent" and a menu of the installed targets, each terminal target named with the
person's default terminal ("Claude Code in iTerm") and each app as "Claude app" or "ChatGPT app",
whose line says where fixes go and where the choice opens: "Fixes and anything Overcoil hands an
agent go here. It starts in iTerm, your default terminal." for a terminal target, "… It starts in
kitty." once the settings file names the terminal (`agent.terminal`), and "… It opens in the Claude
app." for an app. With no default the menu reads
"Choose" and the line "Pick the agent a failed run is handed to." The row shows once a target is
found. The first agent the person connects sets `agent.use` in the settings
file, and a pick from the menu sets `agent.use` and `agent.open_in`
([settings-file.md](../storage/settings-file.md#what-a-key-means)); while no folder is registered,
the pick shows as the menu's choice and Set up writes it. With no pick and no agent in the settings
file, the menu's choice is the first agent host chosen to connect, in the cards' order, as Set up
will make it `agent.use` ("Claude Code in iTerm" as soon as Claude Code is chosen); taking that
host back moves the choice to the next one chosen, or to "Choose" when none is, and a pick always
wins. The restart note shows for each agent
host chosen as for each connected. The
step detects the terminal again each time the menu opens and each time setup's window becomes
active, so a default the person changes in another app shows when they come back. Every card can be skipped.

### Step 3 of 4: permissions

"Two macOS permissions", "Both are optional. If a run ever needs one, Overcoil shows it in the
menu bar." Full Disk Access, with the drag-in panel below, and notifications, asked once
([decision 0009](../decisions/0009-post-from-the-helper-and-open-items-by-url.md)). The step says
what each one is for: Full Disk Access, as **Setup Permissions Low Risk** draws it, "Lets
commands reach Documents, Desktop, Downloads and iCloud Drive, including low-risk ones that run
without asking you.", or, as **Setup Permissions Ask First** draws it while the folder step's box is
unticked, "Lets approved commands reach Documents, Desktop, Downloads and iCloud Drive. Commands that
need no approval never get it.", and notifications are "How
Overcoil tells you a run finished or something needs you." Each row's action is "Open System
Settings", or "Allow" for notifications not asked yet, and where it stands once the runtime reports
it: "On", "Off" with "Open System Settings", or "Asking" while the system's prompt is up and for
at least a second after a press, as in [the menu](#the-menu). When macOS refused the
request (`refused`), as **Setup Permissions Refused Dark** and **Setup Permissions Refused Light**
draw it, notifications say "macOS refused the request. Try again now, or later from the menu bar."
in place of their line, and their action is "Try again", which asks once more. Continue goes on in
every state.

**The drag-in panel.** Grant opens System Settings at Privacy & Security, Full Disk Access, beside
a floating Overcoil panel whose icon, the outer `Overcoil.app` bundle, the person drags into the
list. The panel keeps beside System Settings' window as the window opens and moves, on the
window's screen, until the person moves the panel; while the window can't be read it waits at the
bottom-right corner of the screen of the window whose button opened it, or, opened by a link,
of the screen the person is working on. It says "Drag Overcoil
into the list" over "or switch it on if it’s listed", since the list can already hold Overcoil,
switched off, once the app has opened. The panel closes by itself once the
runtime's check reports the grant
([decision 0008](../decisions/0008-probe-full-disk-access-before-dispatch.md)).

### Step 4 of 4: ready to set up

Artboard **Setup Review**, shown after the permissions while no folder is registered, in the
window's 720 width with "Step 4 of 4" and every segment filled. "Ready to set up", "One Touch ID
sets up everything you chose.", or "Set up sets up everything you chose." while nothing it decides
asks for Touch ID. A panel of property rows, drawn as the decision window's facts are: "Command
folder" with its path from the home folder in the monospaced face; "Example command", "Print a
message", while the example is ticked; "Updates", "Keep Overcoil up to date", while that box is
ticked; "Connect" with the chosen tools not yet connected, in the cards' order, separated by commas,
while any is chosen; then, as **Setup Review Low Risk** draws them, "Low-risk commands", "Run
without asking" while the [folder step's](#step-1-of-4-the-command-folder) box is ticked and "Ask
before using secrets or protected folders" while it isn't (**Setup Review Ask First**), and
"Agents can start them", "Yes" or "No" as the connect step's switch is, while an agent host
is chosen, since no other tool gets it; and "Your agent" with the menu's choice, while there is
one. The footer has Back and "Set up" with the Touch ID mark while it asks.

Set up has the shell add Overcoil's server to each chosen agent host's configuration, begins each
chosen tool's enrollment, asks for Touch ID once with the reason "set up Overcoil with what you
chose", and sends `decision.setup` ([decisions.md](../policy/decisions.md#decisionsetup)); while it
is under way Set up and Back can't be pressed. Once the runtime commits it, the settings file lines
the person chose are written, Stream Deck's installer opens when the plugin is missing, and
[You're set](#step-4-of-4-youre-set) follows. When nothing is set up, the review stays and says so
under the panel in the danger ink, and Set up can be pressed again: "<Tool> couldn’t be connected:
<why> Nothing was set up. Try again, or go back and leave it out." for a chosen tool whose
configuration file couldn't be edited or whose enrollment couldn't begin, "<why> Nothing was set
up." for a refusal or a failed dialog, and nothing for a cancelled one. Whatever Set up began is
withdrawn each time.

### Step 4 of 4: you're set

"You're set", "Overcoil now lives in your menu bar. Try the example, then ask your agent for your
first real command." The example's card says "Runs as soon as you press it. It needs no approval." with
"Try it", which runs it without approval and opens its result; the card shows only while the
runtime reports the example needs no approval (`needs_approval` false). Then, under "Then", the
next steps, each naming a connected tool: "Tell Claude Code: “Save what we just did as an Overcoil
command.”" for each agent host connected, "Open Raycast to run commands that have a Raycast
button." once Raycast is, and "Put a command on a key in the Stream Deck app." once Stream Deck is.
"Finish" closes setup; the menu bar icon is then the app.

## Moving to Applications

Artboards: **Move To Applications Question Light** and **Move To Applications Question Dark**. A
copy opened from anywhere but the two Applications folders, such as `~/Downloads/Overcoil.app`
unpacked from the release's archive, asks once at each launch, before anything else, in a window
420 wide drawn as [the stop question](#the-stop-question) is, with no title bar controls:
"Move Overcoil to Applications?", then "Overcoil runs from your Applications folder, where it
starts at login and keeps itself up to date." The footer holds, at its end, "Quit" as a secondary
button, which takes Escape, and "Move to Applications" on the action fill, the default. Neither
asks for Touch ID: moving the app decides nothing the approval channel holds. A copy in one of
the repository's build folders, `apps/macos/build/Overcoil.app` or `dist/<folder>/Overcoil.app`,
never asks ([layout.md](../storage/layout.md#installing)).

- **Move to Applications** turns both buttons off while the app moves itself as
  [layout.md](../storage/layout.md#installing) says, and then quits, once the copy in the
  Applications folder, or a newer Overcoil already there, will open in its place.
- **Quit** quits, moving nothing. The next launch from the same place asks again.
- **A move that failed** keeps the question with both buttons on and says why under the sentence,
  in the `danger` ink, which no artboard draws; Move to Applications tries again.

| Why | The sentence |
|---|---|
| Neither folder can be written | Overcoil can’t write to /Applications or ~/Applications. Drag it to your Applications folder in the Finder. |
| The installed copy is open | The Overcoil in your Applications folder is open. Quit it, then try again. |
| The copy failed | Overcoil couldn’t be copied to your Applications folder. Drag it there in the Finder. |
| The installed copy couldn’t be put aside | The Overcoil already in your Applications folder couldn’t be replaced. Drag this one there in the Finder. |
| Nothing could open the moved copy | Overcoil is in your Applications folder now, but couldn’t be opened from there. Quit, then open it from your Applications folder. |
| This copy can't move itself | This copy of Overcoil can’t move itself. Drag it to your Applications folder in the Finder. |

## Updates

Artboards: **Setup Command Folder**, **Notification Update Installed**, **Menu Row Update Failed**
and **Decision Update Failed**, each in light and dark.

The updater is no command and no run ([auto-update.md](../scheduling/auto-update.md)): no Commands
row, no Recent row and no result. The person sees it as setup's switch, the settings file's
`auto_update` line, one notification and one Needs you row.

**After an install.** The runtime posts "Overcoil <version> is installed", with "It replaced
<earlier version>." below it, whatever the settings file's `notifications` say, as it posts
integrity lockdown; its click opens `overcoil://item/update-installed`, which opens the menu.

**A failure.** One row in the menu's Needs you, on the warning tile with the warning glyph:
"Overcoil couldn’t update", over its reason's short form below. It opens a page of the decision
window, under the window bar "Needs you": when the check ran ("Today at 3:00") at 12 in the muted
ink; the heading "Overcoil couldn’t update"; its reason's line below as the summary; then, when the
failure names a release, a panel with two rows, "Installed" with the installed version and "Newest
release" with the one it tried. The footer holds "Turn updates off with auto_update in Settings."
and Done on the action fill, with no glyph, which dismisses the failure and closes the window. The
row stays until Done dismisses it, a later check finds nothing newer or stages a release, an
install succeeds, or `auto_update` reads off. A dismissed failure, and any from a check that ran
no later, shows no more; a later check that ends in a failure shows its row again. The app keeps
the dismissal in memory, so the failure shows again once the app opens again, until the check its
opening asks for ends ([auto-update.md](../scheduling/auto-update.md#when-it-checks)).

| Reason | The row | The line |
|---|---|---|
| `disk_full` | Not enough free space | There isn’t enough free space to download the update. Free some space on this Mac. |
| `network_unreachable` | GitHub didn’t answer | GitHub didn’t answer. |
| `release_key_missing` | No release key in this copy | This copy of Overcoil carries no release key, so it can’t trust any release. Install the newest release from github.com/GemovicNemanja/overcoil. |
| `tag_not_signed` | Not signed by the release key | Overcoil <version> isn’t signed by Overcoil’s release key, so it wasn’t downloaded. |
| `tag_inconsistent` | Release doesn’t match its tag | Overcoil <version>’s release doesn’t match its tag, so it wasn’t installed. |
| `tag_missing_hash` | Tag names no checksum | Overcoil <version>’s signed tag names no checksum for its download, so it wasn’t downloaded. |
| `download_failed` | Download failed | Overcoil <version> couldn’t be downloaded from its release. |
| `hash_mismatch` | Download doesn’t match its checksum | The download of Overcoil <version> doesn’t match its checksum, so it wasn’t installed. |
| `stage_failed` | Download couldn’t be unpacked | Overcoil <version> was downloaded but couldn’t be unpacked. |
| `verification_failed` | Not signed and notarized as this copy | Overcoil <version> isn’t signed and notarized as this copy is, so it wasn’t installed. |
| `timed_out` | Download took too long | Downloading Overcoil <version> took more than an hour, so it was stopped. |
| `script_failed`, `not_started` | The check couldn’t run | The update check couldn’t run. Run overcoil doctor to see why. |
| `install_failed` | Downloaded, not installed yet | Overcoil <version> is downloaded but wasn’t installed. It installs once nothing is running. |
| `install_rolled_back` | The new version didn’t start | Overcoil <version> didn’t start, so the earlier version is back. Overcoil waits for a newer release. |

`<version>` is the version the reason names. Each line but those of `release_key_missing`,
`install_failed` and `install_rolled_back` ends with "Overcoil tries again tomorrow.", since the next
check may find it changed.

## The settings file's problems

Artboards: **Menu Row Settings Problem** and **Decision Settings Problem**, each in light and dark.

While `runtime.status` reports problems of the settings file
([settings-file.md](../storage/settings-file.md#validation)), they wait in the menu's Needs you as
one row, timed by the read that found them, on the warning tile with the settings glyph, as the
updater's failure is drawn: "2 settings lines aren’t applied", or "1 settings line isn’t applied",
and for a problem of the whole file "The settings file isn’t applied"; under it the first problem's
short form from the table below. The row stays while a read reports a problem and goes with the
first read that reports none; nothing dismisses it.

It opens a page of the decision window under the window bar "Needs you", which decides nothing:
the file's path from the home folder and when it was read, "~/Overcoil/overcoil.yaml · read today
at 17:41", at 12 in the muted ink; the row's title as the heading; the summary "Overcoil skips
these lines and keeps what’s in force until they change." at 13 in the body ink on a 1.6 line, or
for a problem of the whole file "Overcoil keeps what’s in force until the file changes."; then a
panel on the surface fill with the edge border at the large radius, one row per problem in the
runtime's order, 20 across and 14 down, 6 apart within, an edge rule between rows: the member's
dotted name in the monospaced face at 12 in the ink, or the file's name for a problem of the whole
file, with "Line 745" at 12 in the muted ink at the row's end when a line is at fault, and below it
the problem's sentence from the table at 13 in the body ink on a 1.6 line. Under the panel, at 12
in the muted ink on a 1.5 line: "Your agent gets these lines and why each was skipped. It can
correct the file; anything that widens what Overcoil allows still waits for your Touch ID.", or
"Your agent gets the file’s path and why it was skipped. …" for a problem of the whole file, with
the words of Fix with's last press under it.

The footer holds "Open file" as the ghost with the file glyph on its left, which opens the file in
the person's editor as Settings does; and on its right Done as the secondary button, where focus
starts, which closes the window and decides nothing, and Fix with's split button
([Fix with](#fix-with)): the same main part, help, menu, picks, "Copy fix prompt", "Ask me each
time" and words after the press, handing over the problems
([fix-handoff.md](../policy/fix-handoff.md#the-settings-files-problems)) in place of a run.

| Problem | The row's short form | The sentence |
|---|---|---|
| `unreadable` | Overcoil can’t read the file | Overcoil can’t read this file: it has to be a regular file your account owns. |
| `too_large` | The file is larger than 256 KiB | The file is larger than 256 KiB, so Overcoil doesn’t read it. |
| `not_yaml` | The file isn’t YAML Overcoil can read | This isn’t YAML Overcoil can read, so the file isn’t applied. |
| `not_a_mapping`, the whole file | The file isn’t keys with values | The file’s top level isn’t keys with values, so the file isn’t applied. |
| `not_a_mapping`, a member | A section doesn’t hold keys with values | This has to hold keys with their values under it, so what it holds isn’t applied. |
| `invalid_value` | A value isn’t one its setting takes | This value isn’t one the setting takes, so the line isn’t applied. |
| `unknown_member` | A line names no setting Overcoil has | Overcoil has no setting by this name, so it ignores the line. The nearest one is <nearest>. (the last sentence while the runtime names one) |
| `out_of_scope` | A setting is in a section that can’t take it | This setting can’t be set in this section, so the line isn’t applied. |
| `unknown_entry` | An entry names something Overcoil doesn’t know | Overcoil doesn’t know the <command, folder, client or schedule> this entry names, so its lines aren’t applied. |
| `too_many_entries` | A section holds more than 256 entries | This section holds more than 256 entries, so those after the 256th are ignored. |
| `looser_than_global` | A line is looser than the top-level value | This is looser than the value in force at the top level, and an entry here can only make it stricter. |
| `no_effect` | A cap is above the top-level value | This cap is above the top-level value, so it changes nothing. |
| `breaks_rule` | A value disagrees with <other> | This value has to agree with <other>, so the setting keeps the value it had. |
| `needs_the_app`, a folder's `path` | Only the app can move a folder | Only the app can move a registered folder. Put its path back, or remove the folder and add the new one in Commands. |
| `needs_the_app`, a client's `connected` | Only the app can connect a client | Only the app can connect <client>. Connect it in Connections, or set this line back to false. |
| `needs_the_app`, `runs.without_approval` in a client's `capabilities` | Only the app can allow runs without asking | Only the app can let <client> run commands without asking. Allow it in Connections, or take runs.without_approval out of this line. |
| `needs_the_app`, another capability | Only the app can change what <client> may do | Only the app can change whether <client> has <capability>, so this line isn’t applied. Take that change out of it. |
| `needs_the_app`, a client not connected | <client> isn’t connected | <client> isn’t connected, so this line can’t change what it may do. Take the line out. |
| `needs_the_app`, any other line | Only the app can make this change | Only the app can make this change, so the line isn’t applied. |
| `not_written_back` | A decision couldn’t be written into the file | Overcoil couldn’t write a decision you made in the app into this line, so it may differ from what’s in force. The decision holds, and Overcoil writes the line once it can. |

<client> is the [name the client goes by](#client-names), from the member's entry; the capability is
the one the problem names as `other` ([operations.schema.json](../protocol/operations.schema.json),
`settings_problem`), and a problem that names none is a client's not connected. "Connect it in
Connections" is said only of a client the [Connections window](#the-connections-window) lists, an
agent host, Raycast or Stream Deck, and "Allow it in Connections" only of an agent host, which is
the one kind of client that window lets run without approval.

## Stream Deck

Artboards: **Stream Deck Key Idle**, **Stream Deck Key Running**, **Stream Deck Key Done**,
**Stream Deck Key Failed**, **Stream Deck Key Touch ID**, **Stream Deck Key Not Connected**,
**Stream Deck Key Command Missing**, **Stream Deck Key Settings**, **Stream Deck Key Settings Low
Risk**, **Stream Deck Key Settings Not Connected**, **Stream Deck Key Settings Waiting** and **Stream Deck Key Settings Refused Press**. The plugin's contract is
[stream-deck.md](../export/stream-deck.md), and its words live in the plugin's `bin/words.mjs`.

- **Keys.** Each image is a key on `graphite/canvas` inside a 1 `graphite/edge` border at radius
  20, with a 56 point round tile in its middle and, under it 10 apart, a label at 13 semibold in
  `graphite/ink` at 1.3, in Inter where Stream Deck can draw it, on one line no wider than the key
  less 12 on each side; the images draw no title of the person's, since Stream Deck draws the title
  the person types over the image.
  - Idle: Wonder's chat at 32 in `graphite/action-text` on a `graphite/action` tile, labelled with
    its command's title, cut with "…" to fit, so keys for different commands tell apart. While the
    person's own title stands, or no title is known, the tile sits alone in the middle with no
    label.
  - Running: a progress ring in `graphite/ink` around Wonder's chat at 28, labelled with the time
    since the press ("0:12", "1:05:09").
  - Done: Wonder's check at 32 on a `graphite/ok` tile, "Done". Failed: Wonder's close at 32 on a `graphite/danger` tile,
    "Failed". An outcome never rests on color alone.
  - Touch ID: the Touch ID mark at 32 on a `graphite/warn` tile, "Touch ID on Mac", while the run waits
    in the decision window.
  - Not connected: Wonder's unlink at 28 in `graphite/muted` on a `graphite/raised` tile, "Not
    connected" in `graphite/muted`.
  - Removed: drawn as not connected is, with Wonder's minus-circle at 28 and "Removed", while the
    key names a command the plugin's latest list leaves out or a press of it was refused with
    `command_not_found` ([stream-deck.md](../export/stream-deck.md#what-a-key-shows)).

  A key returns to idle 10 seconds after a run ends.
- **The plugin's icons** in the Stream Deck app: the plugin's icon is the
  [app icon's](visual-system.md#the-app-icon) slate style, its category icon the
  [spring](visual-system.md#the-brand) as one white line on no tile, as Stream Deck's icons are
  drawn, and the Run command action's icon Wonder's chat in white.
- **Key settings** in the Stream Deck app open with "Overcoil · Run command", 6 after the
  [brand's](visual-system.md#the-brand) bare coil at 16, over a line saying whether Overcoil is
  connected, beside the key's tile. The page is the `graphite/*` tokens on
  `graphite/surface`, set in Inter, which the plugin carries in its `fonts` folder with its license
  and loads from there.
  - Connected, "Connected to Overcoil on this Mac": "Command", chosen from the commands whose file
    lists `stream_deck` ([stream-deck.md](../export/stream-deck.md#what-a-key-is)) under "Choose a
    command"; "Show the run on the key" with its line "Running, done or failed, then back after
    10s"; and, as **Stream Deck Key Settings Low Risk** draws it, the note "Commands run
    right away unless they need your approval or Touch ID in Overcoil.", whatever the settings say.
    With no such command the menu gives way to "No command has a Stream Deck button yet. Turn one
    on in Overcoil’s Commands."
  - A listed command a key can't take is shown but can't be chosen, with why, by its `key_refusal`:
    "A service can’t run from a key" (`service`), "Needs inputs a key can’t give: <names>"
    (`inputs`), "Not available until its file is fixed" (`unavailable`) and "No longer on Stream
    Deck" (`button`). The same line sits under the menu when it is the key's command, and a key
    whose command is no longer listed says "This command is no longer on Stream Deck."
  - A press that didn't run: a box on `graphite/warn-bg` with a `graphite/warn` dot, "The last press didn’t run:
    <reason>.", where the reason is "it waits for your approval on the Mac" (`not_approved`), "the
    command is turned off" (`command_disabled`), "it is no longer on Stream Deck"
    (`command_not_found`), "you declined it on the Mac" (`confirmation_declined`), "Touch ID wasn’t
    given in time" (`confirmation_expired`) and "Overcoil refused it" for anything else.
  - Not connected (not enrolled, revoked, rejected, expired or failing to authenticate): "Not
    connected to Overcoil", with "Connect" and the note "Overcoil asks you to approve the
    connection on this Mac."
  - The plugin's own request waiting: "Waiting for you on the Mac", its pairing code large in mono,
    and "Connect there if Overcoil shows this code."
  - When connecting can't help, the line alone: "Overcoil isn’t responding on this Mac"
    (`runtime_unavailable`), "Overcoil isn’t installed on this Mac" (no tool at
    `~/.local/bin/overcoil`), and "This plugin is older than Overcoil. Update it from Overcoil’s
    Connections." (`unsupported_schema`).

  Every Stream Deck surface says "key", never "button". The keys and key settings have no dark
  variant: the Stream Deck app draws them.

## The files

Artboards: **Settings File**, **Command File**. Each is an editor showing a file the person or their
agent edits, with no control of Overcoil's around it. Neither has a dark variant: the person's
editor draws the file.

- **Settings File** is `~/Overcoil/overcoil.yaml` as setup writes it
  ([settings-file.md](../storage/settings-file.md)).
- **Command File** is a command file with its `run` line highlighted
  ([parsing.md](../format/parsing.md#the-run-setting)), and its `buttons: [raycast]` line, which
  the Commands window's switches write ([parsing.md](../format/parsing.md#the-buttons)).

## Where the canvas and the contracts differ

The contracts decide. Each of these artboard details is illustrative until a contract states it:

- **Approve New's "Writes to".** No contract reports what a script writes. The row shows the
  working folder and each path parameter's `within`, which the runtime reports, and is labelled
  "Folder".
- **Command File's `name: Fetch Slack feedback`, `summary` and `writes`.** They aren't members of
  the format: `name` is a lowercase slug, the summary is `description`, and nothing declares what a
  command writes. Its `run`, `env` and `schedule` lines are the format's, and a `schedule` entry
  takes the shape [parsing.md](../format/parsing.md#the-schedule) gives, `timing` with its saved
  inputs, whatever words the artboard uses for it.
- **Decision Turn On Schedule** is retired. A schedule turns on with its version's approval, whose
  review page lists it, and no page of the window turns one on.
- **Secrets Window's "saved 18 Nov".** A slot's day reads in the Date form, "saved Nov 18".
- **Commands Window's path tooltip** beside the archived row is drawn open to show what hovering
  shows; the window draws none of its own, and macOS shows the line's help as its own tooltip, in
  the system's face.
- **Approve Changed's diff** is drawn with one hunk. The row between two hunks, which no artboard
  draws, is the diff's line treatment with no mark and "⋯" in `muted` ([Approve
  changed](#approve-changed)).
- **Result Success's "Show run folder".** No contract names a run's folder for the person, so the
  footer has Copy details beside Run again, as for a failed run.

## Accessibility

[visual-system.md](visual-system.md#accessibility) holds the rules every surface keeps. Per surface:

- **The icon** is announced as "Overcoil", then "N need you" and "N running" while they hold, since
  its shapes carry no words.
- **The menu:** arrow keys move between rows, Return presses the focused row, Escape closes it. Each
  row is announced as its title, its line and what it opens; a running row's Stop is a button of
  its own, announced as "Stop".
- **The Connections window:** each row is announced as the client's name, its pill and its
  line, then each line under it with its button, Allow announcing that it asks for Touch ID, then
  Disconnect, or Connect, or Install, each button announcing that it asks for Touch ID while its
  decision does.
- **The switch "Let agents run low-risk commands"**, and the one that names its agent in the
  Connections window, is announced as its title, what it lets the
  agents do, and whether it is on.
- **The Commands window:** each row is announced as its title, its line, each switch with its
  button and whether it is on, and its actions; a switch or action that asks for Touch ID announces
  it, as a Touch ID button does. While a run's line stands in place of the row's own, the row says
  the run's. A folder's shortened path and an archived row's line announce the
  folder's full path as their hint.
- **The decision window:** each page is announced with "N of M", while more than one page waits,
  and its title; focus starts on the
  decline action, or on Let it clean up on [Skip clean-up](#skip-clean-up), so a stray Return
  decides nothing; a Touch ID button announces that it asks for
  Touch ID, and "Waiting for Touch ID" is announced when the dialog is up. The diff announces each
  line as removed or added, and the row between two hunks as "Unchanged lines left out". A secure field is announced as secure and never read.
- **The result:** the outcome pair is read as two labelled groups, Overcoil saw first; the output
  is read as text with standard error marked in words; the split button's arrow is a separate
  button announced as "More ways to fix".
- **Setup:** the steps are announced with their number and title; each card is read as its name,
  where it stands and its action.
- **Links** are announced as their label, then "opens" and the host.

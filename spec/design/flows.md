# Flows

The paths a person takes through [core-screens.md](core-screens.md), each from where it starts to
where it ends. A step names the surface it happens on; what the surface shows is that section's.
Every flow keeps the screens' rules: decisions happen in the app's decision window, Commands window and Connections window, Touch ID marks
the ones [approval.md](../policy/approval.md#what-takes-touch-id) names, and the routine's words
stay apart from Overcoil's facts.

## 1. Set Overcoil up

Starts when Overcoil opens for the first time; ends when the menu bar icon is the app and the
example has run once.

1. [Welcome](core-screens.md#welcome): Get started.
2. [The command folder](core-screens.md#step-1-of-4-the-command-folder): keep `~/Overcoil` or
   choose another, leave the example in, Continue.
3. [Connect your tools](core-screens.md#step-2-of-4-connect-your-tools): Connect, or Install, on
   each card wanted, which chooses it; pick what a failed run is fixed with. Each card can be
   skipped. The switch that lets agents run low-risk commands is on;
   with it off, they run only what the person approved.
4. [Permissions](core-screens.md#step-3-of-4-permissions): grant Full Disk Access with the drag-in
   panel, and allow notifications. Both optional.
5. [Ready to set up](core-screens.md#step-4-of-4-ready-to-set-up): read what was chosen, Set up,
   one Touch ID for all of it.
6. [You're set](core-screens.md#step-4-of-4-youre-set): Try it runs the example without approval,
   since it is low risk, and its result opens. Finish.

## 2. Capture a command with your agent

Starts when the person asks their agent to save what it just did; ends when the command runs.

1. The agent writes the command file, choosing `run` with the guidance's advice: `touch_id` for
   a `high` command.
2. A `low` command needs no approval, whatever its file uses: the agent the person allowed runs it
   at once, and the person sees it in the menu's Recent.
3. Otherwise "Needs you" posts, the icon shows its badge, and the decision window opens at
   [Review](core-screens.md#review). The person reads the file and its facts, then Approve and Touch
   ID. A secret it names that isn't saved is asked for first ([flow 5](#5-give-a-command-a-secret)).
4. The agent runs it, and from then on it runs as its `run` says, until its file changes.

## 3. A command changes

Starts when an agent edits an approved command; ends when the new version is approved or rejected.

1. "Needs you" posts; the decision window opens at [Approve changed](core-screens.md#approve-changed)
   with what changed. Until the person decides, the command's runs are refused.
2. Approve and Touch ID approves the new version, and re-acknowledges the flows that use it when
   the change allows. Decline sends it back, with an optional note for the agent.

## 4. Run a command that asks every time

Starts when the person presses a Stream Deck key, runs from Raycast or asks their agent to run a
`touch_id` command; ends when the run's result opens.

1. The decision window opens at [Run with Touch ID](core-screens.md#run-with-touch-id) with the
   inputs and what will run.
2. Run and Touch ID starts it; Cancel declines it. The key or the menu shows it running.
3. When it ends, a notification posts as the settings file says, and its click opens the
   [result](core-screens.md#run-result).

## 5. Give a command a secret

Starts when a command names a secret nothing is saved under; ends when it is saved.

1. The decision window opens at [Save a secret](core-screens.md#save-a-secret), before the
   command's review.
2. Paste the value, Save, Touch ID. Every later command that names it reuses it: a `low` one
   without asking, and one that needs approval once its version is approved.
3. To replace or delete it later: the menu's Secrets, [the Secrets window](core-screens.md#the-secrets-window),
   Replace or Delete, Touch ID.

## 6. Put a command on a schedule

Starts when the person asks their agent for a schedule; ends when it is on.

1. The agent adds the schedule to the command's file, which makes a new version. A version that
   needs no approval is on at once. Otherwise "Needs you" posts, and the decision window opens at [Approve changed](core-screens.md#approve-changed), with
   "A schedule added" among what changed and the schedule on its row.
2. Approve and Touch ID turn the version on, schedule included. A command that asks for Touch ID
   on every run can't be scheduled: the page says why in place of Approve, and the agent changes
   the file.
3. To stop a schedule for a while: the menu's Schedules, the
   [Schedules window](core-screens.md#the-schedules-window), and its row's Pause, or Pause all for
   every one, with no Touch ID; Resume, or Resume all, brings them back.
   To change when it runs: the row's Edit, the new days, times, interval or date in the panel
   under it, and Save with one Touch ID, which writes the timing into the file and approves that
   version ([editing a schedule's timing](core-screens.md#editing-a-schedules-timing)). To change
   anything else or remove it, the agent edits the file again, and the version waits for its tap.

## 7. A run fails

Starts when a run fails; ends when the agent has the run to fix.

1. "Run failed" posts; its click opens the [result](core-screens.md#run-result): the outcome, the
   last lines of output and the routine's summary.
2. [Fix with](core-screens.md#fix-with) hands the redacted package to the default agent, or the
   arrow picks another or copies the prompt.
3. The agent's fix arrives as a changed command ([flow 3](#3-a-command-changes)).

## 8. Connect Raycast or a Stream Deck later

Starts when the person adds the Stream Deck plugin or wants Raycast after setup; ends when its
commands appear there.

An agent connected later follows its own path: the switch that lets it run low-risk commands
is beside its Connect too, on until the person turns it off
([decision 0067](../decisions/0067-start-the-switch-for-agents-low-risk-runs-on.md)).

1. The plugin asks to connect, or the person presses Connect in setup's step or the
   [Connections window](core-screens.md#the-connections-window), and the decision window opens at
   [Connect](core-screens.md#connect).
2. Connect and Touch ID. In the Stream Deck app, the person drags Overcoil's action onto a key and
   picks a command in its [settings](core-screens.md#stream-deck), from those whose file lists
   `stream_deck`; a command that needs approval asks for it once before it runs from there.
3. To put another command there, the agent adds the button to its file, or the person turns its
   switch on in the [Commands window](core-screens.md#the-commands-window)
   ([flow 11](#11-put-a-command-on-a-button-or-turn-it-off)). Raycast and Stream Deck reach only
   the commands on their button.
4. To disconnect it, or take back access such as scheduled runs: the menu's Connections, the
   [Connections window](core-screens.md#the-connections-window), Disconnect or Withdraw, with no
   Touch ID.

## 9. A step waits for you

Starts when a flow reaches a waiting step; ends when the step runs, is skipped or the flow stops.

1. "Needs you" posts; the decision window opens at [Waiting step](core-screens.md#waiting-step).
2. The open action runs the step, with Touch ID when its command asks every time; the stop action
   does what the footer says. An offer reads the same way.

## 10. Change a preference

Starts when the person or their agent wants a different running cap, notification or menu bar
choice; ends when it applies.

1. The menu's Settings, or the agent, edits `~/Overcoil/overcoil.yaml`.
2. The runtime reads it on save. A value it can't use falls back to its default, and the menu's
   Needs you says how many lines aren't applied until they are fixed; its page offers Fix with
   ([the settings file's problems](core-screens.md#the-settings-files-problems)).

## 11. Put a command on a button, or turn it off

Starts when the person wants a command on Raycast or Stream Deck, or wants one to stop; ends when the
file and the approval say so.

1. The menu's Commands, the [Commands window](core-screens.md#the-commands-window).
2. Turning Raycast or Deck on for an approved command asks for Touch ID, and that one Touch ID
   approves the file with its new `buttons` line. For a command waiting for approval, or one that
   needs none, the switch writes the line, and a version that needs approval waits at
   [Approve changed](core-screens.md#approve-changed) or [Review](core-screens.md#review) for its
   one tap. The agent can add the button to the file instead, and the version waits the same way.
3. Turning a switch off, Disable and Archive take effect at once with no Touch ID. Enable and
   Restore ask for Touch ID.

## 12. An agent asks for something only you decide

Starts when an agent asks to read scheduled runs, change a profile an approved command uses, delete
or keep an artifact, reset a command's routine state, add a command folder or keep less run
history; ends when the person answers, or after 7
days, when the request expires and decides nothing.

1. "Needs you" posts; the decision window opens at the request's page:
   [Scheduled runs access](core-screens.md#scheduled-runs-access), or one of the
   [other pages](core-screens.md#other-pages).
2. Allow, or the page's decision, with Touch ID where the page shows the mark; Decline answers the
   agent, with an optional note. Nothing changes until the person answers.

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  Connection,
  Key,
  Listing,
  SHOW_OUTCOME_MS,
  TICK_MS,
  disconnection,
  outcome,
  ownTitle,
} from "../dev.overcoil.streamdeck.sdPlugin/bin/key.mjs";
import { argv } from "../dev.overcoil.streamdeck.sdPlugin/bin/overcoil.mjs";
import { COMMAND_ID, OTHER_ID, failure, result } from "./support.mjs";

// Timers and a clock that move only when the test says.
function clock() {
  return {
    at: 0,
    pending: new Map(),
    next: 1,
    now() {
      return this.at;
    },
    setTimeout(fn, ms) {
      const id = this.next++;
      this.pending.set(id, { fn, ms, every: null });
      return id;
    },
    setInterval(fn, ms) {
      const id = this.next++;
      this.pending.set(id, { fn, ms, every: ms });
      return id;
    },
    clearTimeout(id) {
      this.pending.delete(id);
    },
    clearInterval(id) {
      this.pending.delete(id);
    },
    // Moves the clock on and fires what falls due, in order.
    advance(ms) {
      const until = this.at + ms;
      for (;;) {
        let due = null;
        for (const [id, timer] of this.pending) {
          const at = timer.at ?? (timer.at = this.at + timer.ms);
          if (at <= until && (due === null || at < due[1].at)) due = [id, timer];
        }
        if (due === null) break;
        const [id, timer] = due;
        this.at = timer.at;
        if (timer.every === null) this.pending.delete(id);
        else timer.at += timer.every;
        timer.fn();
      }
      this.at = until;
    },
    durations() {
      return [...this.pending.values()].map((timer) => timer.ms);
    },
  };
}

// A key wired to recording fakes: every Stream Deck command and every tool invocation.
function harness(
  settings = { command_id: COMMAND_ID },
  { recordWith = result({ command: "key record" }), listing = new Listing() } = {},
) {
  const shown = [];
  const alerts = [];
  const calls = [];
  const refused = [];
  const timers = clock();
  const invoke = (tool, args, { onState = () => {} } = {}) => {
    let finish;
    const call = { args, onState, stopped: false, done: new Promise((resolve) => (finish = resolve)) };
    call.finish = (value) => finish(value);
    call.stop = () => {
      call.stopped = true;
    };
    calls.push(call);
    if (args.includes("record")) call.finish(exit(recordWith));
    return call;
  };
  const deck = {
    setImage: (context, state, { sincePress, title }) =>
      shown.push(state === "running" ? `running ${sincePress}` : title ? `${state} ${title}` : state),
    showAlert: (context) => alerts.push(context),
    log: () => {},
  };
  const keys = [];
  const connection = new Connection(() => keys.forEach((key) => key.render()));
  const key = new Key({
    context: "ctx",
    deck,
    tool: "/tool",
    invoke,
    timers,
    recorded: new Set(),
    connection,
    listing,
    onRefused: (k) => refused.push(k.refusal),
  });
  keys.push(key);
  key.appear(settings);
  const runs = () => calls.filter((call) => call.args.includes("run"));
  const records = () => calls.filter((call) => call.args.includes("record"));
  return { key, shown, alerts, calls, runs, records, timers, connection, refused, listing };
}

const settled = () => new Promise((resolve) => setImmediate(resolve));
const exit = (document) => ({ exitCode: document.exit_code, document, spawnError: null });

test("a key records its command when it appears, once per command", async () => {
  const { key, records } = harness();
  await settled();
  key.appear({ command_id: COMMAND_ID });
  assert.deepEqual(records().map((call) => call.args), [argv.record(COMMAND_ID)]);
});

test("a press shows running with the time since it, Touch ID while the run waits, then done for ten seconds", async () => {
  const { key, shown, runs, timers } = harness();
  key.press();
  const run = runs()[0];
  assert.deepEqual(run.args, argv.run(COMMAND_ID));
  timers.advance(TICK_MS * 2);
  run.onState({ state: "awaiting_confirmation" });
  timers.advance(TICK_MS * 3);
  run.onState({ state: "running" });
  timers.advance(TICK_MS);
  run.finish(exit(result({ command: "run", state: "succeeded" })));
  await settled();
  assert.deepEqual(shown, ["idle", "running 0", "running 1000", "running 2000", "touch_id", "running 5000", "running 6000", "done"]);
  assert.deepEqual(timers.durations(), [SHOW_OUTCOME_MS]);
  timers.advance(SHOW_OUTCOME_MS);
  assert.equal(shown.at(-1), "idle");
  assert.deepEqual(timers.durations(), []);
});

test("a failed run and a run whose routine reports it incomplete both show failed", () => {
  assert.equal(outcome(exit(result({ command: "run", exit: 10, state: "failed" }))).show, "failed");
  assert.equal(outcome(exit(result({ command: "run", exit: 11, state: "succeeded" }))).show, "failed");
  assert.equal(outcome(exit(result({ command: "run", exit: 0, state: "succeeded" }))).show, "done");
});

test("a refused press shows Stream Deck's alert, returns to idle and keeps its reason for key settings", async () => {
  const { key, shown, alerts, runs, refused } = harness();
  key.press();
  runs()[0].finish(exit(failure("run", "not_approved", 6)));
  await settled();
  assert.deepEqual(alerts, ["ctx"]);
  assert.equal(shown.at(-1), "idle");
  assert.equal(key.refusal, "not_approved");
  assert.deepEqual(refused, ["not_approved"]);
  // The next press that runs clears it, and so does naming another command.
  key.press();
  runs()[1].finish(exit(result({ command: "run", state: "succeeded" })));
  await settled();
  assert.equal(key.refusal, null);
  key.press();
  runs()[2].finish(exit(failure("run", "command_disabled", 6)));
  await settled();
  key.changeSettings({ command_id: OTHER_ID });
  assert.equal(key.refusal, null);
});

test("a declined Touch ID is a refusal, never a failed run", () => {
  const declined = result({ command: "run", exit: 6, state: "rejected" });
  assert.deepEqual(outcome(exit(declined)), { show: "refused", reason: "rejected" });
});

test("a press the principal can't make shows that Overcoil isn't connected", async () => {
  for (const code of ["client_not_enrolled", "client_revoked", "runtime_unavailable", "enrollment_pending"]) {
    const { key, shown, runs } = harness();
    key.press();
    runs()[0].finish(exit(failure("run", code, 6)));
    await settled();
    assert.equal(shown.at(-1), "disconnected", code);
  }
  assert.equal(outcome({ exitCode: null, document: null, spawnError: "ENOENT" }).show, "disconnected");
});

test("every key shows that Overcoil isn't connected until an invocation succeeds", async () => {
  const { key, shown, connection, runs } = harness(
    { command_id: COMMAND_ID },
    { recordWith: failure("key record", "client_not_enrolled", 6) },
  );
  await settled();
  assert.deepEqual(shown, ["idle", "disconnected"]);
  assert.equal(connection.reason, "client_not_enrolled");
  // A refusal is an answer from Overcoil as the principal, so the plugin is connected again.
  key.press();
  runs()[0].finish(exit(failure("run", "not_approved", 6)));
  await settled();
  assert.equal(connection.reason, null);
  assert.equal(shown.at(-1), "idle");
});

test("only an answer says whether the plugin is connected", () => {
  assert.equal(disconnection({ exitCode: null, document: null, spawnError: "ENOENT" }), "tool_missing");
  assert.equal(disconnection({ exitCode: 143, document: null, spawnError: null }), undefined);
  assert.equal(disconnection(exit(failure("list", "unsupported_schema", 2))), "unsupported_schema");
  assert.equal(disconnection(exit(failure("run", "command_not_found", 4))), null);
  assert.equal(disconnection(exit(result({ command: "list" }))), null);
});

test("with the run hidden, the key stays idle through the run", async () => {
  const { key, shown, runs, timers } = harness({ command_id: COMMAND_ID, show_run: false });
  key.press();
  runs()[0].onState({ state: "awaiting_confirmation" });
  timers.advance(TICK_MS * 3);
  runs()[0].finish(exit(result({ command: "run", state: "succeeded" })));
  await settled();
  assert.deepEqual(shown, ["idle"]);
});

test("a second press stops following the first run without cancelling it", async () => {
  const { key, shown, runs } = harness();
  key.press();
  key.press();
  const [first, second] = runs();
  assert.equal(first.stopped, true);
  first.onState({ state: "awaiting_confirmation" });
  first.finish(exit(failure("run", "not_approved", 6)));
  second.onState({ state: "running" });
  await settled();
  assert.deepEqual(shown, ["idle", "running 0"]);
});

test("a key that names no command alerts and asks nothing of Overcoil", () => {
  const { key, alerts, calls } = harness({});
  key.press();
  assert.deepEqual(alerts, ["ctx"]);
  assert.equal(calls.length, 0);
});

test("a record that fails is tried again at the next appearance", async () => {
  const { key, records } = harness({ command_id: COMMAND_ID }, { recordWith: failure("key record", "internal", 1) });
  await settled();
  key.appear({ command_id: COMMAND_ID });
  assert.equal(records().length, 2);
});

test("a key out of view draws nothing, and draws again when it appears", async () => {
  const { key, shown, runs, timers } = harness();
  key.press();
  key.disappear();
  timers.advance(TICK_MS * 2);
  runs()[0].onState({ state: "awaiting_confirmation" });
  assert.deepEqual(shown, ["idle", "running 0"]);
  key.appear({ command_id: COMMAND_ID });
  assert.equal(shown.at(-1), "touch_id");
});

test("stopping the plugin stops following every run and every timer", () => {
  const { key, runs, timers } = harness();
  key.press();
  key.stop();
  assert.equal(runs()[0].stopped, true);
  assert.deepEqual(timers.durations(), []);
});

// A listing as the plugin's successful list leaves it, naming these commands by these titles.
function listingOf(...commands) {
  const listing = new Listing();
  listing.update(commands.map(([id, title]) => ({ id, title, refusal: null })));
  return listing;
}

test("an idle key names its command by the title the plugin's list gave, until the person titles it", () => {
  const { key, shown, runs, timers } = harness({ command_id: COMMAND_ID }, { listing: listingOf([COMMAND_ID, "Deploy the site"]) });
  assert.deepEqual(shown, ["idle Deploy the site"]);
  // Stream Deck draws the person's own title over the image, so the image draws none.
  key.changeTitle({ title: "Ship", titleParameters: { showTitle: true } });
  assert.equal(shown.at(-1), "idle");
  key.changeTitle({ title: "", titleParameters: { showTitle: true } });
  assert.equal(shown.at(-1), "idle Deploy the site");
  // Before any list has succeeded no command has a title to show, and every other state shows
  // its own words.
  const unlisted = harness({ command_id: OTHER_ID });
  assert.deepEqual(unlisted.shown, ["idle"]);
  key.press();
  runs()[0].onState({ state: "awaiting_confirmation" });
  assert.equal(shown.at(-1), "touch_id");
  timers.advance(TICK_MS);
  assert.equal(shown.at(-1), "touch_id");
});

test("a title counts as the person's own only when it has words and is shown", () => {
  assert.equal(ownTitle({ title: "Ship", titleParameters: { showTitle: true } }), true);
  assert.equal(ownTitle({ title: "Ship" }), true);
  assert.equal(ownTitle({ title: "  ", titleParameters: { showTitle: true } }), false);
  assert.equal(ownTitle({ title: "Ship", titleParameters: { showTitle: false } }), false);
  assert.equal(ownTitle(undefined), false);
});

test("a key whose command the latest list doesn't name shows it removed, and idle again once listed", () => {
  const listing = listingOf([COMMAND_ID, "Deploy"]);
  const { key, shown } = harness({ command_id: COMMAND_ID }, { listing });
  assert.deepEqual(shown, ["idle Deploy"]);
  // The file is deleted, archived or stops listing stream_deck: the next list leaves it out.
  listing.update([{ id: OTHER_ID, title: "Backup", refusal: null }]);
  key.render();
  assert.equal(shown.at(-1), "removed");
  // A key the person titled shows it too, since the person's title says nothing of the command.
  key.changeTitle({ title: "Ship", titleParameters: { showTitle: true } });
  assert.equal(shown.at(-1), "removed");
  key.changeTitle({ title: "", titleParameters: { showTitle: true } });
  // The command comes back in a later list, and the key is idle with its title again.
  listing.update([{ id: COMMAND_ID, title: "Deploy", refusal: null }]);
  key.render();
  assert.equal(shown.at(-1), "idle Deploy");
  // A key that names no command is idle, whatever the list says.
  key.changeSettings({});
  assert.equal(shown.at(-1), "idle");
});

test("only a list that succeeds says a command is gone: before one, and while Overcoil is away, no key is removed", async () => {
  const { key, shown, connection, listing } = harness(
    { command_id: COMMAND_ID },
    { recordWith: failure("key record", "runtime_unavailable", 3) },
  );
  await settled();
  assert.equal(listing.removed(COMMAND_ID), false);
  assert.deepEqual(shown, ["idle", "disconnected"]);
  // A key whose command was gone at the last list shows that Overcoil isn't connected while it
  // isn't, and removed once an answer comes back.
  listing.update([]);
  key.render();
  assert.equal(shown.at(-1), "disconnected");
  connection.report(exit(result({ command: "list", result: { items: [], next_cursor: null } })));
  assert.equal(shown.at(-1), "removed");
});

test("a press refused with command_not_found shows the alert and then removed at once, until a list names it", async () => {
  const listing = listingOf([COMMAND_ID, "Deploy"]);
  const { key, shown, alerts, runs, refused } = harness({ command_id: COMMAND_ID }, { listing });
  key.press();
  runs()[0].finish(exit(failure("run", "command_not_found", 4)));
  await settled();
  assert.deepEqual(alerts, ["ctx"]);
  assert.deepEqual(refused, ["command_not_found"]);
  assert.deepEqual(shown, ["idle Deploy", "running 0", "removed"]);
  assert.equal(key.refusal, "command_not_found");
  // A later list that names the command again returns the key to idle.
  listing.update([{ id: COMMAND_ID, title: "Deploy", refusal: null }]);
  key.render();
  assert.equal(shown.at(-1), "idle Deploy");
});

test("a press refused with command_not_found shows removed even before any list has succeeded", async () => {
  const { key, shown, runs, listing } = harness({ command_id: COMMAND_ID });
  key.press();
  runs()[0].finish(exit(failure("run", "command_not_found", 4)));
  await settled();
  assert.equal(shown.at(-1), "removed");
  // Only the command the press named is gone; no other is.
  assert.equal(listing.removed(OTHER_ID), false);
});

test("a key showing removed still shows its own run, with the run shown, and stays removed with it hidden", async () => {
  const listing = listingOf();
  const shownRun = harness({ command_id: COMMAND_ID }, { listing });
  assert.deepEqual(shownRun.shown, ["removed"]);
  shownRun.key.press();
  assert.equal(shownRun.shown.at(-1), "running 0");
  const hidden = harness({ command_id: COMMAND_ID, show_run: false }, { listing });
  hidden.key.press();
  assert.deepEqual(hidden.shown, ["removed"]);
});

test("a refusal other than command_not_found leaves the key idle with its title", async () => {
  const { key, shown, runs, listing } = harness({ command_id: COMMAND_ID }, { listing: listingOf([COMMAND_ID, "Deploy"]) });
  key.press();
  runs()[0].finish(exit(failure("run", "command_disabled", 6)));
  await settled();
  assert.equal(shown.at(-1), "idle Deploy");
  assert.equal(listing.removed(COMMAND_ID), false);
});

test("a refusal that comes while a list runs outlives that list, and the next list settles it", () => {
  const listing = listingOf([COMMAND_ID, "Deploy"]);
  const since = listing.begin();
  listing.refuse(COMMAND_ID);
  // The list began before the press and still names the command: it answers for its start.
  listing.update([{ id: COMMAND_ID, title: "Deploy", refusal: null }], since);
  assert.equal(listing.removed(COMMAND_ID), true);
  // A list begun after the refusal decides by what it names.
  listing.update([{ id: COMMAND_ID, title: "Deploy", refusal: null }], listing.begin());
  assert.equal(listing.removed(COMMAND_ID), false);
  assert.equal(listing.title(COMMAND_ID), "Deploy");
});

import assert from "node:assert/strict";
import { after, test } from "node:test";
import { STATES, image } from "../dev.overcoil.streamdeck.sdPlugin/bin/images.mjs";
import { argv, invoke as invokeTool } from "../dev.overcoil.streamdeck.sdPlugin/bin/overcoil.mjs";
import { CHECK_MS, readArguments, start } from "../dev.overcoil.streamdeck.sdPlugin/bin/plugin.mjs";
import { COMMAND_ID, FAKE_TOOL, OTHER_ID, deckServer, failure, result, scenario, stateEvent, until } from "./support.mjs";

const servers = [];
// Every plugin a test starts is stopped at the end, so one whose test failed before stopping it
// leaves no timer to keep the run alive.
const plugins = [];
after(() => {
  plugins.forEach((plugin) => plugin.stop());
  servers.forEach((server) => server.close());
});

async function connected(name, scenarios, options = {}) {
  const log = scenario(name, scenarios);
  const deck = deckServer();
  servers.push(deck);
  const port = await deck.listen();
  const plugin = start({
    args: ["-port", String(port), "-pluginUUID", "plugin-uuid", "-registerEvent", "registerPlugin", "-info", "{}"],
    tool: FAKE_TOOL,
    ...options,
  });
  plugins.push(plugin);
  await until(() => deck.received.length > 0, "registration");
  return { deck, plugin, log };
}

const stateOf = new Map([
  ...STATES.map((state) => [image(state), state]),
  ...["Deploy", "Backup"].map((title) => [image("idle", { title }), `idle ${title}`]),
]);
const images = (deck, context = null) =>
  deck.received
    .filter((m) => m.event === "setImage" && (context === null || m.context === context))
    .map((m) => stateOf.get(m.payload.image) ?? m.payload.image);
const listed = (...items) => ({
  lines: [
    result({
      command: "list",
      result: { items: items.map(([id, title]) => ({ id, name: "n", authored: { title, risk: "low" }, key_refusal: null })), next_cursor: null },
    }),
  ],
  exit: 0,
});
const appear = (deck, context, settings) =>
  deck.send({ event: "willAppear", action: "dev.overcoil.streamdeck.run", context, device: "d", payload: { settings } });

// Timers that fire only when the test says, so the plugin's periodic check runs on demand.
function manualTimers() {
  const pending = new Map();
  let next = 1;
  const add = (fn, ms, every) => {
    pending.set(next, { fn, ms, every });
    return next++;
  };
  return {
    setTimeout: (fn, ms) => add(fn, ms, false),
    setInterval: (fn, ms) => add(fn, ms, true),
    clearTimeout: (id) => pending.delete(id),
    clearInterval: (id) => pending.delete(id),
    now: () => 0,
    // Fires every interval of `ms`, once.
    fire(ms) {
      for (const timer of [...pending.values()]) if (timer.every && timer.ms === ms) timer.fn();
    },
    intervals: () => [...pending.values()].filter((timer) => timer.every).map((timer) => timer.ms),
  };
}

test("Stream Deck's four arguments are read, and a missing one is refused", () => {
  assert.deepEqual(readArguments(["-port", "1", "-pluginUUID", "u", "-registerEvent", "r", "-info", "{}"]), {
    port: "1",
    pluginUUID: "u",
    registerEvent: "r",
    info: "{}",
  });
  assert.throws(() => readArguments(["-port", "1"]));
});

test("the plugin registers, records a key as it appears and shows a pressed run on it", async () => {
  const { deck, plugin, log } = await connected("press", {
    [`key record ${COMMAND_ID}`]: { lines: [result({ command: "key record" })], exit: 0 },
    [`run ${COMMAND_ID} --follow`]: {
      lines: [stateEvent("awaiting_confirmation"), stateEvent("running"), result({ command: "run", state: "succeeded" })],
      exit: 0,
    },
    list: listed([COMMAND_ID, "Deploy"]),
  });
  assert.deepEqual(deck.received[0], { event: "registerPlugin", uuid: "plugin-uuid" });
  const settings = { command_id: COMMAND_ID };
  appear(deck, "k1x", settings);
  await until(() => images(deck).includes("idle Deploy"), "the key named by its command");
  await until(() => log.entries().length === 2, "the key record and the list");
  assert.deepEqual(
    log.entries().map((entry) => entry.args).sort(),
    [argv.list(null), argv.record(COMMAND_ID)].sort(),
  );
  deck.send({ event: "keyDown", action: "dev.overcoil.streamdeck.run", context: "k1x", device: "d", payload: { settings } });
  await until(() => images(deck).includes("done"), "the done image");
  assert.deepEqual(images(deck), ["idle", "idle Deploy", "running", "touch_id", "running", "done"]);
  assert.deepEqual(log.entries().at(-1).args, argv.run(COMMAND_ID));
  plugin.stop();
});

test("key settings get their view from the plugin, with the command list", async () => {
  const items = [{ id: COMMAND_ID, name: "n", authored: { title: "Deploy", risk: "low" }, key_refusal: null }];
  const { deck, plugin } = await connected("inspector", {
    [`key record ${COMMAND_ID}`]: { lines: [result({ command: "key record" })], exit: 0 },
    list: { lines: [result({ command: "list", result: { items, next_cursor: null } })], exit: 0 },
  });
  const settings = { command_id: COMMAND_ID };
  deck.send({ event: "willAppear", action: "dev.overcoil.streamdeck.run", context: "k1x", device: "d", payload: { settings } });
  deck.send({ event: "propertyInspectorDidAppear", action: "dev.overcoil.streamdeck.run", context: "k1x", device: "d" });
  await until(() => deck.received.some((m) => m.event === "sendToPropertyInspector"), "the view");
  const view = deck.received.find((m) => m.event === "sendToPropertyInspector");
  assert.equal(view.context, "k1x");
  assert.equal(view.payload.type, "view");
  assert.equal(view.payload.subtitle, "Connected to Overcoil on this Mac");
  assert.deepEqual(view.payload.command.options, [{ id: COMMAND_ID, text: "Deploy", disabled: false }]);
  assert.equal(view.payload.command.selected, COMMAND_ID);
  plugin.stop();
});

test("connecting from key settings asks Overcoil and shows the request's pairing code", async () => {
  const enrolled = {
    enrollment_id: "enr_01jd0000000000000000000000",
    principal_id: "prn_01jd0000000000000000000000",
    pairing_code: "7KQ2-M9XD",
    expires_at: "2026-12-02T10:00:00.000Z",
    state: "pending",
    proposed_capabilities: ["catalogue.read", "runs.request", "runs.observe_own", "keys.record"],
  };
  const { deck, plugin, log } = await connected("connect", {
    "client enroll --kind stream_deck --name stream-deck": {
      lines: [result({ command: "client enroll", exit: 7, result: enrolled })],
      exit: 7,
    },
    list: { lines: [failure("list", "enrollment_pending", 7)], exit: 7 },
  });
  deck.send({ event: "sendToPlugin", action: "dev.overcoil.streamdeck.run", context: "k1x", payload: { type: "connect" } });
  await until(() => deck.received.some((m) => m.event === "sendToPropertyInspector"), "the view");
  const view = deck.received.find((m) => m.event === "sendToPropertyInspector").payload;
  assert.equal(view.subtitle, "Waiting for you on the Mac");
  assert.equal(view.waiting.code, "7KQ2-M9XD");
  assert.deepEqual(log.entries().map((entry) => entry.args), [argv.enroll(), argv.list(null)]);
  plugin.stop();
});

test("a refused press reaches key settings that are open", async () => {
  const { deck, plugin } = await connected("refused", {
    [`key record ${COMMAND_ID}`]: { lines: [result({ command: "key record" })], exit: 0 },
    [`run ${COMMAND_ID} --follow`]: { lines: [failure("run", "not_approved", 6)], exit: 6 },
    list: { lines: [result({ command: "list", result: { items: [], next_cursor: null } })], exit: 0 },
  });
  const settings = { command_id: COMMAND_ID };
  deck.send({ event: "willAppear", action: "dev.overcoil.streamdeck.run", context: "k1x", device: "d", payload: { settings } });
  deck.send({ event: "propertyInspectorDidAppear", action: "dev.overcoil.streamdeck.run", context: "k1x", device: "d" });
  await until(() => deck.received.some((m) => m.event === "sendToPropertyInspector"), "the first view");
  deck.send({ event: "keyDown", action: "dev.overcoil.streamdeck.run", context: "k1x", device: "d", payload: { settings } });
  await until(() => deck.received.filter((m) => m.event === "sendToPropertyInspector").length === 2, "the second view");
  assert.deepEqual(deck.received.filter((m) => m.event === "showAlert"), [{ event: "showAlert", context: "k1x" }]);
  const view = deck.received.filter((m) => m.event === "sendToPropertyInspector").at(-1).payload;
  assert.equal(view.refusal, "The last press didn’t run: it waits for your approval on the Mac.");
  plugin.stop();
});

test("a press of a command that asks for Touch ID shows it at once and holds it while the run waits", async () => {
  // The tool opens `run --follow` with the state run.request answered with, then waits with the
  // run, as it does while the person hasn't answered on the Mac.
  const { deck, plugin } = await connected("touch-id", {
    [`key record ${COMMAND_ID}`]: { lines: [result({ command: "key record" })], exit: 0 },
    [`run ${COMMAND_ID} --follow`]: { lines: [stateEvent("awaiting_confirmation")], hold: true },
    list: listed([COMMAND_ID, "Deploy"]),
  });
  const settings = { command_id: COMMAND_ID };
  appear(deck, "k1x", settings);
  await until(() => images(deck).includes("idle Deploy"), "the idle key");
  deck.send({ event: "keyDown", action: "dev.overcoil.streamdeck.run", context: "k1x", device: "d", payload: { settings } });
  await until(() => images(deck).includes("touch_id"), "the Touch ID image");
  assert.deepEqual(images(deck).slice(-2), ["running", "touch_id"]);
  // No running time counts on while the run waits for the person.
  const key = plugin.keys.get("k1x");
  assert.equal(key.phase, "touch_id");
  assert.equal(key.ticker, null);
  plugin.stop();
});

test("every key in view shows that Overcoil isn't connected at the next check after a disconnect", async () => {
  const timers = manualTimers();
  const records = (id) => ({ [`key record ${id}`]: { lines: [result({ command: "key record" })], exit: 0 } });
  const { deck, plugin } = await connected(
    "revoked",
    { ...records(COMMAND_ID), ...records(OTHER_ID), list: listed([COMMAND_ID, "Deploy"], [OTHER_ID, "Backup"]) },
    { timers },
  );
  appear(deck, "k1x", { command_id: COMMAND_ID });
  appear(deck, "k2x", { command_id: OTHER_ID });
  await until(
    () => images(deck, "k1x").includes("idle Deploy") && images(deck, "k2x").includes("idle Backup"),
    "both keys named",
  );
  // The plugin checks once a minute, and only then: a key appearing asks for one more list.
  assert.deepEqual(timers.intervals(), [CHECK_MS]);
  // The person disconnects the plugin in Overcoil; no key is pressed.
  scenario("revoked-after", { list: { lines: [failure("list", "client_revoked", 6)], exit: 6 } });
  timers.fire(CHECK_MS);
  await until(
    () => images(deck, "k1x").at(-1) === "disconnected" && images(deck, "k2x").at(-1) === "disconnected",
    "both keys not connected",
  );
  // Connected again, the next check returns them to idle, each named again.
  scenario("revoked-reconnected", { list: listed([COMMAND_ID, "Deploy"], [OTHER_ID, "Backup"]) });
  timers.fire(CHECK_MS);
  await until(
    () => images(deck, "k1x").at(-1) === "idle Deploy" && images(deck, "k2x").at(-1) === "idle Backup",
    "both keys idle again",
  );
  plugin.stop();
  assert.deepEqual(timers.intervals(), []);
});

test("with no key in view the periodic check asks nothing of Overcoil", async () => {
  const timers = manualTimers();
  const asked = [];
  const invoke = (tool, args, handlers) => {
    asked.push(args);
    return invokeTool(tool, args, handlers);
  };
  const { plugin } = await connected("no-keys", { list: listed() }, { timers, invoke });
  timers.fire(CHECK_MS);
  assert.deepEqual(asked, []);
  plugin.stop();
});

test("a key the person titled in Stream Deck draws no command title", async () => {
  const { deck, plugin } = await connected("titled", {
    [`key record ${COMMAND_ID}`]: { lines: [result({ command: "key record" })], exit: 0 },
    list: listed([COMMAND_ID, "Deploy"]),
  });
  appear(deck, "k1x", { command_id: COMMAND_ID });
  await until(() => images(deck).includes("idle Deploy"), "the key named by its command");
  deck.send({
    event: "titleParametersDidChange",
    action: "dev.overcoil.streamdeck.run",
    context: "k1x",
    device: "d",
    payload: { settings: { command_id: COMMAND_ID }, title: "Ship it", titleParameters: { showTitle: true } },
  });
  await until(() => images(deck).at(-1) === "idle", "the bare idle image");
  plugin.stop();
});

test("a key whose command drops out of the list shows it removed, never for a failed list, and idle when it returns", async () => {
  const timers = manualTimers();
  const records = (id) => ({ [`key record ${id}`]: { lines: [result({ command: "key record" })], exit: 0 } });
  const { deck, plugin } = await connected(
    "removed",
    { ...records(COMMAND_ID), ...records(OTHER_ID), list: listed([COMMAND_ID, "Deploy"], [OTHER_ID, "Backup"]) },
    { timers },
  );
  appear(deck, "k1x", { command_id: COMMAND_ID });
  appear(deck, "k2x", { command_id: OTHER_ID });
  await until(
    () => images(deck, "k1x").includes("idle Deploy") && images(deck, "k2x").includes("idle Backup"),
    "both keys named",
  );
  // Deploy's file stops listing stream_deck: the next check leaves it out, and only its key shows it.
  scenario("removed-gone", { list: listed([OTHER_ID, "Backup"]) });
  timers.fire(CHECK_MS);
  await until(() => images(deck, "k1x").at(-1) === "removed", "the removed key");
  assert.equal(images(deck, "k2x").at(-1), "idle Backup");
  // Overcoil stops answering: a failed list says nothing of which commands exist, so no key
  // turns removed, and every key says Overcoil isn't connected.
  scenario("removed-outage", { list: { lines: [failure("list", "runtime_unavailable", 3)], exit: 3 } });
  timers.fire(CHECK_MS);
  await until(
    () => images(deck, "k1x").at(-1) === "disconnected" && images(deck, "k2x").at(-1) === "disconnected",
    "both keys not connected",
  );
  // A list that fails without saying the plugin is disconnected changes nothing either.
  scenario("removed-internal", { list: { lines: [failure("list", "internal", 1)], exit: 1 } });
  const before = images(deck).length;
  timers.fire(CHECK_MS);
  await until(() => plugin.connection.reason === null, "the answer");
  await until(
    () => images(deck, "k1x").at(-1) === "removed" && images(deck, "k2x").at(-1) === "idle Backup",
    "the faces the last successful list left",
  );
  assert.ok(!images(deck).slice(before).includes("idle Deploy"));
  // The command comes back, and its key is idle with its title again.
  scenario("removed-back", { list: listed([COMMAND_ID, "Deploy"], [OTHER_ID, "Backup"]) });
  timers.fire(CHECK_MS);
  await until(() => images(deck, "k1x").at(-1) === "idle Deploy", "the key idle again");
  assert.equal(images(deck, "k2x").at(-1), "idle Backup");
  plugin.stop();
});

test("a press refused with command_not_found shows the alert, then removed on every key naming the command", async () => {
  const timers = manualTimers();
  const { deck, plugin } = await connected(
    "not-found",
    {
      [`key record ${COMMAND_ID}`]: { lines: [result({ command: "key record" })], exit: 0 },
      [`run ${COMMAND_ID} --follow`]: { lines: [failure("run", "command_not_found", 4)], exit: 4 },
      list: listed([COMMAND_ID, "Deploy"]),
    },
    { timers },
  );
  const settings = { command_id: COMMAND_ID };
  appear(deck, "k1x", settings);
  appear(deck, "k2x", settings);
  await until(
    () => images(deck, "k1x").includes("idle Deploy") && images(deck, "k2x").includes("idle Deploy"),
    "both keys named",
  );
  deck.send({ event: "keyDown", action: "dev.overcoil.streamdeck.run", context: "k1x", device: "d", payload: { settings } });
  await until(
    () => images(deck, "k1x").at(-1) === "removed" && images(deck, "k2x").at(-1) === "removed",
    "both keys removed",
  );
  assert.deepEqual(deck.received.filter((m) => m.event === "showAlert"), [{ event: "showAlert", context: "k1x" }]);
  plugin.stop();
});

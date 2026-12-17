import assert from "node:assert/strict";
import { userInfo } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { argv, invoke, listCommands, toolPath } from "../dev.overcoil.streamdeck.sdPlugin/bin/overcoil.mjs";
import { COMMAND_ID, FAKE_TOOL, OTHER_ID, failure, outputEvent, result, scenario, stateEvent, until } from "./support.mjs";

test("every invocation names the stream-deck principal, schema 1 and JSON mode first", () => {
  const global = ["--json", "--schema", "1", "--client", "stream-deck"];
  assert.deepEqual(argv.run(COMMAND_ID), [...global, "run", COMMAND_ID, "--follow"]);
  assert.deepEqual(argv.record(COMMAND_ID), [...global, "key", "record", COMMAND_ID]);
  assert.deepEqual(argv.list(null), [...global, "list"]);
  assert.deepEqual(argv.list("c1x"), [...global, "list", "--cursor", "c1x"]);
  assert.deepEqual(argv.enroll(), [...global, "client", "enroll", "--kind", "stream_deck", "--name", "stream-deck"]);
});

test("a run never passes --open or --show, which need app.open", () => {
  assert.ok(!argv.run(COMMAND_ID).includes("--open"));
  assert.ok(!argv.run(COMMAND_ID).includes("--show"));
});

test("the tool is found from the user database, never from HOME", () => {
  const saved = process.env.HOME;
  process.env.HOME = "/nonexistent-home-for-the-plugin";
  try {
    assert.equal(toolPath(), join(userInfo().homedir, ".local", "bin", "overcoil"));
  } finally {
    process.env.HOME = saved;
  }
});

test("a followed run reports its states and its final document, and drops its output", async () => {
  const log = scenario("follow", {
    [`run ${COMMAND_ID} --follow`]: {
      lines: [
        stateEvent("requested"),
        outputEvent("the value nobody should keep"),
        stateEvent("awaiting_confirmation"),
        stateEvent("running"),
        "not json at all",
        result({ command: "run", state: "succeeded", runId: "run_01jd0000000000000000000000" }),
      ],
      exit: 0,
    },
  });
  const states = [];
  const done = await invoke(FAKE_TOOL, argv.run(COMMAND_ID), { onState: (data) => states.push(data) }).done;
  assert.deepEqual(states.map((data) => data.state), ["requested", "awaiting_confirmation", "running"]);
  assert.equal(done.exitCode, 0);
  assert.equal(done.document.state, "succeeded");
  assert.ok(!JSON.stringify({ states, done }).includes("the value nobody should keep"));
  assert.deepEqual(log.entries()[0].args, argv.run(COMMAND_ID));
});

test("stopping a followed run sends SIGTERM, never the interrupt that cancels it", async () => {
  const log = scenario("stop", { [`run ${COMMAND_ID} --follow`]: { lines: [stateEvent("running")], hold: true } });
  const states = [];
  const handle = invoke(FAKE_TOOL, argv.run(COMMAND_ID), { onState: (data) => states.push(data.state) });
  await until(() => states.length === 1, "the running state");
  handle.stop();
  const done = await handle.done;
  assert.equal(done.document, null);
  assert.deepEqual(log.entries().filter((entry) => entry.signal).map((entry) => entry.signal), ["SIGTERM"]);
});

test("a missing tool is reported as a spawn error, not a crash", async () => {
  const done = await invoke("/nonexistent/overcoil", argv.list(null)).done;
  assert.equal(done.spawnError, "ENOENT");
  assert.equal(done.document, null);
});

test("listing follows every page and keeps each command's key refusal", async () => {
  const entry = (id, title, refusal) => ({ id, name: "n", authored: { title, risk: "low" }, key_refusal: refusal });
  scenario("list", {
    list: { lines: [result({ command: "list", result: { items: [entry(COMMAND_ID, "First", null)], next_cursor: "page2" } })], exit: 0 },
    "list --cursor page2": {
      lines: [
        result({
          command: "list",
          result: {
            items: [
              { id: null, name: null, authored: null, key_refusal: null },
              entry(OTHER_ID, "Second", { reason: "inputs", parameters: ["repo"] }),
            ],
            next_cursor: null,
          },
        }),
      ],
      exit: 0,
    },
  });
  const { commands } = await listCommands(FAKE_TOOL);
  assert.deepEqual(commands, [
    { id: COMMAND_ID, title: "First", refusal: null },
    { id: OTHER_ID, title: "Second", refusal: { reason: "inputs", parameters: ["repo"] } },
  ]);
});

test("a refused list reports no commands and the refusal", async () => {
  scenario("list-refused", { list: { lines: [failure("list", "client_not_enrolled", 6)], exit: 6 } });
  const { result: refused, commands } = await listCommands(FAKE_TOOL);
  assert.equal(commands, null);
  assert.equal(refused.document.error.code, "client_not_enrolled");
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { SPRING } from "../dev.overcoil.streamdeck.sdPlugin/bin/images.mjs";
import { settingsView } from "../dev.overcoil.streamdeck.sdPlugin/bin/settings.mjs";
import { SOURCE } from "../scripts/assemble.mjs";
import { SETTINGS, refusedPress } from "../dev.overcoil.streamdeck.sdPlugin/bin/words.mjs";
import { COMMAND_ID, OTHER_ID } from "./support.mjs";

const SERVICE_ID = "0f1e2d3c-4b5a-4968-8776-655443322110";
const commands = [
  { id: COMMAND_ID, title: "Fetch Slack feedback", refusal: null },
  { id: OTHER_ID, title: "Deploy", refusal: { reason: "inputs", parameters: ["repo", "branch"] } },
  { id: SERVICE_ID, title: "Watch the queue", refusal: { reason: "service", parameters: [] } },
];
const view = (overrides) =>
  settingsView({
    reason: null,
    commands,
    settings: { commandId: COMMAND_ID, showRun: true },
    refusal: null,
    pairingCode: null,
    ...overrides,
  });

test("connected, key settings offer the listed commands and show those a key can't take, unchoosable, with why", () => {
  const shown = view({});
  assert.equal(shown.title, "Overcoil · Run command");
  assert.equal(shown.connected, true);
  assert.equal(shown.subtitle, "Connected to Overcoil on this Mac");
  assert.deepEqual(shown.command, {
    label: "Command",
    placeholder: SETTINGS.choose,
    selected: COMMAND_ID,
    options: [
      { id: COMMAND_ID, text: "Fetch Slack feedback", disabled: false },
      { id: OTHER_ID, text: "Deploy · Needs inputs a key can’t give: repo, branch", disabled: true },
      { id: SERVICE_ID, text: "Watch the queue · A service can’t run from a key", disabled: true },
    ],
    line: null,
  });
  assert.deepEqual(shown.showRun, {
    title: "Show the run on the key",
    detail: "Running, done or failed, then back after 10s",
    on: true,
  });
  assert.equal(shown.note, "Commands run right away unless they need your approval or Touch ID in Overcoil.");
  assert.equal(shown.refusal, null);
  assert.equal(shown.connect, null);
  assert.equal(shown.waiting, null);
});

test("a key's command that is no longer listed, or that a key can't take, says so under the menu", () => {
  const gone = view({ settings: { commandId: "11111111-2222-4333-8444-555555555555", showRun: false } });
  assert.equal(gone.command.selected, "");
  assert.equal(gone.command.line, "This command is no longer on Stream Deck.");
  assert.equal(gone.showRun.on, false);
  const inputs = view({ settings: { commandId: OTHER_ID, showRun: true } });
  assert.equal(inputs.command.line, "Needs inputs a key can’t give: repo, branch");
  assert.equal(view({ settings: { commandId: null, showRun: true } }).command.line, null);
});

test("with no command on Stream Deck, key settings say how to put one there", () => {
  const empty = view({ commands: [] });
  assert.equal(empty.command, null);
  assert.equal(empty.empty, "No command has a Stream Deck button yet. Turn one on in Overcoil’s Commands.");
});

test("a refused press is said with its reason", () => {
  assert.equal(view({ refusal: "not_approved" }).refusal, "The last press didn’t run: it waits for your approval on the Mac.");
  const reasons = {
    command_disabled: "the command is turned off",
    command_not_found: "it is no longer on Stream Deck",
    confirmation_declined: "you declined it on the Mac",
    confirmation_expired: "Touch ID wasn’t given in time",
    rejected: "Overcoil refused it",
    internal: "Overcoil refused it",
  };
  for (const [reason, why] of Object.entries(reasons)) {
    assert.equal(refusedPress(reason), `The last press didn’t run: ${why}.`, reason);
  }
});

test("not connected, key settings offer to connect and say who approves it", () => {
  for (const reason of ["client_not_enrolled", "client_revoked", "enrollment_rejected", "enrollment_expired", "authentication_failed"]) {
    const shown = view({ reason });
    assert.equal(shown.connected, false, reason);
    assert.equal(shown.subtitle, "Not connected to Overcoil", reason);
    assert.deepEqual(shown.connect, { label: "Connect", note: "Overcoil asks you to approve the connection on this Mac." });
    assert.equal(shown.command, null);
    assert.equal(shown.showRun, null);
    assert.equal(shown.note, null);
  }
});

test("while the plugin's own request waits, key settings show its pairing code", () => {
  const shown = view({ reason: "enrollment_pending", pairingCode: "7KQ2-M9XD" });
  assert.equal(shown.subtitle, "Waiting for you on the Mac");
  assert.deepEqual(shown.waiting, { code: "7KQ2-M9XD", note: "Connect there if Overcoil shows this code." });
  assert.equal(shown.connect, null);
  assert.equal(view({ reason: "enrollment_pending" }).waiting.code, null);
});

test("when connecting can't help, key settings say why and offer nothing", () => {
  const lines = {
    runtime_unavailable: "Overcoil isn’t responding on this Mac",
    tool_missing: "Overcoil isn’t installed on this Mac",
    unsupported_schema: "This plugin is older than Overcoil. Update it from Overcoil’s Connections.",
  };
  for (const [reason, line] of Object.entries(lines)) {
    const shown = view({ reason });
    assert.equal(shown.subtitle, line, reason);
    assert.equal(shown.connect, null);
    assert.equal(shown.command, null);
    assert.equal(shown.note, null);
  }
});

test("key settings put the brand's bare coil at 16 with the spring 6 before the title", () => {
  const page = readFileSync(join(SOURCE, "ui", "key.html"), "utf8");
  const row = page.match(/<div class="brand">\s*<span id="brand-mark" class="brand-mark" aria-hidden="true">(.*?)<\/span>\s*<div id="title" class="title"><\/div>/s);
  assert.ok(row !== null, "the mark comes directly before the title");
  const svg = row[1];
  assert.match(svg, /<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2\.6" stroke-linecap="round">/);
  // The back segments first in the ink at 40%, then the front ones over them in the ink itself.
  const paths = [...svg.matchAll(/<path d="([^"]+)"( stroke-opacity="0\.4")? \/>/g)].map((match) => [match[1], match[2] !== undefined]);
  assert.deepEqual(paths, [...SPRING.back.map((d) => [d, true]), ...SPRING.front.map((d) => [d, false])]);
  assert.match(page, /\.brand \{ display: flex; align-items: center; gap: 6px; \}/);
  assert.match(page, /\.brand-mark \{ display: flex; flex-shrink: 0; color: var\(--ink\); \}/);
  assert.match(page, /\.brand-mark svg \{ width: 16px; height: 16px; \}/);
  // The coil stands bare: no tile behind it, so nothing the mark wears gives it a border, a
  // background or a radius.
  const rules = [...page.matchAll(/\.brand-mark[^{]*\{([^}]*)\}/g)].map((match) => match[1]);
  assert.equal(rules.length, 2);
  for (const rule of rules) assert.doesNotMatch(rule, /border|background|radius|padding/);
  assert.doesNotMatch(page, /brand-tile/);
});

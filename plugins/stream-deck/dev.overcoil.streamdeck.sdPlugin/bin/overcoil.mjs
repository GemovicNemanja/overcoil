// How the plugin reaches Overcoil: the command-line tool, started without a shell, as the
// principal named stream-deck. The tool owns the credential file, the socket checks, version
// negotiation and the retry while the runtime starts, so the plugin implements none of them and
// never holds a key.

import { spawn } from "node:child_process";
import { userInfo } from "node:os";
import { join } from "node:path";

export const CLIENT = "stream-deck";

// A run's output can arrive as one long event line; past this bound the plugin stops reading
// rather than hold it.
export const LINE_BOUND = 16 * 1024 * 1024;

// os.homedir() prefers $HOME, which an inherited environment can point anywhere; userInfo() reads
// the user database, as the runtime and the tool resolve the home folder.
export function toolPath(home = userInfo().homedir) {
  return join(home, ".local", "bin", "overcoil");
}

const GLOBAL = ["--json", "--schema", "1", "--client", CLIENT];

export const argv = {
  list: (cursor) => [...GLOBAL, "list", ...(cursor ? ["--cursor", cursor] : [])],
  run: (commandId) => [...GLOBAL, "run", commandId, "--follow"],
  record: (commandId) => [...GLOBAL, "key", "record", commandId],
  enroll: () => [...GLOBAL, "client", "enroll", "--kind", "stream_deck", "--name", CLIENT],
};

function parse(line) {
  try {
    const doc = JSON.parse(line);
    return doc !== null && typeof doc === "object" && doc.overcoil_cli === 1 ? doc : null;
  } catch {
    return null;
  }
}

// Starts the tool once. onState receives each run.state event's data; run.output events are
// parsed only to be dropped, so no output is kept, logged or shown. stderr is not part of the
// tool's contract and is never read.
export function invoke(tool, args, { onState = () => {} } = {}) {
  const child = spawn(tool, args, { stdio: ["ignore", "pipe", "ignore"], shell: false });
  let pending = "";
  let last = null;
  const done = new Promise((resolve) => {
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      pending += chunk;
      let end;
      while ((end = pending.indexOf("\n")) >= 0) {
        const doc = parse(pending.slice(0, end));
        pending = pending.slice(end + 1);
        if (doc === null) continue;
        if (doc.type === "event" && doc.event === "run.state") onState(doc.data);
        else if (doc.type === "result") last = doc;
      }
      if (pending.length > LINE_BOUND) {
        pending = "";
        stop();
      }
    });
    child.on("error", (error) => resolve({ exitCode: null, document: null, spawnError: error.code }));
    child.on("close", (code) => resolve({ exitCode: code, document: last, spawnError: null }));
  });
  // SIGTERM, never SIGINT: the tool answers an interrupt of `run --follow` by cancelling the run,
  // and a plugin that stops watching must leave the run alone.
  function stop() {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
  }
  return { done, stop };
}

// Every page of `list`, each entry reduced to what key settings show.
export async function listCommands(tool, run = invoke) {
  const commands = [];
  let cursor = null;
  for (;;) {
    const result = await run(tool, argv.list(cursor)).done;
    const doc = result.document;
    if (result.spawnError !== null || doc === null || !doc.ok) return { result, commands: null };
    for (const entry of doc.result.items) {
      if (entry.id === null) continue;
      commands.push({ id: entry.id, title: entry.authored?.title ?? entry.name, refusal: entry.key_refusal ?? null });
    }
    cursor = doc.result.next_cursor;
    if (cursor === null) return { result, commands };
  }
}

// Documents in the shapes of spec/protocol/cli-output.schema.json, a scratch folder per test, and
// a minimal WebSocket server standing in for Stream Deck.

import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
export const FAKE_TOOL = join(HERE, "fake-overcoil.mjs");
// The repository's target/tmp, which git ignores; each scratch folder goes when the test process ends.
const SCRATCH = join(HERE, "..", "..", "..", "target", "tmp");
export const RUN_ID = "run_01jd0000000000000000000000";
export const COMMAND_ID = "3f9c2a71-5b6e-4d08-9a1c-7e2f4b8d6c05";
export const OTHER_ID = "8730cfc7-f70a-4e48-b37f-bff7d321c5e0";

export function result({ command, ok = true, exit = 0, state = null, result = null, error = null, runId = null }) {
  return {
    overcoil_cli: 1,
    type: "result",
    command,
    ok,
    exit_code: exit,
    state,
    request_id: null,
    deduplicated: null,
    run_id: runId,
    result: ok ? result : null,
    error,
    next_step: null,
  };
}

export function failure(command, code, exit) {
  return result({ command, ok: false, exit, error: { code, message: code, field: null, details: {} } });
}

export function stateEvent(state) {
  return {
    overcoil_cli: 1,
    type: "event",
    event: "run.state",
    data: { run_id: RUN_ID, command_id: COMMAND_ID, state, at: "2026-11-24T09:00:00.000Z", rejection: null },
  };
}

export function outputEvent(text) {
  return { overcoil_cli: 1, type: "event", event: "run.output", data: { run_id: RUN_ID, seq: 1, stream: "stdout", text } };
}

// Every scratch folder this process made, removed when it ends by one listener.
const scratchDirs = [];
process.on("exit", () => scratchDirs.forEach((dir) => rmSync(dir, { recursive: true, force: true })));

// A scratch folder named for the plugin and the test, so parallel tests never share one.
export function scenario(name, scenarios) {
  mkdirSync(SCRATCH, { recursive: true });
  const dir = mkdtempSync(join(SCRATCH, `stream-deck-plugin-${name}-`));
  scratchDirs.push(dir);
  const file = join(dir, "scenario.json");
  const log = join(dir, "log.jsonl");
  writeFileSync(file, JSON.stringify(scenarios));
  writeFileSync(log, "");
  process.env.FAKE_OVERCOIL_SCENARIO = file;
  process.env.FAKE_OVERCOIL_LOG = log;
  return {
    entries: () =>
      existsSync(log)
        ? readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line))
        : [],
  };
}

// The bound only ends a wait for something that never happens, so it is one no passing test
// reaches, however slowly a busy machine starts the stand-in tool.
export async function until(predicate, what, bound = 60_000) {
  const started = Date.now();
  while (!predicate()) {
    if (Date.now() - started > bound) throw new Error(`timed out waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

// Text frames only, which is all the plugin's protocol uses. Client frames are masked (RFC 6455
// section 5.3); server frames are not.
export function deckServer() {
  const received = [];
  let client = null;
  const server = createServer();
  server.on("upgrade", (request, socket) => {
    const accept = createHash("sha1")
      .update(`${request.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest("base64");
    socket.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    client = socket;
    let buffer = Buffer.alloc(0);
    socket.on("data", (chunk) => {
      buffer = Buffer.concat([buffer, chunk]);
      for (;;) {
        if (buffer.length < 2) return;
        const opcode = buffer[0] & 0x0f;
        let length = buffer[1] & 0x7f;
        let offset = 2;
        if (length === 126) {
          if (buffer.length < 4) return;
          length = buffer.readUInt16BE(2);
          offset = 4;
        } else if (length === 127) {
          if (buffer.length < 10) return;
          length = Number(buffer.readBigUInt64BE(2));
          offset = 10;
        }
        if (buffer.length < offset + 4 + length) return;
        const mask = buffer.subarray(offset, offset + 4);
        const data = Buffer.from(buffer.subarray(offset + 4, offset + 4 + length));
        for (let i = 0; i < data.length; i++) data[i] ^= mask[i % 4];
        buffer = buffer.subarray(offset + 4 + length);
        if (opcode === 0x1) received.push(JSON.parse(data.toString("utf8")));
        if (opcode === 0x8) socket.end();
      }
    });
    socket.on("error", () => {});
  });
  return {
    received,
    listen: () => new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server.address().port))),
    send(message) {
      const data = Buffer.from(JSON.stringify(message), "utf8");
      const header =
        data.length < 126
          ? Buffer.from([0x81, data.length])
          : Buffer.from([0x81, 126, data.length >> 8, data.length & 0xff]);
      client.write(Buffer.concat([header, data]));
    },
    connected: () => client !== null,
    close: () => {
      client?.destroy();
      server.close();
    },
  };
}

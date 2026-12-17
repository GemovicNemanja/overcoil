// The plugin's entry point. Stream Deck starts it with Node.js and four arguments, -port,
// -pluginUUID, -registerEvent and -info; the plugin connects to that port, registers, and then
// handles the events of its one action. It uses Node's built-in WebSocket client and no package.

import { pathToFileURL } from "node:url";
import { image } from "./images.mjs";
import { Connection, Key, Listing, disconnection } from "./key.mjs";
import { argv, invoke as invokeTool, listCommands, toolPath } from "./overcoil.mjs";
import { settingsView } from "./settings.mjs";

// How often the plugin lists the commands while a key is in view, so its keys learn that Overcoil
// stopped answering as the plugin's principal, each command's current title, and which commands
// are gone, without a press.
export const CHECK_MS = 60_000;

export function readArguments(args) {
  const named = {};
  for (let i = 0; i + 1 < args.length; i += 2) named[args[i].replace(/^-+/, "")] = args[i + 1];
  for (const name of ["port", "pluginUUID", "registerEvent"]) {
    if (typeof named[name] !== "string") throw new Error(`Stream Deck passed no -${name}`);
  }
  return named;
}

const CLOCK = {
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (id) => clearTimeout(id),
  setInterval: (fn, ms) => setInterval(fn, ms),
  clearInterval: (id) => clearInterval(id),
  now: () => Date.now(),
};

export function start({
  args,
  tool = toolPath(),
  invoke = invokeTool,
  timers = CLOCK,
  WebSocketImpl = globalThis.WebSocket,
  log = () => {},
}) {
  const { port, pluginUUID, registerEvent } = readArguments(args);
  const socket = new WebSocketImpl(`ws://127.0.0.1:${port}`);
  const send = (message) => socket.send(JSON.stringify(message));
  const deck = {
    setImage: (context, state, drawn) => send({ event: "setImage", context, payload: { image: image(state, drawn) } }),
    showAlert: (context) => send({ event: "showAlert", context }),
    toInspector: (context, payload) => send({ event: "sendToPropertyInspector", context, payload }),
    log,
  };
  const recorded = new Set();
  const keys = new Map();
  // What the plugin's latest successful list named.
  const listing = new Listing();
  // The key settings pages open now, by their key's context.
  const inspecting = new Set();
  // The pairing code of the plugin's own connect request, while Overcoil says it is pending.
  let pairingCode = null;
  const connection = new Connection(() => {
    for (const key of keys.values()) key.render();
  });
  const keyOf = (context) => {
    let key = keys.get(context);
    if (key === undefined) {
      key = new Key({
        context,
        deck,
        tool,
        invoke,
        timers,
        recorded,
        connection,
        listing,
        // A press refused with command_not_found tells every key naming that command it is gone.
        onRefused: (refused) => {
          for (const each of keys.values()) each.render();
          if (inspecting.has(refused.context)) describe(refused.context);
        },
      });
      keys.set(context, key);
    }
    return key;
  };

  // Lists the commands: whether the plugin can act as its principal reaches every key, and so do
  // each command's title the idle keys show and which commands are gone. A list that fails
  // changes neither.
  async function list() {
    const since = listing.begin();
    const listed = await listCommands(tool, invoke);
    connection.report(listed.result);
    if (listed.commands !== null) {
      listing.update(listed.commands, since);
      for (const key of keys.values()) key.render();
    }
    return listed;
  }

  // One list at a time: a check asked for while one runs waits for it and runs once after it.
  let checking = false;
  let checkAgain = false;
  async function check() {
    if (checking) {
      checkAgain = true;
      return;
    }
    checking = true;
    try {
      const { result } = await list();
      log(`check: ${disconnection(result) ?? "connected"}`);
    } finally {
      checking = false;
      if (checkAgain) {
        checkAgain = false;
        check();
      }
    }
  }
  const checker = timers.setInterval(() => {
    if ([...keys.values()].some((key) => key.visible)) check();
  }, CHECK_MS);

  // Tells a key's settings page what to show (settings.mjs): whether the plugin is connected and
  // why not, the pairing code while its own request waits, the commands it may list with why a
  // key can't take each, and why the key's latest press didn't run.
  async function describe(context) {
    const { result, commands } = await list();
    const reason = commands !== null ? null : (disconnection(result) ?? result.document?.error?.code ?? null);
    if (reason !== "enrollment_pending") pairingCode = null;
    log(`list: ${reason ?? "ok"}`);
    const key = keyOf(context);
    deck.toInspector(
      context,
      settingsView({ reason, commands: commands ?? [], settings: key.settings, refusal: key.refusal, pairingCode }),
    );
  }

  async function connect(context) {
    const result = await invoke(tool, argv.enroll()).done;
    pairingCode = result.document?.result?.pairing_code ?? null;
    log(`connect: ${result.document?.error?.code ?? result.spawnError ?? "asked"}`);
    await describe(context);
  }

  socket.addEventListener("open", () => send({ event: registerEvent, uuid: pluginUUID }));
  socket.addEventListener("message", (message) => {
    let event;
    try {
      event = JSON.parse(message.data);
    } catch {
      return;
    }
    const { context, payload } = event;
    log(`event ${event.event}${context === undefined ? "" : ` ${context}`}`);
    switch (event.event) {
      case "willAppear":
        keyOf(context).appear(payload?.settings);
        check();
        break;
      case "titleParametersDidChange":
        keyOf(context).changeTitle(payload);
        break;
      case "willDisappear":
        keyOf(context).disappear();
        break;
      case "didReceiveSettings":
        keyOf(context).changeSettings(payload?.settings);
        if (inspecting.has(context)) describe(context);
        break;
      case "keyDown":
        keyOf(context).changeSettings(payload?.settings);
        keyOf(context).press();
        break;
      case "propertyInspectorDidAppear":
        inspecting.add(context);
        describe(context);
        break;
      case "propertyInspectorDidDisappear":
        inspecting.delete(context);
        break;
      case "sendToPlugin":
        if (payload?.type === "refresh") describe(context);
        else if (payload?.type === "connect") connect(context);
        break;
      default:
        break;
    }
  });
  return {
    socket,
    keys,
    connection,
    stop() {
      timers.clearInterval(checker);
      for (const key of keys.values()) key.stop();
      socket.close();
    },
  };
}

// Stream Deck starts this file; the tests import it. The plugin keeps no log: a log line could
// only repeat what Stream Deck and Overcoil already record, and must never hold a run's output.
if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const plugin = start({ args: process.argv.slice(2) });
  plugin.socket.addEventListener("close", () => {
    plugin.stop();
    process.exit(0);
  });
}

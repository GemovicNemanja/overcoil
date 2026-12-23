// One key: what it names, what it shows, and what a press does. Everything outside the key comes
// in through `deck` (Stream Deck's commands), `invoke` (the command-line tool), `connection`
// (whether the plugin's principal can act at all), `listing` (what the plugin's latest list named)
// and `timers` (the clock), so tests drive it without Stream Deck, the tool or time passing.

import { argv } from "./overcoil.mjs";
import { elapsed } from "./words.mjs";

// How long a key shows done or failed before it returns to idle.
export const SHOW_OUTCOME_MS = 10_000;
// How often a running key redraws the time since its press.
export const TICK_MS = 1_000;

// Errors that mean the plugin can't act as its principal at all, so its keys say Overcoil isn't
// connected rather than that a command was refused (spec/export/stream-deck.md, what a key shows).
export const DISCONNECTED = new Set([
  "runtime_unavailable",
  "unsupported_schema",
  "client_not_enrolled",
  "client_revoked",
  "authentication_failed",
  "enrollment_pending",
  "enrollment_rejected",
  "enrollment_expired",
]);

// Why one invocation of the tool says the plugin isn't connected: "tool_missing" when there is
// no tool at its path, the error's code for an error in DISCONNECTED, null when the tool acted
// as the principal (an answer, or any other refusal), and undefined when it said nothing.
export function disconnection(result) {
  if (result.spawnError !== null) return "tool_missing";
  const doc = result.document;
  if (doc === null) return undefined;
  const code = doc.error?.code ?? null;
  return code !== null && DISCONNECTED.has(code) ? code : null;
}

// Whether the plugin is connected, as the latest invocation that said so reports: undefined
// before any has, null when connected, and the reason otherwise. Every key draws from it.
export class Connection {
  constructor(onChange = () => {}) {
    this.reason = undefined;
    this.onChange = onChange;
  }

  report(result) {
    const reason = disconnection(result);
    if (reason === undefined || reason === this.reason) return;
    this.reason = reason;
    this.onChange(reason);
  }

  get disconnected() {
    return typeof this.reason === "string";
  }
}

// What the plugin's latest successful list named: each command's title by its ID, and the commands
// a press found gone. Only a list that succeeds says a command is gone, so before the first one,
// and while lists fail, no key shows its command as removed (spec/export/stream-deck.md, what a
// key shows): an outage never looks like deleted commands.
export class Listing {
  constructor() {
    this.titles = null;
    // Each command a press found gone, with when, counted in refusals.
    this.gone = new Map();
    this.refusals = 0;
  }

  // Marks a list's start. A list answers for the moment it began, so a refusal that comes while it
  // runs outlives it, and the next list settles that command.
  begin() {
    return this.refusals;
  }

  // A list that succeeded, every page of it, as listCommands gives it, begun at `since`.
  update(commands, since = this.refusals) {
    this.titles = new Map(commands.map((command) => [command.id, command.title]));
    for (const [id, at] of this.gone) if (at < since) this.gone.delete(id);
  }

  // A press refused with command_not_found: to the plugin's principal the command no longer
  // exists.
  refuse(commandId) {
    this.gone.set(commandId, this.refusals);
    this.refusals += 1;
  }

  title(commandId) {
    return this.titles?.get(commandId) ?? null;
  }

  removed(commandId) {
    return this.gone.has(commandId) || (this.titles !== null && !this.titles.has(commandId));
  }
}

export function stateOfRun(runState) {
  switch (runState) {
    case "awaiting_confirmation":
      return "touch_id";
    case "requested":
    case "queued":
    case "starting":
    case "running":
      return "running";
    default:
      return null;
  }
}

// What the key shows once the tool has exited, read from its one result document. A refusal's
// reason is its error's code, or the state a rejected run ended in.
export function outcome(result) {
  const reason = disconnection(result);
  if (typeof reason === "string") return { show: "disconnected", reason };
  const doc = result.document;
  if (doc === null) return { show: "refused", reason: null };
  if (doc.ok && doc.exit_code === 0 && doc.state === "succeeded") return { show: "done", reason: null };
  if (doc.ok && (doc.exit_code === 10 || doc.exit_code === 11)) return { show: "failed", reason: null };
  return { show: "refused", reason: doc.error?.code ?? doc.state ?? null };
}

// Whether the person gave the key a title of their own in the Stream Deck app, which Stream Deck
// draws over the image, from a titleParametersDidChange payload.
export function ownTitle(payload) {
  const title = payload?.title;
  return typeof title === "string" && title.trim().length > 0 && payload?.titleParameters?.showTitle !== false;
}

export function readSettings(settings) {
  const id = settings?.command_id;
  return {
    commandId: typeof id === "string" && id.length > 0 ? id : null,
    showRun: settings?.show_run !== false,
  };
}

export class Key {
  constructor({ context, deck, tool, invoke, timers, recorded, connection, listing = new Listing(), onRefused = () => {} }) {
    Object.assign(this, { context, deck, tool, invoke, timers, recorded, connection, listing, onRefused });
    this.settings = readSettings({});
    // Whether the person titled the key themselves, so its idle image names no command.
    this.titled = false;
    // The run this key's latest press started, while the plugin follows it.
    this.current = null;
    // What the key shows of that run: running, touch_id, done or failed; null for none.
    this.phase = null;
    this.pressedAt = 0;
    this.ticker = null;
    this.revert = null;
    this.visible = false;
    this.shown = null;
    // Why the latest press didn't run, until a press runs or the key names another command.
    this.refusal = null;
  }

  appear(settings) {
    this.visible = true;
    this.shown = null;
    this.changeSettings(settings);
  }

  changeSettings(settings) {
    const before = this.settings.commandId;
    this.settings = readSettings(settings);
    if (this.settings.commandId !== before) this.refusal = null;
    this.record();
    this.render();
  }

  // The runtime keeps every command a key has named, since being on a key counts as being on a
  // button when it decides whether a command needs approval; recording again is harmless, and the set only saves a process per appearance. An ID
  // joins the set when its record starts and leaves it if the record fails, so the next appearance
  // tries again.
  record() {
    const id = this.settings.commandId;
    if (id === null || this.recorded.has(id)) return;
    this.recorded.add(id);
    this.invoke(this.tool, argv.record(id)).done.then((result) => {
      this.connection.report(result);
      if (result.document?.ok) return;
      this.recorded.delete(id);
      this.deck.log(`key record failed: ${result.document?.error?.code ?? result.spawnError ?? "no result"}`);
    });
  }

  press() {
    const id = this.settings.commandId;
    if (id === null) {
      this.deck.showAlert(this.context);
      return;
    }
    // A press supersedes the run this key was showing: the key stops following it and leaves it
    // running.
    if (this.current !== null) this.current.stop();
    this.clearRevert();
    this.record();
    const handle = this.invoke(this.tool, argv.run(id), {
      onState: (data) => {
        const phase = stateOfRun(data.state);
        if (this.current === handle && phase !== null) this.enter(phase);
      },
    });
    this.current = handle;
    this.pressedAt = this.timers.now();
    this.enter("running");
    handle.done.then((result) => {
      this.connection.report(result);
      if (this.current !== handle) return;
      this.current = null;
      this.settle(outcome(result), id);
    });
  }

  // The command the press named is passed along, since the key's settings may name another by the
  // time the run ends.
  settle({ show, reason }, commandId) {
    this.deck.log(`run ended: ${show}${reason === null ? "" : ` ${reason}`}`);
    if (show === "refused") {
      this.refusal = reason;
      if (reason === "command_not_found") this.listing.refuse(commandId);
      this.enter(null);
      this.deck.showAlert(this.context);
      this.onRefused(this);
    } else if (show === "disconnected") {
      this.enter(null);
    } else {
      this.refusal = null;
      this.enter(show);
      this.revert = this.timers.setTimeout(() => {
        this.revert = null;
        this.enter(null);
      }, SHOW_OUTCOME_MS);
    }
  }

  enter(phase) {
    this.phase = phase;
    if (phase === "running" && this.ticker === null) {
      this.ticker = this.timers.setInterval(() => this.render(), TICK_MS);
    } else if (phase !== "running" && this.ticker !== null) {
      this.timers.clearInterval(this.ticker);
      this.ticker = null;
    }
    this.render();
  }

  // The state the key shows now: its run's, when it shows runs and has one to show; otherwise
  // that Overcoil isn't connected, that its command is gone, or idle.
  state() {
    if (this.phase !== null && this.settings.showRun) return this.phase;
    if (this.connection.disconnected) return "disconnected";
    const id = this.settings.commandId;
    return id !== null && this.listing.removed(id) ? "removed" : "idle";
  }

  render() {
    if (!this.visible) return;
    const state = this.state();
    const sincePress = state === "running" ? this.timers.now() - this.pressedAt : 0;
    const title = state === "idle" ? this.label() : null;
    const drawn = state === "running" ? `running ${elapsed(sincePress)}` : `${state} ${title ?? ""}`;
    if (drawn === this.shown) return;
    this.shown = drawn;
    this.deck.setImage(this.context, state, { sincePress, title });
  }

  clearRevert() {
    if (this.revert !== null) this.timers.clearTimeout(this.revert);
    this.revert = null;
  }

  changeTitle(payload) {
    this.titled = ownTitle(payload);
    this.render();
  }

  // The command's title an idle key shows under its tile: none while the person's own title
  // stands, or before a list has named the command.
  label() {
    if (this.titled || this.settings.commandId === null) return null;
    return this.listing.title(this.settings.commandId);
  }

  // Leaving the screen ends nothing: the run goes on, and the key draws again when it appears.
  disappear() {
    this.visible = false;
  }

  stop() {
    this.clearRevert();
    if (this.ticker !== null) this.timers.clearInterval(this.ticker);
    this.ticker = null;
    if (this.current !== null) this.current.stop();
    this.current = null;
  }
}

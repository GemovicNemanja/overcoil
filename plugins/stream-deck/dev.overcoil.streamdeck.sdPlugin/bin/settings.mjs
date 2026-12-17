// What a key's settings page shows, built from what the plugin learned: the page renders this
// view and decides nothing, so every rule and every word stays in the plugin
// (spec/design/core-screens.md, Stream Deck; spec/export/stream-deck.md, connecting).

import { SETTINGS, refusalLine, refusedPress } from "./words.mjs";

// Reasons a connect request wouldn't help: Overcoil isn't there, isn't answering, or is newer
// than this plugin understands.
const UNREACHABLE = {
  runtime_unavailable: SETTINGS.notResponding,
  tool_missing: SETTINGS.notInstalled,
  unsupported_schema: SETTINGS.tooOld,
};

// reason: null when the plugin's `list` succeeded, otherwise why it couldn't act as its principal
// or the error's code. commands: what `list` gave, each with the key_refusal reason. settings: the
// key's own. refusal: why the key's latest press didn't run, or null. pairingCode: the plugin's
// own request's code while it waits.
export function settingsView({ reason, commands, settings, refusal, pairingCode }) {
  const view = {
    type: "view",
    title: SETTINGS.title,
    connected: reason === null,
    subtitle: SETTINGS.connected,
    connect: null,
    waiting: null,
    command: null,
    empty: null,
    showRun: null,
    refusal: null,
    note: null,
  };
  if (reason === "enrollment_pending") {
    return { ...view, subtitle: SETTINGS.waiting, waiting: { code: pairingCode, note: SETTINGS.waitingNote } };
  }
  if (reason !== null && reason in UNREACHABLE) return { ...view, subtitle: UNREACHABLE[reason] };
  if (reason !== null) {
    return { ...view, subtitle: SETTINGS.notConnected, connect: { label: SETTINGS.connect, note: SETTINGS.connectNote } };
  }
  const chosen = commands.find((command) => command.id === settings.commandId) ?? null;
  const line =
    settings.commandId === null ? null : chosen === null ? SETTINGS.gone : refusalLine(chosen.refusal);
  return {
    ...view,
    command:
      commands.length === 0
        ? null
        : {
            label: SETTINGS.command,
            placeholder: SETTINGS.choose,
            selected: chosen === null ? "" : chosen.id,
            options: commands.map((command) => {
              const why = refusalLine(command.refusal);
              return { id: command.id, text: why === null ? command.title : `${command.title} · ${why}`, disabled: why !== null };
            }),
            line,
          },
    empty: commands.length === 0 ? SETTINGS.noCommands : null,
    showRun: { title: SETTINGS.showRun, detail: SETTINGS.showRunLine, on: settings.showRun },
    refusal: refusal === null ? null : refusedPress(refusal),
    note: SETTINGS.note,
  };
}

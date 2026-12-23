// Every word the plugin shows, on a key or in key settings, in one place
// (spec/design/core-screens.md, Stream Deck). Key settings receive theirs from the plugin, so the
// page holds none of its own. Apostrophes are typographic.

export const KEY = {
  done: "Done",
  failed: "Failed",
  touchId: "Touch ID on Mac",
  notConnected: "Not connected",
  removed: "Removed",
};

export const SETTINGS = {
  title: "Overcoil · Run command",
  connected: "Connected to Overcoil on this Mac",
  notConnected: "Not connected to Overcoil",
  connect: "Connect",
  connectNote: "Overcoil asks you to approve the connection on this Mac.",
  waiting: "Waiting for you on the Mac",
  waitingNote: "Connect there if Overcoil shows this code.",
  notResponding: "Overcoil isn’t responding on this Mac",
  notInstalled: "Overcoil isn’t installed on this Mac",
  tooOld: "This plugin is older than Overcoil. Update it from Overcoil’s Connections.",
  command: "Command",
  choose: "Choose a command",
  noCommands: "No command has a Stream Deck button yet. Turn one on in Overcoil’s Commands.",
  gone: "This command is no longer on Stream Deck.",
  showRun: "Show the run on the key",
  showRunLine: "Running, done or failed, then back after 10s",
  note: "Commands run right away unless they need your approval or Touch ID in Overcoil.",
};

// Why a listed command can't be given to a key, by its key_refusal reason; null for none.
export function refusalLine(refusal) {
  switch (refusal?.reason) {
    case "service":
      return "A service can’t run from a key";
    case "inputs":
      return `Needs inputs a key can’t give: ${refusal.parameters.join(", ")}`;
    case "unavailable":
      return "Not available until its file is fixed";
    case "button":
      return "No longer on Stream Deck";
    default:
      return null;
  }
}

// What a refused press says in key settings, by the error's code or the state the run ended in.
export function refusedPress(reason) {
  const why =
    {
      not_approved: "it waits for your approval on the Mac",
      command_disabled: "the command is turned off",
      command_not_found: "it is no longer on Stream Deck",
      confirmation_declined: "you declined it on the Mac",
      confirmation_expired: "Touch ID wasn’t given in time",
    }[reason] ?? "Overcoil refused it";
  return `The last press didn’t run: ${why}.`;
}

// The time since a press, as a running key shows it: "0:12", "1:05:09".
export function elapsed(ms) {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = String(total % 60).padStart(2, "0");
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, "0")}:${seconds}` : `${minutes}:${seconds}`;
}

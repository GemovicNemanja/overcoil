#!/usr/bin/env node
// A stand-in for the command-line tool. It logs its arguments, then writes the lines its scenario
// names for them and exits with the scenario's code. A scenario with `hold` keeps it running until
// a signal arrives, which it logs.

import { appendFileSync, readFileSync } from "node:fs";

const args = process.argv.slice(2);
const log = (entry) => appendFileSync(process.env.FAKE_OVERCOIL_LOG, `${JSON.stringify(entry)}\n`);
log({ args });

const globalOptions = ["--json", "--schema", "1", "--client", "stream-deck"];
const words = args.slice(globalOptions.length).join(" ");
const scenarios = JSON.parse(readFileSync(process.env.FAKE_OVERCOIL_SCENARIO, "utf8"));
const scenario = scenarios[words] ?? { lines: [], exit: 2 };

for (const signal of ["SIGTERM", "SIGINT"]) {
  process.on(signal, () => {
    log({ signal });
    process.exit(128 + (signal === "SIGTERM" ? 15 : 2));
  });
}

for (const line of scenario.lines) process.stdout.write(`${typeof line === "string" ? line : JSON.stringify(line)}\n`);
if (scenario.hold) setInterval(() => {}, 1000);
else process.stdout.end(() => process.exit(scenario.exit));

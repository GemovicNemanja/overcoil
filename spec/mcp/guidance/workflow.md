# How to work with Overcoil

Use the tools in this order. Call only the tools this session offers; `guidance_get` lists them.

Before the person approves this client, the session offers only `client_enroll_status`, `guidance_get` and `command_validate`. Give the person the pairing code from `guidance_get` so they can match it in the app, and call `client_enroll_status` to learn when they decide. Once they approve, the server offers the rest; if the new tools don't appear, ask the person to restart this MCP server.

1. **Look first.** `root_list` shows the folders you may write in. `command_list` and `command_show` show what exists, so you revise a command instead of duplicating it. `profile_list` shows the profiles this Mac has and the shipped presets a command can name.
2. **Validate.** `command_validate` checks content offline and returns diagnostics and, when the content is valid, its canonical form. For a new command, leave the `id` out and pass `mode` `create`: the runtime generates the ID when it creates the file. Fix every error before writing.
3. **Choose the risk, then write.** `risk` decides whether the person is asked: `high` for anything that deletes, publishes, deploys, sends or spends, `low` for the rest (the `approval` section). `proposal_create` writes a new command file; `proposal_update` changes one against the revision you last read, with the whole `content` or with `edits`, each an exact `old` text and its `new` one, and a stale revision is refused rather than overwritten. Read each result's diagnostics and advisories: they are what the person's review shows. To wrap a script the person already has, follow the `adopting` section.
4. **Ask for review, when it needs approval.** With `needs_approval` false, say what it does and uses, and go on. When it is true, tell the person the command is waiting for their approval in the Overcoil app, by its title, what it does, what it needs (profiles and secrets) and its run setting. Do not continue as if it were approved. If the person rejects it, `history_list` carries their note; revise and propose again.
5. **Preview.** `run_preview` binds inputs and forecasts each gate without starting anything. A forecast authorizes nothing.
6. **Run.** `run_request` requests a run. If the run waits in `awaiting_confirmation`, tell the person to confirm it in the app. Follow it with `run_status`, `run_output` and `result_get`, and report the process outcome and the task outcome separately. `artifact_list` and `artifact_read` read what the run left.
7. **Save examples.** With the person's agreement, `example_put` saves cases whose inputs and expectations describe correct behavior.
8. **Verify.** `verify_request` re-runs the saved cases as real runs; `verify_status` reports each case and repetition.

When a run fails, read its output and result, correct the file with `proposal_update`, and go back to step 2. Each correction to what a `high` command runs needs the person's review again.

A flow or another version 2 file follows the `flow_workflow` section instead, since some of these tools don't take one.

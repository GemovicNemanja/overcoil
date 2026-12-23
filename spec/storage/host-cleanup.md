# Overcoil's server in an agent's configuration

Connect adds one MCP server to an agent host's own configuration file ([principals.md](../protocol/principals.md#connecting-an-agent-host-in-the-app)). No release takes the server out again: disconnecting a host and uninstalling Overcoil leave it in the file, and the removal this document states is code nothing calls. The app edits the two files `~/.claude.json` and `~/.codex/config.toml` under the login home and no other: no display name, environment variable, client argument or configuration value picks a file. It starts no host and reads no project's files, and a host that isn't installed any more changes nothing.

## Which server is Overcoil's

A server is Overcoil's when it stands where Connect puts it and its parsed values are exactly the ones Connect writes ([decision 0066](../decisions/0066-recognize-overcoils-server-by-its-values.md)):

| | Claude Code | Codex |
|---|---|---|
| Where | `overcoil` in the top-level `mcpServers` | `overcoil` in `mcp_servers` |
| Program | `command` is an installed Overcoil's command-line tool | The same |
| Arguments | `args` is `mcp`, `--client`, `claude-code` | `args` is `mcp`, `--client`, `codex` |
| Other members | `type` is `stdio` and `env` is empty | None |

- **An installed Overcoil's tool** is `Contents/Helpers/overcoil` in `/Applications/Overcoil.app` or in `~/Applications/Overcoil.app`, whether or not that copy is still there. An update leaves the path as it is, and a copy moved from one folder to the other leaves the earlier path in the file. A copy opened anywhere else, such as a download folder or a build folder, is no installed one.
- **Nothing else counts.** Layout, the order of members, quoting, comments, which file it is, and who added the server or saved the file last don't matter, since a host may write its whole file again. A server the person typed with the same values is Overcoil's too: once the host is disconnected it can't do anything.
- **Any other value makes it the person's.** A member more or less, another argument or another program, and the server stays.
- **Every release wrote these values,** so a server an earlier release added is recognized.

Nothing records what Connect did: no keychain item, file or store row.

## When it is removed

- **Disconnect.** Once [the revocation](../protocol/principals.md#revocation) is committed, including one an approved [settings change](settings-file.md#safety-values-the-file-asks-the-chain-decides) made. A pending or declined line, a withdrawn capability, a cancelled decision and a failed transaction remove nothing. When the reply was lost, the app confirms the revocation with the runtime first. The host's access ends with the commit, whatever happens to the file.
- **A newer connection keeps its server.** Before a removal or a retry of one, the app reads the complete [client list](../protocol/operations.md#clientlist) and removes nothing while the host has a connection or a pending enrollment.
- **Uninstall.** The [installed app's step](layout.md#uninstalling) removes the server from each host's file, each on its own, in both data modes, once the runtime is down and the login items are unregistered. A refused drain, a failed unregistration, an update and the removal of an extra copy while another stays installed remove nothing. With no app left, the script leaves the files alone and says how to edit them. No script parses one.
- **Kept data.** A default uninstall takes the server out and keeps the host's enrollment and credential. A new installation never adds a server by itself: the person disconnects the host and connects it again.

## Removing it

1. **Read the whole file strictly.** One that isn't UTF-8, doesn't parse or names a key twice, in any spelling, is left as it is. No file, a link that leads nowhere, or no server of the name is nothing to do and no warning.
2. **Copy it.** The bytes just read go to the file's name with `.before-overcoil-removal`, for the owner alone to read, in place of whatever file has that name. Without that copy the file isn't edited, and nothing is copied when there is nothing to remove.
3. **Take out the server's own bytes.** In JSON that is the member and one comma, the one after it where there is one. The object that held it stays, empty or not. In TOML it is the table's header and assignments with their line endings, or the member of an inline table. All other bytes stay, blank lines included, and so does every comment, one beside or between the server's lines too. With a comment inside one of its values, which nothing would be left to hold, the file is left as it is.
4. **Read the edit back.** It must hold exactly what the file did without the server.

## Adding it

Connect adds the server only when the file names none, and leaves one that is there, whoever's it is. Before the first change to a file that exists, it copies it to the file's name with `.before-overcoil`, unless something has that name already, which stays. Neither a removal nor a later Connect changes that copy. No file at either copy's name keeps Connect from going on.

## Replacing a file

- **Another program's save is never lost.** The edited file is staged beside the original and the two exchange names in one step. When what comes out isn't what was read, somebody saved in between: their version goes back, and the edit starts again from it, five times at most.
- **What stays.** The permissions, the group, the access control list and the extended attributes.
- **A link stays a link.** When the configuration is one, the file it leads to is edited, by Connect and a removal alike, and both copies go beside the link.
- **Where the file can't be exchanged,** because its volume has no such call or because the folder a link leads to can't be written, Connect renames the new file over the configuration's own name, which puts a file in a link's place. A removal changes nothing there.
- **Nothing is half written.** A staged file is private until it is complete and flushed, and it is removed when the edit fails. A crash can leave one behind, which nothing reads.

A program that opened the file before the exchange and writes into it after the last look can lose that write. macOS has no lock that prevents it.

## Reporting

- The disconnection is reported apart from the removal. It stays visible as done when the removal failed.
- The report names the host and its file and says which it was: the server was removed, it isn't what Overcoil writes and stays, the file is unclear, the file couldn't be read or written, the copy couldn't be made, or another program kept saving the file. An absent server is reported without a warning. A removal that failed can be tried again; dismissing the report neither tries again nor reconnects.
- An uninstall says how each host's file ended and goes on whatever it was.
- No report, log, argument, test output or diagnostic holds anything a configuration or a copy holds, or a parser's words about it. The copies can hold what the person keeps private, so the person is told that they stay after an uninstall and where they are.

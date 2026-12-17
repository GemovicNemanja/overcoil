---
overcoil: 1
id: "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d"
name: summarize-notes-argv
title: Summarize notes with argv
risk: confirm
cwd: /tmp
profiles: [claude-code]
timeout_seconds: 3600
---

# Summarize notes with argv

Runs Claude Code directly, so the runtime captures its output.

## Run

```argv
["claude", "--print", "--output-format", "json", "--permission-prompts", "none", "--permission-mode", "plan", "--setting-sources", "", "--strict-mcp-config", "Summarize the notes as JSON."]
```

---
overcoil: 2
id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"
name: base-typed
title: Base typed command
risk: low
cwd: /tmp
timeout_seconds: 10
params:
  - name: word
    type: text
    default: hello
outputs:
  type: object
  required: [word]
  properties:
    word: {type: string, maxLength: 64}
---

# Base typed command

Reports one word as its output.

## Run

```bash
set -euo pipefail
jq -n --arg w "$OC_WORD" '{overcoil_result: 3, status: "complete", outputs: {word: $w}}' > "$OC_RESULT"
```

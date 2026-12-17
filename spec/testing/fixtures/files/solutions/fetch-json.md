---
overcoil: 1
name: fetch-json
title: Fetch JSON
risk: low
cwd: /tmp
params:
  - name: url
    type: text
    pattern: "https://.+"
---

# Fetch JSON

Downloads a JSON document from an HTTPS address.

## Run

```bash
set -euo pipefail
curl -fsS "$OC_URL" -o "$OC_ARTIFACT_DIR/response.json"
```

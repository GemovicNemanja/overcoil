---
overcoil: 1
name: api-status
title: API status
risk: low
cwd: /tmp
env:
  EXAMPLE_TOKEN: {secret: example_api_token}
---

# API status

Asks the example API for its status with the token from the keychain.

## Run

```bash
set -euo pipefail
curl -fsS -H "Authorization: Bearer $EXAMPLE_TOKEN" https://api.example.com/v1/status -o "$OC_ARTIFACT_DIR/status.json"
```

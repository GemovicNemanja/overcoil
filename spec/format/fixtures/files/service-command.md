---
overcoil: 2
id: "6e2f1d3b-8c4a-4fab-9d7e-2a3b4c5d6e7f"
name: static-preview
title: Serve a folder for preview
description: Serves a folder over HTTP on the loopback interface until its flow scope stops it.
risk: low
lifetime: service
cwd: /tmp
timeout_seconds: 86400
ready_timeout_seconds: 120
params:
  - name: folder
    type: path
    kind: directory
  - name: port
    type: integer
    min: 5181
    max: 5190
ready:
  type: object
  required: [port]
  properties:
    port: {type: integer, minimum: 5181, maximum: 5190}
---

# Serve a folder for preview

## Run

```bash
set -euo pipefail
python3 -m http.server "$OC_PORT" --bind 127.0.0.1 --directory "$OC_FOLDER" > /dev/null 2>&1 &
for _ in $(seq 1 50); do curl -sf "http://127.0.0.1:$OC_PORT/" > /dev/null && break; sleep 0.2; done
printf '{"port":%s}\n' "$OC_PORT" > "$OC_READY"
wait
```

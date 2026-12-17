---
overcoil: 1
name: battery-status
title: Battery status
risk: low
cwd: /tmp
---

# Battery status

Saves the battery status.

## Run

```bash
set -euo pipefail
pmset -g batt > "$OC_ARTIFACT_DIR/battery.txt"
```

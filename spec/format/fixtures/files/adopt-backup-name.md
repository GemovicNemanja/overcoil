---
overcoil: 1
name: backup-name
title: Name a project backup
description: Prints the archive name for a project's backup, as backup-name.sh does.
risk: low
cwd:
  workspace: home
  path: "."
timeout_seconds: 10
params:
  - name: project
    type: text
    min_length: 1
    max_length: 64
    description: The project, which the script reads as its first argument.
  - name: stamp
    type: text
    default: undated
    max_length: 32
    description: The date stamp, which the script reads as its second argument. The default is the script's own fallback.
  - name: prefix
    type: text
    default: ""
    max_length: 32
    description: Put in front of the name. The script reads it from BACKUP_PREFIX.
---

# Name a project backup

Adopted from `~/bin/backup-name.sh`, which stays where it is, unchanged. The Run section is that script after its `#!` line, byte for byte, below two lines this command adds:

- `export BACKUP_PREFIX="$OC_PREFIX"` sets the variable the script read from the terminal.
- `set -- "$OC_PROJECT" "$OC_STAMP"` sets the positional arguments the script reads as `$1` and `$2`, since a run starts with none.

## Run

```bash
export BACKUP_PREFIX="$OC_PREFIX"
set -- "$OC_PROJECT" "$OC_STAMP"
# Prints the archive name for a project's backup.
# Usage: backup-name.sh PROJECT [STAMP], with BACKUP_PREFIX put in front when it is set.
set -euo pipefail
project="$1"
stamp="${2:-undated}"
printf '%s%s-%s.tar.gz\n' "${BACKUP_PREFIX:-}" "$project" "$stamp"
```

#!/bin/bash
# Prints the archive name for a project's backup.
# Usage: backup-name.sh PROJECT [STAMP], with BACKUP_PREFIX put in front when it is set.
set -euo pipefail
project="$1"
stamp="${2:-undated}"
printf '%s%s-%s.tar.gz\n' "${BACKUP_PREFIX:-}" "$project" "$stamp"

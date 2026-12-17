---
overcoil: 1
id: "a4b3c2d1-e0f9-4a8b-8c7d-6e5f4a3b2c1d"
name: reset-fixture-database
title: Reset the disposable fixture database
risk: destructive
cwd: /tmp
profiles: [homebrew]
timeout_seconds: 120
---

Resets only the disposable fixture database at 127.0.0.1:55432, as the role overcoil_fixture.

## Run

```bash
set -euo pipefail
unset PGSERVICE PGSERVICEFILE PGPASSFILE PGDATABASE PGOPTIONS DATABASE_URL
export PGHOST=127.0.0.1
export PGPORT=55432
export PGUSER=overcoil_fixture
dropdb --if-exists --host=127.0.0.1 --port=55432 --username=overcoil_fixture overcoil_fixture_disposable
createdb --host=127.0.0.1 --port=55432 --username=overcoil_fixture overcoil_fixture_disposable
```

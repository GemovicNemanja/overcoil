#!/usr/bin/env bash
# Updates the installed Overcoil for the current user to the release this script ships in
# (scripts/build-release.sh), without replacing the runtime mid-run (ARCHITECTURE.md section 2.4,
# decision 0004). It needs no administrator rights.
#
#   update.sh [--app <installed Overcoil.app>] [--wait <seconds, 0 to 3600>]
#             [--source <new Overcoil.app>] [--after-app-quits <pid>] [--newer-only]
#             [--reopen-app] [--outcome <file>]
#
# --app names the installed Overcoil.app. Without it, the update finds it in ~/Applications or
# /Applications, wherever an installation put it, and refuses when both hold one and names them,
# since only the person knows which copy they keep (spec/storage/layout.md, one installed copy).
# --source names the new bundle, Overcoil.app beside this script unless given. The rest are how
# the app runs the copy of this script a staged release carries sealed in its bundle, as it
# quits (spec/scheduling/auto-update.md, the swap; decision 0046): --after-app-quits waits up to
# QUIT_WAIT seconds for that process to end instead of refusing while the app is open;
# --newer-only refuses a bundle whose version isn't later than the installed one; --reopen-app
# opens the installed app again however the update ends, where without it only an update that
# succeeded opens it; and --outcome writes what happened to
# <file> as {"outcome": "installed" | "rolled_back" | "not_updated", "from": <version>, "to":
# <version>}, which the runtime that starts next reads.
#
# 1. The new bundle is checked as install.sh checks it, by bundle-checks.sh's
#    verify_release_bundle against the installed app (decision 0047): the team is the installed
#    app's, never one the release folder names, the new bundle must satisfy the installed app's
#    designated requirement, and one carrying the download quarantine attribute must be one
#    Gatekeeper accepts, asked before anything starts the bundle's executables. It is refused
#    when its version is the installed one's: step 5 tells the new runtime from the old by its
#    version, so a same-version update has no way to confirm it happened; to reinstall a version,
#    uninstall it and install it again. Then it is copied beside the installed one with ditto,
#    and checked again there.
# 2. The new bundle's own executable drains the runtime over the approval endpoint: it takes no
#    new runs, and the update waits for the running ones to end within --wait (120 s unless
#    given). Runs still running at the bound stop the update with nothing changed, and the new
#    bundle's executable ends the drain (--undrain), so the runtime takes runs again.
# 3. launchd is asked to stop the helper (SIGTERM, a clean exit it does not relaunch), and the
#    update waits for it to stop answering and then for launchd to run no process for it, within
#    STOP_WAIT each. The runtime stops answering as soon as its shutdown begins, before its
#    process ends, and a start asked for while launchd still runs that process starts nothing,
#    after which the clean exit starts nothing either. A runtime that still answers, or a process
#    that does not end, stops the update.
# 4. The bundles are swapped by rename: the installed one aside, the new one into its place.
#    Nothing is written into the installed bundle, and nothing is signed. The bundle now in place
#    and its runtime helper are then registered with Launch Services again (bundle-checks.sh),
#    before anything starts from it, so the helper doesn't start while macOS's record of the app
#    still describes the version before; the Dock, Finder and notifications take the icon this
#    version carries from the same record. The registration takes at most REGISTER_WAIT seconds,
#    which the start then waits, and one that fails, finds no lsregister, does not finish or is of
#    a copy outside the Applications folders is said, and the update goes on. Once the
#    registration succeeds, macOS's notification service is restarted (killall usernoted, within
#    RESTART_WAIT seconds), since it keeps the icon it read for the identifier while it runs;
#    Notification Center and the Dock are left running. killall only sends the signal, so the
#    update then waits for the service that ran before to end, 5 seconds at most, and not for a new
#    one, which launchd starts when it is next needed. A killall that fails, as when no usernoted
#    runs, or does not finish, and a service that does not end, is said, and the update goes on.
#    The restart comes here, while no
#    helper runs, and never after a start: a helper that connected to the service before it
#    restarted reads its authorization as never asked and posts nothing until it starts again.
# 5. The installed bundle claims the background item: its own executable reads the item's status
#    (--claim-background), which makes macOS point the item at that bundle. A copy of Overcoil
#    opened from anywhere else, such as a release's build folder that Spotlight offered, takes
#    the item over the same way, and once that folder is gone launchd finds no program to start;
#    the claim takes it back before every start. A claim that fails is said, and the update goes
#    on. Then launchd is asked to start the helper again, from the same registration, and the
#    update waits for it to answer as the new version, which is how the update knows it is the new
#    runtime answering and not the previous one. Where launchd holds no job for it, because the
#    app was never opened or its background item is switched off, the update ends there: the
#    new runtime starts when the app registers it or the item is switched on. Every start here
#    is followed by a look at the job (launchctl print), and when no process runs for it within
#    SPAWN_WAIT seconds, launchd is asked again, up to START_TRIES requests in all, so a request
#    that starts nothing costs seconds rather than the wait for an answer, and the update then
#    says that launchd started nothing, which is not a runtime that failed. Once a process runs,
#    the runtime gets the whole START_WAIT to answer, since a migration can take that long. When
#    no answer comes within it, launchd is asked to start it once more, and the update waits a
#    shorter second bound. A runtime already starting is left to finish, since a request starts
#    no second one.
# 6. When the new runtime does not answer, which is also how a failed migration or a store
#    from a newer Overcoil shows, the update rolls back: the helper is stopped as in step 3, the
#    previous bundle is renamed back and registered with Launch Services as in step 4, since the
#    record then describes the version that failed, and when the new runtime migrated the store
#    before failing, the backup that migration took replaces the store, whose files are kept
#    beside the backups (spec/storage/migrations.md). The previous bundle claims the background
#    item when its version has the step, every version after LAST_WITHOUT_CLAIM, since an earlier
#    one would open its window for an option it does not know; the claim after the swap already
#    pointed the item at this path. The previous runtime is started as in step 5, and must answer.
#    A rollback does not restart the notification service again: the failed runtime may still run,
#    and the most a second restart would mend is an icon that differs between the two versions,
#    which the service reads again the next time it starts.
#
# The command-line link points into the installed bundle's path, so it follows the swap. Exit
# status: 0 updated, 1 refused, failed or rolled back, 2 usage.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SOURCE="$HERE/Overcoil.app"
APP=""
SUPPORT="$HOME/Library/Application Support/Overcoil"
LABEL="dev.overcoil.runtime"
WAIT=120
STOP_WAIT=30
START_WAIT=60
START_AGAIN_WAIT=30
SPAWN_WAIT=5
START_TRIES=3
# The last version whose app has no --claim-background step.
LAST_WITHOUT_CLAIM=0.8.1

# How long --after-app-quits waits for the app to end, in seconds.
QUIT_WAIT=30
AFTER_PID=""
NEWER_ONLY=0
REOPEN=0
OUTCOME_FILE=""
# What --outcome records: installed once the new runtime answers, rolled_back once the rollback
# begins, not_updated otherwise.
RESULT=not_updated
NEW_VERSION=""
INSTALLED_VERSION=""
CLEAN_STAGED=""

usage() {
  echo "usage: update.sh [--app <installed Overcoil.app>] [--wait <seconds, 0 to 3600>] [--source <new Overcoil.app>] [--after-app-quits <pid>] [--newer-only] [--reopen-app] [--outcome <file>]" >&2
  exit 2
}

while [ $# -gt 0 ]; do
  case "$1" in
    --app) [ $# -ge 2 ] || usage; APP="$2"; shift 2 ;;
    --wait)
      [ $# -ge 2 ] || usage
      case "$2" in '' | *[!0-9]*) usage ;; esac
      [ "${#2}" -le 4 ] && [ "$2" -le 3600 ] || usage
      WAIT="$2"; shift 2 ;;
    --source) [ $# -ge 2 ] || usage; SOURCE="$2"; shift 2 ;;
    --after-app-quits)
      [ $# -ge 2 ] || usage
      case "$2" in '' | *[!0-9]*) usage ;; esac
      AFTER_PID="$2"; shift 2 ;;
    --newer-only) NEWER_ONLY=1; shift ;;
    --reopen-app) REOPEN=1; shift ;;
    --outcome) [ $# -ge 2 ] || usage; OUTCOME_FILE="$2"; shift 2 ;;
    *) usage ;;
  esac
done

fail() {
  echo "update: $*" >&2
  exit 1
}

# However the update ends: the staged copy is removed when it is still beside the app, the
# outcome is written once both versions are known, and the app is opened again when the update
# succeeded, since the person quit it only for the update, or when asked.
on_exit() {
  local status=$?
  [ -z "$CLEAN_STAGED" ] || rm -rf "$CLEAN_STAGED"
  if [ -n "$OUTCOME_FILE" ] && [ -n "$NEW_VERSION" ] && [ -n "$INSTALLED_VERSION" ]; then
    if mkdir -p "$(dirname "$OUTCOME_FILE")" &&
      printf '{"outcome":"%s","from":"%s","to":"%s"}\n' "$RESULT" "$INSTALLED_VERSION" "$NEW_VERSION" \
        >"$OUTCOME_FILE"; then
      :
    else
      echo "update: the outcome could not be written to $OUTCOME_FILE" >&2
    fi
  fi
  if { [ "$REOPEN" = 1 ] || [ "$RESULT" = installed ]; } && [ -x "$APP/Contents/MacOS/Overcoil" ]; then
    open -g "$APP" >/dev/null 2>&1 || echo "update: Overcoil did not open again; open $APP" >&2
  fi
  exit "$status"
}
trap on_exit EXIT

# Whether launchd runs a process for the helper's job: its description names the process's pid
# only while one runs. The description is read whole first, since grep -q ending a pipe early
# would fail launchctl's write and, under pipefail, the pipe.
runtime_process() {
  local description
  description="$(launchctl print "$JOB" 2>/dev/null)" || return
  grep -Eq '^[[:space:]]*pid = [0-9]+$' <<<"$description"
}

# Waits, within STOP_WAIT seconds, until launchd runs no process for the helper's job, and fails
# when one still runs at the bound.
await_no_process() {
  local waited=0
  while runtime_process; do
    [ "$waited" -lt "$STOP_WAIT" ] || return 1
    sleep 1
    waited=$((waited + 1))
  done
}

# Asks launchd to start the helper, and fails only when launchd refuses that first request, as it
# does when it holds no job for it. A request launchd accepts without spawning a process is made
# again after SPAWN_WAIT seconds, up to START_TRIES requests in all; a process that runs, whether
# this request or an earlier one started it, ends the wait at once. SPAWNED says afterwards
# whether a process ran.
SPAWNED=0
start_runtime() {
  SPAWNED=0
  launchctl kickstart "$JOB" >/dev/null 2>&1 || return
  local tries=1 waited=0
  until runtime_process; do
    if [ "$waited" -lt "$SPAWN_WAIT" ]; then
      sleep 1
      waited=$((waited + 1))
    elif [ "$tries" -lt "$START_TRIES" ]; then
      echo "update: no process runs for the runtime yet; asking launchd to start it again" >&2
      launchctl kickstart "$JOB" >/dev/null 2>&1 || true
      tries=$((tries + 1))
      waited=0
    else
      return 0
    fi
  done
  SPAWNED=1
}

# Has the installed bundle's own executable read the background item, which points the item at
# that bundle (step 5). A claim that fails is said, and the start goes on.
claim_background() {
  "$APP/Contents/MacOS/Overcoil" --claim-background ||
    echo "update: the background item may still name another copy of Overcoil; if the runtime does not start, open $APP" >&2
}

# Whether the dotted version $1 is later than $2. A part that is not a number makes it not later.
version_after() {
  local IFS=.
  local -a later earlier
  read -r -a later <<<"$1"
  read -r -a earlier <<<"$2"
  local i part other
  for i in 0 1 2 3; do
    part="${later[$i]:-0}"
    other="${earlier[$i]:-0}"
    case "$part$other" in '' | *[!0-9]*) return 1 ;; esac
    [ "$((10#$part))" -gt "$((10#$other))" ] && return 0
    [ "$((10#$part))" -lt "$((10#$other))" ] && return 1
  done
  return 1
}

[ "$(uname -s)" = Darwin ] || fail "Overcoil updates only on macOS"
[ -d "$SOURCE" ] || fail "no Overcoil.app beside this script in $HERE"
# The team comes from the installed app (step 1), never from this folder.
TEAM=""
[ -f "$HERE/bundle-checks.sh" ] || fail "no bundle-checks.sh beside this script in $HERE"
# shellcheck source=bundle-checks.sh
. "$HERE/bundle-checks.sh"

if [ -z "$APP" ]; then
  for installed in "$HOME/Applications/Overcoil.app" "$SHARED_APPLICATIONS/Overcoil.app"; do
    [ -x "$installed/Contents/MacOS/Overcoil" ] || continue
    [ -z "$APP" ] ||
      fail "Overcoil is installed at both $APP and $installed; pass --app with the one to update, and remove the other with its Contents/Resources/uninstall.sh"
    APP="$installed"
  done
  [ -n "$APP" ] ||
    fail "no installed Overcoil in ~/Applications or /Applications; install it with install.sh, or pass --app with its location"
fi
APP="${APP%/}"
[ "$(basename "$APP")" = Overcoil.app ] || fail "$APP is not an Overcoil.app"
[ -x "$APP/Contents/MacOS/Overcoil" ] ||
  fail "no installed Overcoil at $APP; install it with install.sh, or pass --app with its location"

verify_release_bundle "$SOURCE" "$APP"
NEW_VERSION="$(bundle_version "$SOURCE")"
INSTALLED_VERSION="$(bundle_version "$APP")"
[ -n "$INSTALLED_VERSION" ] ||
  fail "the installed $APP names no version in its Info.plist, so an update could not tell its runtime from the new one; run uninstall.sh and then install.sh"
[ "$NEW_VERSION" != "$INSTALLED_VERSION" ] ||
  fail "the installed Overcoil is already version $INSTALLED_VERSION, the version this release carries; to install it again, run uninstall.sh and then install.sh"
if [ "$NEWER_ONLY" = 1 ] && ! version_after "$NEW_VERSION" "$INSTALLED_VERSION"; then
  fail "this release carries version $NEW_VERSION, which isn't later than the installed $INSTALLED_VERSION, so nothing was updated"
fi

# The app that started this update quits as it does; it is given QUIT_WAIT seconds to end.
if [ -n "$AFTER_PID" ]; then
  waited=0
  while kill -0 "$AFTER_PID" 2>/dev/null; do
    [ "$waited" -lt "$QUIT_WAIT" ] || fail "Overcoil did not quit within $QUIT_WAIT s, so nothing was updated"
    sleep 1
    waited=$((waited + 1))
  done
fi

# An app left open, with its window or only its menu bar item, would keep running the previous
# build from a bundle renamed away.
if pgrep -f "^$APP/Contents/MacOS/Overcoil( |\$)" >/dev/null 2>&1; then
  fail "Overcoil is open, in its window or in the menu bar; quit it with Quit Overcoil, in the app menu or in the menu bar item's ⋯ menu, then run this again"
fi

DIR="$(dirname "$APP")"
STAGED="$DIR/.Overcoil.app.updating.$$"
PREVIOUS="$DIR/.Overcoil.app.previous.$$"
FAILED="$DIR/.Overcoil.app.failed.$$"
JOB="gui/$(id -u)/$LABEL"
rm -rf "$STAGED"
CLEAN_STAGED="$STAGED"
ditto "$SOURCE" "$STAGED" || fail "copying $SOURCE beside $APP failed"
check_bundle "$STAGED"
STARTED_MS="$(($(date +%s) * 1000))"

# The new bundle's executable takes these steps, so an installation of any earlier version can
# be updated; it is the app's signed executable wherever it is staged.
if ! "$STAGED/Contents/MacOS/Overcoil" --drain-for-update --wait "$WAIT"; then
  "$STAGED/Contents/MacOS/Overcoil" --undrain ||
    echo "update: the runtime may take no new runs until it stops; open Overcoil to check" >&2
  fail "the runtime was not drained, so nothing was updated"
fi
launchctl kill SIGTERM "$JOB" >/dev/null 2>&1 || true
"$STAGED/Contents/MacOS/Overcoil" --await-runtime-stop --wait "$STOP_WAIT" ||
  fail "the runtime did not stop, so nothing was updated; a runtime launchd did not start, such as overcoil serve, is stopped by whoever started it"
await_no_process ||
  fail "the runtime stopped answering, but its process did not end within $STOP_WAIT s, so nothing was updated; once it ends, open Overcoil to start the runtime again"

mv "$APP" "$PREVIOUS"
if ! mv "$STAGED" "$APP"; then
  mv "$PREVIOUS" "$APP"
  fail "the new bundle could not be moved into place, so the previous one is back"
fi
CLEAN_STAGED=""
printf 'swapped %s for the new version; the previous one is at %s until the runtime answers\n' "$APP" "$PREVIOUS"

if register_with_launch_services "$APP"; then
  # Only here, before any start: a helper that runs while the service restarts is cut off from it.
  restart_notification_service
fi
claim_background
if ! start_runtime; then
  RESULT=installed
  rm -rf "$PREVIOUS"
  printf 'updated %s; launchd holds no background item to start, so the runtime starts when you open Overcoil or switch its background item on\n' "$APP"
  exit 0
fi
if "$APP/Contents/MacOS/Overcoil" --await-runtime --wait "$START_WAIT" || {
  if [ "$SPAWNED" = 1 ]; then
    echo "update: the new runtime did not answer; asking launchd to start it once more" >&2
  else
    echo "update: launchd started no process for the runtime; asking it to start the runtime once more" >&2
  fi
  start_runtime || true
  "$APP/Contents/MacOS/Overcoil" --await-runtime --wait "$START_AGAIN_WAIT"
}; then
  RESULT=installed
  rm -rf "$PREVIOUS"
  printf 'updated %s\n' "$APP"
  exit 0
fi

# The rollback. The store is touched only once the new runtime has stopped.
RESULT=rolled_back
if [ "$SPAWNED" = 1 ]; then
  echo "update: the new runtime did not answer; rolling back to the previous version" >&2
else
  echo "update: launchd started no process for the new runtime; rolling back to the previous version" >&2
fi
launchctl kill SIGTERM "$JOB" >/dev/null 2>&1 || true
STOPPED=1
"$APP/Contents/MacOS/Overcoil" --await-runtime-stop --wait "$STOP_WAIT" && await_no_process ||
  STOPPED=0
mv "$APP" "$FAILED"
mv "$PREVIOUS" "$APP"
printf 'put the previous version back at %s\n' "$APP"
register_with_launch_services "$APP" || true

STORE="$SUPPORT/store"
DB="$STORE/overcoil.db"
BACKUP=""
FROM=""
NEWEST=0
if [ -d "$STORE/backups" ]; then
  for candidate in "$STORE/backups"/overcoil-v*-*.db; do
    [ -f "$candidate" ] || continue
    name="$(basename "$candidate" .db)"
    rest="${name#overcoil-v}"
    version="${rest%%-*}"
    instant="${rest#*-}"
    case "$version$instant" in '' | *[!0-9]*) continue ;; esac
    if [ "$instant" -ge "$STARTED_MS" ] && [ "$instant" -ge "$NEWEST" ]; then
      NEWEST="$instant"; BACKUP="$candidate"; FROM="$version"
    fi
  done
fi
if [ -n "$BACKUP" ]; then
  LIVE="$(sqlite3 -readonly "$DB" 'PRAGMA user_version;' 2>/dev/null || true)"
  case "$LIVE" in
    '' | *[!0-9]*)
      printf 'could not read the store'"'"'s version, so it was left as it is\n' >&2 ;;
    *)
      if [ "$LIVE" -gt "$FROM" ] && [ "$STOPPED" = 1 ]; then
        KEPT="$STORE/backups/overcoil-update-failed-$NEWEST.db"
        mv "$DB" "$KEPT"
        for sibling in wal shm; do
          if [ -e "$DB-$sibling" ]; then mv "$DB-$sibling" "$KEPT-$sibling"; fi
        done
        cp "$BACKUP" "$DB.restoring"
        chmod 600 "$DB.restoring"
        mv "$DB.restoring" "$DB"
        printf 'restored the store from %s, taken before the new version migrated it; the migrated store is kept at %s\n' "$BACKUP" "$KEPT"
      elif [ "$LIVE" -gt "$FROM" ]; then
        printf 'the new runtime did not stop, so the store it migrated was left as it is; the backup %s holds the store from before\n' "$BACKUP" >&2
      fi ;;
  esac
fi

if version_after "$INSTALLED_VERSION" "$LAST_WITHOUT_CLAIM"; then
  claim_background
fi
start_runtime || true
if "$FAILED/Contents/MacOS/Overcoil" --await-runtime --any-version --wait "$START_WAIT"; then
  rm -rf "$FAILED"
  fail "the update was rolled back, and the previous version's runtime answers"
fi
rm -rf "$FAILED"
if [ "$SPAWNED" = 0 ]; then
  fail "the update was rolled back, but launchd started no process for the runtime; open $APP, which takes its background item back, and launchd starts the runtime"
fi
fail "the update was rolled back, but no runtime answers; open Overcoil or run overcoil doctor to see where it stands"

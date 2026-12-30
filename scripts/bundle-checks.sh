# The checks install.sh and update.sh make of a bundle before it is copied into place, sourced
# by both, so an update verifies the new bundle exactly as an installation does, the
# registration with Launch Services both make once the bundle is in place, and the restart of
# macOS's notification service update.sh makes once that registration succeeds, before it starts
# the runtime helper. The caller defines `fail` and sets TEAM from the release's signing-team.
# scripts/sign-lib.sh sources it too, for requirement_for, the one text every executable is signed
# with.
#
# verify_release_bundle is the check of a new bundle (decision 0047): the team comes from the
# installed app when there is one, which is the copy a person already trusts, and only for a
# first installation from the release's signing-team. A bundle carrying the download quarantine
# attribute is accepted only when Gatekeeper accepts it, asked before anything in the bundle
# starts: the version check starts the bundle's executables, and Gatekeeper blocks a quarantined
# one it rejects with a dialog that offers to move it to the Trash, while the assessment only
# reads. Then check_bundle: the bundle's signature verifies strictly, every executable in it is
# signed by TEAM with the designated requirement of decision 0047, and every executable reports
# the version the bundle's CFBundleShortVersionString names, so a bundle assembled from two
# releases is refused. Last, the new bundle must satisfy the installed app's own designated
# requirement, which is what the privacy database and the keychain hold it to.

# The Applications folder for every user of the Mac: where an installation goes by default, as a
# Homebrew cask and the app's own move put it, and the installed location beside
# ~/Applications (spec/storage/layout.md, installing).
SHARED_APPLICATIONS=/Applications

# What an installation is made of: the app, the runtime helper, the command-line tool and the
# bundled Bash, each signed by the team with the explicit requirement.
executables() {
  printf '%s\n' "$1" "$1/Contents/Library/LoginItems/OvercoilRuntime.app" \
    "$1/Contents/Helpers/overcoil" "$1/Contents/Resources/bash/bash"
}

# The identifier each of executables' paths is signed with, the ones runtime::platform fixes for
# the app and the runtime, and decision 0002's for the command-line tool and the Bash.
identifier_of() {
  case "$1" in
    */Contents/Library/LoginItems/OvercoilRuntime.app) echo dev.overcoil.runtime ;;
    */Contents/Helpers/overcoil) echo dev.overcoil.cli ;;
    */Contents/Resources/bash/bash) echo dev.overcoil.bash ;;
    *) echo dev.overcoil.app ;;
  esac
}

# The designated requirement every Overcoil executable is signed with (decision 0047), for the
# identifier $1 and the team $2: Apple's anchor and the team, and either the Developer ID
# intermediate with a Developer ID Application leaf, which a release is signed with, or the
# development intermediate, which a local build is. overcoil_platform_macos::peer's
# requirement_text writes the same text, which that crate's tests compare with this function.
requirement_for() {
  printf 'identifier "%s" and anchor apple generic and certificate leaf[subject.OU] = "%s" and (certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ or certificate 1[field.1.2.840.113635.100.6.2.1] /* exists */)' "$1" "$2"
}

# The designated requirement the code at $1 carries, as codesign prints it, or nothing.
designated_requirement() {
  codesign -d -r- "$1" 2>&1 | sed -n 's/^designated => //p' | head -1
}

# Whether two requirement texts are the same. codesign prints a team that starts with a letter
# without its quotes, so the quotes are left out of the comparison.
same_requirement() {
  [ -n "$1" ] && [ "${1//\"/}" = "${2//\"/}" ]
}

# The team the code at $1 is signed by, or nothing for code that names none.
team_of() {
  local team
  team="$(codesign -d --verbose=2 "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p' | head -1)"
  case "$team" in
    '' | 'not set') ;;
    *) printf '%s\n' "$team" ;;
  esac
}

# The version a bundle's property list carries, or nothing: the caller says what a missing one
# means.
bundle_version() {
  plutil -extract CFBundleShortVersionString raw -o - "$1/Contents/Info.plist" 2>/dev/null || true
}

# The version an executable reports, the second word of its `--version` line, or nothing.
reported_version() {
  "$1" --version 2>/dev/null | head -1 | awk '{print $2}' || true
}

check_bundle() {
  local app="$1" code details version helper reported
  codesign --verify --deep --strict "$app" >/dev/null 2>&1 ||
    fail "$app does not verify: its signature is missing, broken or not the one it was built with"
  while IFS= read -r code; do
    [ -e "$code" ] || fail "$code is missing from the bundle"
    details="$(codesign -d --verbose=2 "$code" 2>&1)" || fail "$code carries no signature"
    printf '%s\n' "$details" | grep -qx "TeamIdentifier=$TEAM" ||
      fail "$code is not signed by team $TEAM"
    same_requirement "$(designated_requirement "$code")" "$(requirement_for "$(identifier_of "$code")" "$TEAM")" ||
      fail "$code lacks the explicit designated requirement naming team $TEAM"
  done < <(executables "$app")
  # The versions are read only once every executable's signature has been checked.
  version="$(bundle_version "$app")"
  [ -n "$version" ] || fail "$app names no version in its Info.plist"
  helper="$app/Contents/Library/LoginItems/OvercoilRuntime.app"
  reported="$(bundle_version "$helper")"
  [ "$reported" = "$version" ] ||
    fail "$app is version $version but its runtime helper's Info.plist names '$reported'; the bundle mixes releases"
  reported="$(reported_version "$helper/Contents/MacOS/OvercoilRuntime")"
  [ "$reported" = "$version" ] ||
    fail "$app is version $version but its runtime reports '$reported'; the bundle mixes releases"
  reported="$(reported_version "$app/Contents/Helpers/overcoil")"
  [ "$reported" = "$version" ] ||
    fail "$app is version $version but its command-line tool reports '$reported'; the bundle mixes releases"
}

# Whether anything in the bundle $1 carries the download quarantine attribute. Only extended
# attributes are read.
quarantined() {
  xattr -r -l "$1" 2>/dev/null | grep -q 'com.apple.quarantine'
}

# How long Gatekeeper's assessment may take, in seconds: for a bundle with no stapled ticket it
# asks Apple's servers.
ASSESS_WAIT=120

# Asks Gatekeeper whether it accepts the bundle $1 as an app to open, within ASSESS_WAIT
# seconds, and fails unless it does. Nothing in the bundle starts.
require_gatekeeper() {
  local status=0
  run_bounded "$ASSESS_WAIT" spctl --assess --type execute "$1" || status=$?
  case "$status" in
    0) printf 'Gatekeeper accepts %s\n' "$1" ;;
    124) fail "Gatekeeper did not assess $1 within $ASSESS_WAIT s, so it was not used" ;;
    127) fail "this Mac has no spctl, so Gatekeeper could not assess $1, and it was not used" ;;
    *) fail "Gatekeeper rejects $1: it is not a notarized Overcoil signed with Developer ID. Download it again from its release page, or build it with make release, which leaves no quarantine attribute" ;;
  esac
}

# The check of a new bundle before anything in it starts or it is copied into place (decision
# 0047), for install.sh, update.sh and the built-in updater alike:
#
#   verify_release_bundle <new Overcoil.app> [<installed Overcoil.app> | ""] [assess]
#
# With an installed app, TEAM becomes its team, and the new bundle must satisfy its designated
# requirement; without one, TEAM stays what the caller read from the release's signing-team. A
# bundle that carries the download quarantine attribute, or any bundle with `assess`, as the
# updater asks for what it downloaded, must be one Gatekeeper accepts. Then check_bundle. The
# caller defines `fail`, which ends the script.
verify_release_bundle() {
  local bundle="$1" installed="${2:-}" assess="${3:-}" requirement
  if [ -n "$installed" ]; then
    TEAM="$(team_of "$installed")"
    [ -n "$TEAM" ] ||
      fail "the installed $installed names no team, so nothing could be checked against it; run uninstall.sh and then install.sh"
  fi
  [ -n "${TEAM:-}" ] || fail "no team to check $bundle against"
  if [ "$assess" = assess ] || quarantined "$bundle"; then
    require_gatekeeper "$bundle"
  fi
  check_bundle "$bundle"
  if [ -n "$installed" ]; then
    requirement="$(designated_requirement "$installed")"
    [ -n "$requirement" ] ||
      fail "the installed $installed carries no designated requirement, so nothing could be checked against it; run uninstall.sh and then install.sh"
    codesign --verify --strict --test-requirement "=$requirement" "$bundle" >/dev/null 2>&1 ||
      fail "$bundle does not satisfy the designated requirement of the installed $installed, so macOS would keep none of its grants, keychain items or approvals for it (decision 0047); run uninstall.sh, which keeps your data, and then this release's install.sh"
  fi
}

# Runs the command "$2" and on, with its output discarded, and waits for it to end, at most $1
# seconds: a timer of that many seconds runs beside it and kills it when the timer ends first.
# The command's end is awaited with wait rather than looked for, so a command that ends is always
# seen to have ended, however late it was scheduled, and only the timer's end decides that the
# bound passed. Returns the command's status, 127 when it was not found, or 124 when the timer
# killed it.
run_bounded() {
  local bound="$1" pid timer watcher status=0 watcher_status=0
  shift
  ( exec "$@" ) >/dev/null 2>&1 &
  pid=$!
  # The timer is a sleep that holds a pipe open, and the watcher reads that pipe: it reads its end
  # only when the timer ends, and then kills the command with SIGKILL, which a tool can't ignore,
  # so the wait for its end is bounded too. It ends with 124 only if there was a command to kill.
  # Both are stopped with SIGKILL and no trap is used: Bash runs one only between two commands, so
  # a signal that comes just before a wait blocks is seen when the wait ends, a whole bound later.
  sleep "$bound" </dev/null 2>/dev/null | {
    while read -r _; do :; done
    kill -KILL "$pid" && exit 124
    exit 0
  } >/dev/null 2>&1 &
  watcher=$!
  # The first process of the job just started, which is the timer; none when it has ended already.
  timer="$(jobs -p %% 2>/dev/null)" || true
  # The waits say nothing themselves: bash otherwise reports a job a signal ended.
  wait "$pid" 2>/dev/null || status=$?
  # 137 is a SIGKILL, the watcher's or another's, and the watcher alone knows which, so it is left
  # to end by itself: with the timer gone it reads the pipe's end, and a command that is already
  # gone it can't kill. After any other end it is stopped before the timer.
  [ "$status" -eq 137 ] || kill -KILL "$watcher" 2>/dev/null || true
  kill -KILL "$timer" 2>/dev/null || true
  # A wait for either of the two answers with the status of their job, which is the watcher's.
  wait "$watcher" 2>/dev/null || watcher_status=$?
  wait "$timer" 2>/dev/null || true
  [ "$status" -ne 137 ] || [ "$watcher_status" -ne 124 ] || return 124
  return "$status"
}

# lsregister lives inside the LaunchServices framework, not on PATH; it is looked up after
# everything on PATH, as forget-builds.sh looks it up.
LAUNCH_SERVICES_SUPPORT=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support
# How long the registration may take, in seconds.
REGISTER_WAIT=30

# Registers the installed bundle $1 and its runtime helper with Launch Services again
# (lsregister -f), so the Dock, Finder and notifications show the icon this version carries:
# Launch Services and the notification service otherwise keep showing the icon they read from an
# earlier bundle under the same identifier. Only a bundle at an installed location,
# ~/Applications/Overcoil.app or /Applications/Overcoil.app compared as written, is registered
# (decision 0035). It is best effort and says what it did in one line: a missing lsregister, one
# that fails and one still running after REGISTER_WAIT seconds, which is killed, are said. It
# returns 0 only when the bundle was registered, so the caller can tell, and the caller goes on
# either way. It restarts nothing; restart_notification_service is a step of its own.
register_with_launch_services() {
  local app="$1" name status=0
  name="$(basename "$0" .sh)"
  case "$app" in
    "$HOME/Applications/Overcoil.app" | "$SHARED_APPLICATIONS/Overcoil.app") ;;
    *)
      echo "$name: $app is not in ~/Applications or /Applications, so it was not registered with Launch Services" >&2
      return 1 ;;
  esac
  run_bounded "$REGISTER_WAIT" env "PATH=$PATH:$LAUNCH_SERVICES_SUPPORT" \
    lsregister -f "$app" "$app/Contents/Library/LoginItems/OvercoilRuntime.app" || status=$?
  case "$status" in
    0)
      printf 'registered %s and its runtime helper with Launch Services, which the Dock, Finder and notifications take their icon from\n' "$app"
      return 0 ;;
    124) echo "$name: Launch Services did not register $app within $REGISTER_WAIT s, so the Dock, Finder and notifications may still show an earlier icon" >&2 ;;
    # The status a command that is not found ends with.
    127) echo "$name: this Mac has no lsregister, so $app was not registered with Launch Services, and the Dock, Finder and notifications may still show an earlier icon" >&2 ;;
    *) echo "$name: Launch Services refused to register $app, so the Dock, Finder and notifications may still show an earlier icon" >&2 ;;
  esac
  return 1
}

# How long the notification service's restart may take, in seconds.
RESTART_WAIT=30
# How many looks, a tenth of a second apart, the service that ran before gets to end: 5 seconds.
SERVICE_END_LOOKS=50

# The process IDs of the current user's notification service, a line each; none when none runs.
notification_service_processes() {
  pgrep -x -U "$(id -u)" usernoted 2>/dev/null || true
}

# Waits, for SERVICE_END_LOOKS looks, until none of the processes $1 names is the notification
# service any more, and fails when one still is. Each look asks for the service by its name, so
# an ID another program took over counts as ended, and a new service, which launchd starts when
# it is next needed, is not waited for.
await_notification_service_end() {
  local before="$1" now pid looks=0 ended
  [ -n "$before" ] || return 0
  while :; do
    now="$(notification_service_processes)"
    now=" ${now//$'\n'/ } "
    ended=1
    for pid in $before; do
      case "$now" in *" $pid "*) ended=0 ;; esac
    done
    [ "$ended" = 0 ] || return 0
    [ "$looks" -lt "$SERVICE_END_LOOKS" ] || return 1
    sleep 0.1
    looks=$((looks + 1))
  done
}

# Restarts macOS's notification service, usernoted, which launchd starts again when it is next
# needed. The service keeps the icon it read for an identifier while it runs, so after Launch
# Services has registered a bundle with a new icon, a notification still shows the earlier one
# until the service restarts. It is called only while no runtime helper runs: one that connected
# to the service before the restart reads its authorization as never asked, gets no prompt when it
# asks, and posts nothing until it starts again. killall only sends the signal, so once it
# succeeded the processes that ran before it are waited for, or a helper started at once could
# still connect to the service that is ending. killall is found on PATH and ends only the current
# user's process; Notification Center is left running. It is best effort and says what it did in
# one line: a killall that fails, such as when no usernoted runs, or is still running after
# RESTART_WAIT seconds, which is killed, is said, and so is a service that hasn't ended once its
# looks are used up, and the caller goes on.
restart_notification_service() {
  local name before status=0
  name="$(basename "$0" .sh)"
  before="$(notification_service_processes)"
  run_bounded "$RESTART_WAIT" killall usernoted || status=$?
  if [ "$status" = 0 ] && ! await_notification_service_end "$before"; then
    echo "$name: macOS’s notification service was asked to restart but has not ended yet, so Overcoil may post no notifications until its runtime starts again" >&2
    return 0
  fi
  case "$status" in
    0) printf 'restarted macOS’s notification service so notifications show the current icon\n' ;;
    124) echo "$name: killall usernoted did not end within $RESTART_WAIT s, so notifications may still show an earlier icon" >&2 ;;
    *) echo "$name: killall usernoted ended with status $status, so macOS’s notification service was not restarted and notifications may still show an earlier icon" >&2 ;;
  esac
  return 0
}

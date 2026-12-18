#!/usr/bin/env bash
# Uninstalls Overcoil for the current user. The installed app's own executable does the part only
# it can: it drains the runtime, so it takes no new runs, and waits for the running ones within a
# bound; only then does it unregister the app's own login item when the person turned on the menu
# bar extra (decision 0015), and then the background item (decisions 0004 and 0040), so an
# uninstall refused for runs still running unregisters nothing. Only after that succeeds are the
# command-line link and the app removed. The step runs only from an installed copy,
# ~/Applications/Overcoil.app or /Applications/Overcoil.app: from anywhere else it refuses, so
# --app naming a copy elsewhere removes nothing.
#
# Every bundle carries this script as Contents/Resources/uninstall.sh, so an Overcoil installed
# from a download or a Homebrew cask uninstalls with
# /Applications/Overcoil.app/Contents/Resources/uninstall.sh. Run from inside an installed copy,
# it uninstalls that copy unless --app names another; run from anywhere else, such as a release
# folder, it uninstalls the copy in ~/Applications or /Applications unless --app names another,
# and refuses when both hold one, since only the person knows which copy they keep. Removing the bundle
# it runs from is safe: the whole script is read before anything is removed, since everything
# after the definitions runs as one function called on the last line, and bash goes on reading
# from the file it opened, which stays readable until it closes it.
#
#   uninstall.sh [--app <installed Overcoil.app>] [--bin <folder of the overcoil link>]
#                [--wait <seconds, 0 to 3600>] [--remove-data]
#
# Kept by default, on purpose: the support directory (~/Library/Application Support/Overcoil),
# which holds the store with the run history, the policy records and every archived command's
# bytes, so nothing archived is lost and a later installation finds it; the keychain items the
# runtime created; every registered folder and the command files in it; the agent configuration
# files the app edited, with their .before-overcoil copies; the inert override launchd keeps for
# the background item, which only an administrator can remove; any inert entry macOS keeps for
# the app's own login item; and the runtime log folder, ~/Library/Logs/Overcoil. The script prints
# them.
#
# The app's step from a second copy, one in the other Applications folder from the installed copy
# (spec/storage/layout.md, one installed copy), leaves both items to the installed copy and
# succeeds, so only that bundle and its link go. --remove-data is refused while an Overcoil stays
# in the other Applications folder, since its runtime uses the data.
#
# With --remove-data, the app's step also removes the privacy records macOS keeps for each
# command's own bundle under the support directory (decision 0028), naming any it can't, and
# deletes the keychain items the runtime created, once the background item is unregistered and no
# runtime answers, and only then is the support directory removed, then the runtime log folder
# (~/Library/Logs/Overcoil), then the defaults domains of the app and the runtime helper
# (dev.overcoil.app, dev.overcoil.runtime) with their files under ~/Library/Preferences, which
# cfprefsd writes back emptied after defaults delete, and their folders under ~/Library/Caches,
# ~/Library/HTTPStorages and ~/Library/Saved Application State, and the updater's
# ~/Library/Caches/Overcoil, before the link and the app. The
# notification permission macOS keeps for Overcoil stays, and the script says where to change it.
# A store without its keychain items, or the items without their store, would put the next
# installation in lockdown, so the two go together: when the keychain step fails, nothing else is
# removed and running the script again takes up the rest. Registered folders, command files and
# agent configuration files are never removed.
#
# With --remove-data and no Overcoil.app at --app's location or at either installed location, an
# earlier uninstall already removed the app and kept its data, so the script removes that data
# itself (decision 0040): once it finds neither Overcoil nor its runtime running, it removes the
# commands' privacy records with lsregister and tccutil as the app's step does, deletes the
# keychain items under the runtime's two services with the security tool, never reading one, and
# then removes the rest as above. When an item can't be deleted, nothing else is removed.
#
# Exit status: 0 uninstalled, 1 refused or failed with the app, its link and the support
# directory still in place, 2 usage.
set -euo pipefail

# The Applications folder for every user of the Mac, the installed location beside
# ~/Applications.
SHARED_APPLICATIONS=/Applications
INSTALLED_LOCATIONS=("$HOME/Applications/Overcoil.app" "$SHARED_APPLICATIONS/Overcoil.app")

# The installed copy this script sits inside, as Contents/Resources/uninstall.sh, if any.
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP=""
case "$HERE" in
  "$HOME/Applications/Overcoil.app/Contents/Resources" | "$SHARED_APPLICATIONS/Overcoil.app/Contents/Resources")
    APP="${HERE%/Contents/Resources}" ;;
esac
BIN="$HOME/.local/bin"
WAIT=()
REMOVE_DATA=()

usage() {
  echo "usage: uninstall.sh [--app <installed Overcoil.app>] [--bin <folder of the overcoil link>] [--wait <seconds, 0 to 3600>] [--remove-data]" >&2
  exit 2
}

while [ $# -gt 0 ]; do
  case "$1" in
    --app) [ $# -ge 2 ] || usage; APP="$2"; shift 2 ;;
    --bin) [ $# -ge 2 ] || usage; BIN="$2"; shift 2 ;;
    --wait) [ $# -ge 2 ] || usage; WAIT=(--wait "$2"); shift 2 ;;
    --remove-data) [ ${#REMOVE_DATA[@]} -eq 0 ] || usage; REMOVE_DATA=(--remove-keychain-items); shift ;;
    *) usage ;;
  esac
done

fail() {
  echo "uninstall: $*" >&2
  exit 1
}

[ "$(uname -s)" = Darwin ] || fail "Overcoil uninstalls only on macOS"
if [ -z "$APP" ]; then
  for installed in "${INSTALLED_LOCATIONS[@]}"; do
    [ -e "$installed" ] || [ -L "$installed" ] || continue
    [ -z "$APP" ] ||
      fail "Overcoil is installed at both $APP and $installed; pass --app with the one to remove"
    APP="$installed"
  done
  APP="${APP:-$HOME/Applications/Overcoil.app}"
fi
APP="${APP%/}"
[ "$(basename "$APP")" = Overcoil.app ] || fail "$APP is not an Overcoil.app"
EXECUTABLE="$APP/Contents/MacOS/Overcoil"
SUPPORT="$HOME/Library/Application Support/Overcoil"
LOGS="$HOME/Library/Logs/Overcoil"
# lsregister lives inside the LaunchServices framework, not on PATH; it is looked up after
# everything on PATH, as bundle-checks.sh looks it up.
LAUNCH_SERVICES_SUPPORT=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support
# The services the runtime files its keychain items under, the secret slots first and the chain
# key and head last, as the app's step removes them.
KEYCHAIN_SERVICES=(dev.overcoil.secret-slots dev.overcoil.policy-chain)
# The status the security tool ends with when no item matches.
SECURITY_NOT_FOUND=44
# More items than any one service holds; a deletion that never runs out stops here.
KEYCHAIN_ITEMS_AT_MOST=10000

# Whether an Overcoil.app is at $APP or at either installed location, as a folder or a link.
any_app() {
  local app
  for app in "$APP" "${INSTALLED_LOCATIONS[@]}"; do
    if [ -e "$app" ] || [ -L "$app" ]; then
      return 0
    fi
  done
  return 1
}

# Removes the privacy records macOS keeps for each command's own bundle under the support
# directory, as the app's step does without an app (decision 0028): each <command id>.app under
# bash/commands and its .removing folder is registered with Launch Services, its records reset
# with tccutil for every service, and registered no more. A bundle whose records can't be
# removed is named, and the step goes on.
remove_privacy_records() {
  local bundle name removed=0 reason
  [ -d "$SUPPORT" ] && [ ! -L "$SUPPORT" ] || return 0
  for bundle in "$SUPPORT/bash/commands"/*.app "$SUPPORT/bash/commands/.removing"/*.app; do
    [ -d "$bundle" ] && [ ! -L "$bundle" ] || continue
    name="$(basename "$bundle" .app)"
    [[ "$name" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]] || continue
    reason=
    if env "PATH=$PATH:$LAUNCH_SERVICES_SUPPORT" lsregister -f "$bundle" >/dev/null 2>&1; then
      tccutil reset All "dev.overcoil.run.$name" >/dev/null 2>&1 || reason="tccutil did not reset them"
      env "PATH=$PATH:$LAUNCH_SERVICES_SUPPORT" lsregister -u "$bundle" >/dev/null 2>&1 ||
        reason="${reason:-Launch Services did not unregister the bundle}"
    else
      reason="Launch Services did not register the bundle"
    fi
    if [ -z "$reason" ]; then
      removed=$((removed + 1))
    else
      printf 'the privacy records macOS keeps for %s couldn’t be removed (%s); remove them in System Settings, Privacy & Security\n' "$bundle" "$reason"
    fi
  done
  if [ "$removed" -eq 1 ]; then
    printf 'removed the privacy records macOS kept for 1 command’s bundle\n'
  else
    printf 'removed the privacy records macOS kept for %s commands’ bundles\n' "$removed"
  fi
}

# Deletes every keychain item filed under the service $1, which holds $2, one at a time with the
# security tool, whose output, which names the item, is discarded. Returns 1 when one can't be
# deleted; the items deleted before it stay deleted, and running the script again takes up the
# rest.
remove_keychain_service() {
  local service="$1" what="$2" count=0 status
  while [ "$count" -lt "$KEYCHAIN_ITEMS_AT_MOST" ]; do
    status=0
    security delete-generic-password -s "$service" >/dev/null 2>&1 || status=$?
    if [ "$status" -eq "$SECURITY_NOT_FOUND" ]; then
      if [ "$count" -eq 1 ]; then
        printf 'removed 1 %s item from the login keychain\n' "$what"
      else
        printf 'removed %s %s items from the login keychain\n' "$count" "$what"
      fi
      return 0
    elif [ "$status" -ne 0 ]; then
      echo "uninstall: the security tool could not delete a keychain item under $service (status $status)" >&2
      return 1
    fi
    count=$((count + 1))
  done
  echo "uninstall: the security tool deleted $count keychain items under $service and still finds more" >&2
  return 1
}

# Removes the support directory, the runtime log folder and what macOS keeps for the app and the
# runtime helper under their bundle identifiers, each saying what it removed or left.
remove_data() {
  if [ -L "$SUPPORT" ]; then
    printf 'left %s, which is a symbolic link, not the support directory\n' "$SUPPORT"
  elif [ -d "$SUPPORT" ]; then
    # Renamed first, as the app is below.
    REMOVING_SUPPORT="$(dirname "$SUPPORT")/.Overcoil.removing.$$"
    mv "$SUPPORT" "$REMOVING_SUPPORT"
    rm -rf "$REMOVING_SUPPORT"
    printf 'removed %s: the store, with the run history, the policy records and the archived commands, the client credentials and the Raycast export\n' "$SUPPORT"
  else
    printf 'found no support directory at %s\n' "$SUPPORT"
  fi
  # The runtime log goes after the support directory, and a link in its place is left.
  if [ -L "$LOGS" ]; then
    printf 'left %s, which is a symbolic link, not the runtime log folder\n' "$LOGS"
  elif [ -d "$LOGS" ]; then
    REMOVING_LOGS="$(dirname "$LOGS")/.Overcoil.removing.$$"
    mv "$LOGS" "$REMOVING_LOGS"
    rm -rf "$REMOVING_LOGS"
    printf 'removed %s: the runtime log\n' "$LOGS"
  fi
  # What macOS keeps for the app and the runtime helper under their bundle identifiers: their
  # defaults domains, deleted through cfprefsd so no cached copy writes keys back, then the
  # domain's file, which cfprefsd writes back emptied after the deletion, in its own time, so the
  # file is looked for again a second after each removal; and their cache, HTTP storage and saved
  # window state folders. Left behind, they make a later first run no first run. A domain that
  # does not exist is skipped, and a link in a file's or folder's place is left.
  local id plist deleted undeleted tries had_file folder
  for id in dev.overcoil.app dev.overcoil.runtime; do
    plist="$HOME/Library/Preferences/$id.plist"
    deleted=
    undeleted=
    if defaults read "$id" >/dev/null 2>&1; then
      if defaults delete "$id" >/dev/null 2>&1; then
        deleted=1
      else
        undeleted=1
        printf 'left the defaults domain %s, which defaults delete did not remove; run defaults delete %s to remove it\n' "$id" "$id"
      fi
    fi
    # A domain defaults did not delete keeps its file, which cfprefsd would write back.
    if [ -n "$undeleted" ]; then
      :
    elif [ -L "$plist" ]; then
      printf 'left %s, which is a symbolic link\n' "$plist"
    elif [ -n "$deleted" ] || [ -e "$plist" ]; then
      tries=0
      had_file=
      while [ "$tries" -lt 3 ]; do
        [ ! -e "$plist" ] || had_file=1
        rm -f "$plist" 2>/dev/null || true
        sleep 1
        [ -e "$plist" ] || break
        tries=$((tries + 1))
      done
      if [ -e "$plist" ]; then
        if [ -n "$deleted" ]; then
          printf 'removed the defaults domain %s, but macOS wrote %s again; rm %s removes it\n' "$id" "$plist" "$plist"
        else
          printf 'left %s, which macOS wrote again; rm %s removes it\n' "$plist" "$plist"
        fi
      elif [ -n "$deleted" ] && [ -n "$had_file" ]; then
        printf 'removed the defaults domain %s and its file %s: the window state and other preferences macOS kept for it\n' "$id" "$plist"
      elif [ -n "$deleted" ]; then
        printf 'removed the defaults domain %s: the window state and other preferences macOS kept for it\n' "$id"
      else
        printf 'removed %s, the defaults file macOS kept for %s\n' "$plist" "$id"
      fi
    fi
    for folder in "$HOME/Library/Caches/$id" "$HOME/Library/HTTPStorages/$id" \
      "$HOME/Library/Saved Application State/$id.savedState"; do
      if [ -L "$folder" ]; then
        printf 'left %s, which is a symbolic link\n' "$folder"
      elif [ -d "$folder" ]; then
        rm -rf "$folder"
        printf 'removed %s\n' "$folder"
      fi
    done
  done
  # The updater's source folder, staged release and outcome (decision 0046).
  folder="$HOME/Library/Caches/Overcoil"
  if [ -L "$folder" ]; then
    printf 'left %s, which is a symbolic link\n' "$folder"
  elif [ -d "$folder" ]; then
    rm -rf "$folder"
    printf 'removed %s: the updater’s source, build and staged release\n' "$folder"
  fi
}

# Removes the command-line link when it points into $APP, and leaves anything else there.
remove_link() {
  LINK_PATH="$BIN/overcoil"
  if [ -L "$LINK_PATH" ] && [ "$(readlink "$LINK_PATH")" = "$APP/Contents/Helpers/overcoil" ]; then
    rm "$LINK_PATH"
    printf 'removed the link %s\n' "$LINK_PATH"
  elif [ -e "$LINK_PATH" ] || [ -L "$LINK_PATH" ]; then
    printf 'left %s, which does not point into %s\n' "$LINK_PATH" "$APP"
  fi
}

# What --remove-data never removes, and what macOS keeps.
say_kept_with_remove_data() {
  printf 'kept every registered folder and the command files in it, which --remove-data never removes\n'
  printf 'kept the agent configuration files Overcoil edited and their .before-overcoil copies, which --remove-data never removes; the overcoil server entry in them is yours to remove\n'
  printf 'macOS keeps the notification permission it gave Overcoil, which no uninstall can remove; change it in System Settings > Notifications\n'
}

# Everything from here runs as one function, which bash reads whole before it starts, so
# removing the bundle this script may sit in removes nothing it still has to read.
main() {
  if [ ! -x "$EXECUTABLE" ]; then
    if [ ${#REMOVE_DATA[@]} -eq 0 ] || any_app; then
      any_app || fail "no installed Overcoil at $APP; pass --app with its location, or --remove-data to remove the data an earlier uninstall kept"
      fail "no installed Overcoil at $APP; pass --app with its location"
    fi
    # No app is left to drain a runtime or to say whether one answers, so a runtime or an app still
    # running, from anywhere, refuses the removal.
    if pgrep -x OvercoilRuntime >/dev/null 2>&1 || pgrep -x Overcoil >/dev/null 2>&1; then
      fail "no Overcoil is installed, but Overcoil or its runtime is still running, so nothing was removed; quit it, then run this again"
    fi
    printf 'found no installed Overcoil, so this removes the data an earlier uninstall kept\n'
    remove_privacy_records
    if ! remove_keychain_service "${KEYCHAIN_SERVICES[0]}" "secret slot" ||
      ! remove_keychain_service "${KEYCHAIN_SERVICES[1]}" "policy chain"; then
      fail "a keychain item could not be deleted, so the support directory was not removed; the lines above say what was, and running this again takes up the rest"
    fi
    remove_data
    remove_link
    say_kept_with_remove_data
    exit 0
  fi

  # Another installed copy's runtime keeps using the data, and the app's step leaves its items.
  if [ ${#REMOVE_DATA[@]} -gt 0 ]; then
    for other in "${INSTALLED_LOCATIONS[@]}"; do
      [ "$other" != "$APP" ] || continue
      if [ -e "$other" ] || [ -L "$other" ]; then
        fail "Overcoil is also installed at $other, whose runtime uses the data --remove-data removes, so nothing was removed; uninstall that copy too, or this one without --remove-data"
      fi
    done
  fi

  # An app left open, with its window or only its menu bar item, would keep running from a bundle
  # that is gone.
  if pgrep -f "^$EXECUTABLE( |\$)" >/dev/null 2>&1; then
    fail "Overcoil is open, in its window or in the menu bar; quit it with Quit Overcoil, in the app menu or in the menu bar item's ⋯ menu, then run this again"
  fi

  # The app's step drains the runtime and only then unregisters the app's own login item and the
  # helper, and with --remove-data removes the commands' privacy records and deletes the keychain
  # items the runtime created, or says why it did not, in which case nothing is removed here.
  set +e
  "$EXECUTABLE" --unregister-background ${REMOVE_DATA[@]+"${REMOVE_DATA[@]}"} ${WAIT[@]+"${WAIT[@]}"}
  status=$?
  set -e
  if [ "$status" -ne 0 ]; then
    [ ${#REMOVE_DATA[@]} -eq 0 ] || fail "the app's step did not complete, so the support directory, the link and the app were not removed; the lines above say what it did, and running this again takes up the rest"
    fail "the background item is still registered, so nothing was removed"
  fi

  if [ ${#REMOVE_DATA[@]} -gt 0 ]; then
    remove_data
  fi

  remove_link

  # Renamed first, so the name is gone at once even while the files are still being removed.
  REMOVING="$(dirname "$APP")/.Overcoil.app.removing.$$"
  mv "$APP" "$REMOVING"
  rm -rf "$REMOVING"
  printf 'removed %s\n' "$APP"

  if [ ${#REMOVE_DATA[@]} -eq 0 ]; then
    printf 'kept %s: the store, with the run history, the policy records and the archived commands\n' "$SUPPORT"
    printf 'kept every registered folder and the command files in it, and the keychain items Overcoil created\n'
    printf 'kept %s: the runtime log\n' "$LOGS"
  else
    say_kept_with_remove_data
  fi
  printf 'launchd keeps an inert override for the background item, which only an administrator can remove\n'
  printf 'macOS may keep an inert entry for the login item that opened Overcoil in the menu bar\n'
}

main "$@"
exit

#!/usr/bin/env bash
# Keeps this clone's git hooks as copies in its own git folder.
#
#   scripts/hooks.sh install    copy .githooks into the clone, for `make setup`
#   scripts/hooks.sh check      say what is missing, out of date or doesn't belong, for `make check`
#
# Git must never run a hook from the work tree: with core.hooksPath naming a tracked folder, checking
# out someone's branch runs that branch's hooks. A copy changes only when a person runs the install.
# The copies still run the checked-out tree's own scripts, so outside code is never checked out here
# at all (AGENTS.md, outside code).
#
# info/overcoil-hooks in the git folder records each copy with its hash. So an install takes away a
# copy .githooks no longer has, such as one made on another branch, and a hook the record doesn't
# know, which a person or another tool made, is never touched: the install names it and stops.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
# Not `git rev-parse --git-path hooks`, which answers core.hooksPath.
common="$(cd "$(git rev-parse --git-common-dir)" && pwd)"
hooks="$common/hooks"
record="$common/info/overcoil-hooks"

hash_of() { git hash-object --no-filters -- "$1"; }
# ours <hook> succeeds for a copy an install made that nobody changed since.
ours() { [ -f "$record" ] && grep -qxF "$(hash_of "$hooks/$1") $1" "$record"; }

# Every file git could run as a hook, its samples aside.
installed() {
  local file
  for file in "$hooks"/*; do
    if [ -e "$file" ] || [ -L "$file" ]; then
      case "$file" in *.sample) ;; *) printf '%s\n' "${file##*/}" ;; esac
    fi
  done
}

# Each configuration file of one worktree, which core.hooksPath can hide in.
worktree_configs() {
  local file
  for file in "$common/config.worktree" "$common"/worktrees/*/config.worktree; do
    [ ! -f "$file" ] || printf '%s\n' "$file"
  done
}

case "${1:-}" in
  install)
    unknown=""
    while IFS= read -r hook; do
      [ -n "$hook" ] || continue
      if ! ours "$hook" && ! cmp -s "$hooks/$hook" ".githooks/$hook"; then unknown="$unknown$hook"$'\n'; fi
    done <<<"$(installed)"
    if [ -n "$unknown" ]; then
      echo "hooks: this clone has hooks this script didn't make, so nothing was installed:" >&2
      while IFS= read -r hook; do
        [ -z "$hook" ] || printf 'hooks:   %s; read it, and remove it with: rm %q\n' "$hook" "$hooks/$hook" >&2
      done <<<"$unknown"
      exit 1
    fi
    # Status 5 is a configuration that has no such setting.
    git config --local --unset-all core.hooksPath || [ $? = 5 ]
    while IFS= read -r file; do
      [ -z "$file" ] || git config --file "$file" --unset-all core.hooksPath || [ $? = 5 ]
    done <<<"$(worktree_configs)"
    if elsewhere="$(git config --get core.hooksPath)"; then
      echo "hooks: your git configuration sets core.hooksPath to $elsewhere, so git won't run this clone's hooks; unset it there first" >&2
      exit 1
    fi
    mkdir -p "$hooks" "${record%/*}"
    while IFS= read -r hook; do
      if [ -n "$hook" ] && [ ! -f ".githooks/$hook" ]; then
        rm -f "$hooks/$hook"
        echo "removed the $hook hook, which .githooks doesn't have"
      fi
    done <<<"$(installed)"
    : >"$record"
    for hook in .githooks/*; do
      install -m 755 "$hook" "$hooks/${hook##*/}"
      echo "$(hash_of "$hook") ${hook##*/}" >>"$record"
    done
    echo "git hooks copied into $hooks" ;;
  check)
    # A CI runner makes no commits.
    [ -z "${CI:-}" ] || exit 0
    if set_to="$(git config --get core.hooksPath)"; then
      echo "hooks: core.hooksPath is $set_to, so git runs hooks from there; run make setup" >&2
    fi
    while IFS= read -r file; do
      if [ -n "$file" ] && set_to="$(git config --file "$file" --get core.hooksPath)"; then
        echo "hooks: core.hooksPath is $set_to in a worktree's own configuration, $file; run make setup" >&2
      fi
    done <<<"$(worktree_configs)"
    for hook in .githooks/*; do
      if ! cmp -s "$hook" "$hooks/${hook##*/}" || [ ! -x "$hooks/${hook##*/}" ]; then
        echo "hooks: this clone's ${hook##*/} hook is missing or out of date; read .githooks, then run make setup" >&2
      fi
    done
    while IFS= read -r hook; do
      if [ -n "$hook" ] && [ ! -f ".githooks/$hook" ]; then
        echo "hooks: git runs a $hook hook in this clone that .githooks doesn't have; read $hooks/$hook, then run make setup" >&2
      fi
    done <<<"$(installed)" ;;
  *) echo "usage: hooks.sh install | check" >&2; exit 2 ;;
esac

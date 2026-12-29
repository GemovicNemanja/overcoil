#!/usr/bin/env bash
# Repository convention checks behind `make check`, the git hooks and CI (AGENTS.md §9 and §10).
#
#   scripts/check-conventions.sh                  check tracked files (the default)
#   scripts/check-conventions.sh subject <text>   check a commit subject or pull request title
#   scripts/check-conventions.sh branch <name>    check a topic branch name
#   scripts/check-conventions.sh address          check the addresses the next commit would carry
#   scripts/check-conventions.sh pr               check a pull request described by CI's environment
set -euo pipefail
export LC_ALL=C

cd "$(git rev-parse --show-toplevel)"

TYPES='feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert'
EMOJI='[\x{1F000}-\x{1FAFF}\x{2600}-\x{27BF}\x{2B50}\x{2B55}\x{FE0F}]'
# The test executables kept apart from a crate's tests/it/main.rs, each because its tests signal
# their own process (AGENTS.md §6).
TEST_EXECUTABLES_APART='crates/cli/tests/signals/main.rs'
# The shapes of internal identifiers, which mean nothing to a reader here.
# The UI series is matched in capitals only, even in a branch name, where a lowercase ui- before a
# word is an ordinary phrase.
PLAN_IDS='\bP0-[0-9]+\b|\b[AB][1-9]\b|\bD1\b|\b[FJKLNPQY][1-9]\b|\bM[1-9]\.[1-9][0-9]*\b|\b[Pp]hase [0-9]\b|\bTrack [AB]\b|(?-i:\bUI-[a-z]+(?:-[a-z]+)*\b)'

err() { printf 'conventions: %s\n' "$*" >&2; }

# perl_match <i or empty> <pattern> <text> succeeds when the text matches the pattern.
perl_match() {
  perl -CSA -e 'my ($flags, $re, $text) = @ARGV; exit((($flags eq "i") ? $text =~ /$re/i : $text =~ /$re/) ? 0 : 1)' "$1" "$2" "$3"
}

check_subject() {
  local subject="$1" summary ok=0
  if ! printf '%s' "$subject" | grep -Eq "^($TYPES)(\([a-z0-9][a-z0-9-]*\))?!?: [^ ]"; then
    err "'$subject': write <type>(<optional-scope>): <summary>, with a type from ${TYPES//|/, }"
    return 1
  fi
  summary="${subject#*: }"
  case "$summary" in [[:upper:]]*) err "'$subject': start the summary with a lowercase letter"; ok=1 ;; esac
  case "$summary" in *.) err "'$subject': drop the trailing period"; ok=1 ;; esac
  perl -CSA -e 'exit(length($ARGV[0]) < 70 ? 0 : 1)' "$subject" \
    || { err "'$subject': keep it under 70 characters"; ok=1; }
  if perl_match "" "$EMOJI" "$subject"; then err "'$subject': remove the emoji"; ok=1; fi
  if perl_match "" "$PLAN_IDS" "$subject"; then err "'$subject': remove plan identifiers"; ok=1; fi
  return $ok
}

check_branch() {
  local branch="$1" ok=0
  printf '%s' "$branch" | grep -Eq "^($TYPES)/[a-z0-9]+(-[a-z0-9]+)*$" \
    || { err "'$branch': name topic branches <type>/<short-title>, lowercase and hyphenated"; ok=1; }
  if perl_match i "$PLAN_IDS" "$branch"; then err "'$branch': remove plan identifiers"; ok=1; fi
  return $ok
}

check_files() {
  local dir ok=0
  if [ ! -L CLAUDE.md ] || [ "$(readlink CLAUDE.md)" != "AGENTS.md" ]; then
    err "CLAUDE.md must be a symlink to AGENTS.md"
    ok=1
  fi
  [ -f .cursor/rules/000-core.mdc ] || { err "missing the Cursor mirror .cursor/rules/000-core.mdc"; ok=1; }
  for dir in crates/*/; do
    [ -d "$dir" ] || continue
    [ -f "${dir}CLAUDE.md" ] || { err "missing ${dir}CLAUDE.md"; ok=1; }
  done
  # Integration tests are modules of a crate's one test executable, tests/it/main.rs, which the
  # crate's Cargo.toml names after the crate (AGENTS.md §6): a file directly under tests/ or another
  # main.rs would link an executable of its own, and a file no `mod` declares never compiles. A test
  # that signals its own process is the one kind kept in an executable apart, named here.
  git ls-files -z -- ':(glob)crates/*/tests/**/*.rs' | APART="$TEST_EXECUTABLES_APART" perl -e '
    my $bad = 0;
    my %apart = map { $_ => 1 } split " ", $ENV{APART};
    local $/ = "\0";
    while (my $file = <STDIN>) {
      chomp $file;
      if ($file =~ m{^crates/[^/]+/tests/[^/]+\.rs$}) {
        print STDERR "conventions: $file: make it a module of tests/it/main.rs, not a test executable of its own\n";
        $bad = 1;
        next;
      }
      my ($dir, $name) = $file =~ m{^(.*)/([^/]+)\.rs$};
      if ($name eq "main" && $dir =~ m{^(crates/([^/]+))/tests/([^/]+)$}) {
        my ($crate_dir, $crate, $tests) = ($1, $2, $3);
        next if $apart{$file};
        if ($tests ne "it") {
          print STDERR "conventions: $file: make its tests modules of $crate_dir/tests/it/main.rs, not a second test executable\n";
          $bad = 1;
          next;
        }
        my $named = 0;
        if (open(my $fh, "<", "$crate_dir/Cargo.toml")) {
          local $/;
          my $manifest = <$fh>;
          close $fh;
          for my $target ($manifest =~ m{^\[\[test\]\]\s*\n((?:(?!\[).*\n?)*)}mg) {
            $named = 1 if $target =~ m{^name\s*=\s*"\Q$crate\E"\s*$}m
              && $target =~ m{^path\s*=\s*"tests/it/main\.rs"\s*$}m;
          }
        }
        next if $named;
        print STDERR "conventions: $crate_dir/Cargo.toml: name tests/it/main.rs after the crate, with a [[test]] whose name is \"$crate\" and path is \"tests/it/main.rs\"\n";
        $bad = 1;
        next;
      }
      ($dir, $name) = $dir =~ m{^(.*)/([^/]+)$} if $name eq "mod";
      my ($parent) = grep { -f } ("$dir/main.rs", "$dir/mod.rs", "$dir.rs");
      my $declared = 0;
      if (defined $parent && open(my $fh, "<", $parent)) {
        local $/ = "\n";
        while (<$fh>) { $declared = 1 if /^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\Q$name\E\s*;/ }
        close $fh;
      }
      next if $declared;
      print STDERR "conventions: $file: declare it with `mod $name;` in its parent module, or it never compiles\n";
      $bad = 1;
    }
    exit $bad;' || ok=1
  git ls-files -z | EMOJI="$EMOJI" PLAN_IDS="$PLAN_IDS" perl -CS -e '
    my ($emoji, $plan, $bad) = (qr/$ENV{EMOJI}/, qr/$ENV{PLAN_IDS}/, 0);
    local $/ = "\0";
    while (my $file = <STDIN>) {
      chomp $file;
      next if -l $file || !-f $file || -B $file;
      my $plan_ids_allowed = $file =~ m{(?:^|/)fixtures/};
      open(my $fh, "<:encoding(UTF-8)", $file) or next;
      local $/ = "\n";
      while (my $line = <$fh>) {
        if ($line =~ $emoji) { print STDERR "conventions: $file:$.: remove the emoji\n"; $bad = 1 }
        if (!$plan_ids_allowed && $line =~ $plan) { print STDERR "conventions: $file:$.: remove the plan identifier \"$&\"\n"; $bad = 1 }
      }
      close $fh;
    }
    exit $bad;' || ok=1
  # The core's generated bindings declare a `State`, so a Swift file that imports OvercoilCore
  # names SwiftUI's property wrapper in full: newer Xcode resolves a bare `@State` and older Xcode,
  # the CI runner's, refuses it as ambiguous.
  git ls-files -z -- ':(glob)apps/**/*.swift' | perl -e '
    my $bad = 0;
    local $/ = "\0";
    while (my $file = <STDIN>) {
      chomp $file;
      next if -l $file || !-f $file;
      open(my $fh, "<", $file) or next;
      local $/ = "\n";
      my @lines = <$fh>;
      close $fh;
      next unless grep { /^\s*import\s+OvercoilCore\b/ } @lines;
      for my $n (0 .. $#lines) {
        next unless $lines[$n] =~ /(?<![\w.])\@State\b/;
        printf STDERR "conventions: %s:%d: write \@SwiftUI.State; the core declares a State\n", $file, $n + 1;
        $bad = 1;
      }
    }
    exit $bad;' || ok=1
  return $ok
}

# check_commit_address <where> <address> refuses an address that isn't one of GitHub's no-reply ones:
# a commit's author and committer lines are public for good (AGENTS.md §9). The message leaves the
# address out, since a refusal is often pasted into a report.
check_commit_address() {
  case "$2" in
    *@users.noreply.github.com | noreply@github.com) return 0 ;;
  esac
  err "$1: use your GitHub no-reply address, <id>+<login>@users.noreply.github.com; set it with git config user.email"
  return 1
}

# The addresses git would write into the next commit, from the environment or the configuration.
check_address() {
  local role ident ok=0
  for role in author committer; do
    case "$role" in
      author) ident="$(git var GIT_AUTHOR_IDENT)" ;;
      committer) ident="$(git var GIT_COMMITTER_IDENT)" ;;
    esac || { err "git names no $role"; return 1; }
    ident="${ident##*<}"
    check_commit_address "the commit's $role" "${ident%%>*}" || ok=1
  done
  return $ok
}

check_pr() {
  local section subject ok=0
  check_subject "${PR_TITLE:?}" || ok=1
  check_branch "${HEAD_REF:?}" || ok=1
  local body newline=$'\n'
  # Matched in the shell rather than through a pipeline: a `grep -q` that exits on the first match
  # leaves the writer before it with a broken pipe, which `pipefail` reports as a missing section.
  # The newlines go outside the substitution, which drops trailing newlines, so a heading on the
  # body's first or last line still sits between two.
  body="$newline$(printf '%s' "${PR_BODY-}" | tr -d '\r')$newline"
  for section in '## Summary' '## Why' '## Test plan'; do
    case "$body" in
      *"$newline$section$newline"*) ;;
      *) err "the pull request body needs a '$section' section"; ok=1 ;;
    esac
  done
  # The range is expanded and listed here rather than inside a process substitution, whose failure
  # the shell never sees: an unset variable or a range git can't list would check no subject and
  # pass. Each subject is listed after a '>', so an empty one still makes a line.
  local range subjects addresses commit author committer
  range="${BASE_SHA:?}..${HEAD_SHA:?}"
  subjects="$(git log --no-merges --format='>%s' "$range")" \
    || { err "git can't list the commits in $range"; ok=1; subjects=; }
  if [ -n "$subjects" ]; then
    while IFS= read -r subject; do
      check_subject "${subject#>}" || ok=1
    done <<< "$subjects"
    # A merge commit carries its maker's address too.
    addresses="$(git log --format='%h|%ae|%ce' "$range")"
    while IFS='|' read -r commit author committer; do
      check_commit_address "commit $commit's author" "$author" || ok=1
      check_commit_address "commit $commit's committer" "$committer" || ok=1
    done <<< "$addresses"
  fi
  return $ok
}

case "${1:-files}" in
  files) check_files ;;
  subject) check_subject "${2:?usage: check-conventions.sh subject <text>}" ;;
  branch) check_branch "${2:?usage: check-conventions.sh branch <name>}" ;;
  address) check_address ;;
  pr) check_pr ;;
  *) err "unknown check '$1'"; exit 2 ;;
esac

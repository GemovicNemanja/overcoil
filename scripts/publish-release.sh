#!/usr/bin/env bash
# Publishes one tested release: a signed tag on the commit the package was built from, a GitHub
# release page with the package's zip, and the Homebrew tap's cask.
#
#   scripts/publish-release.sh --package <folder> [--remote <url>] [--tap <url>] [--push]
#   scripts/publish-release.sh --package <folder> [--remote <url>] [--tap <url>] --release-page-only
#   scripts/publish-release.sh --package <folder> [--remote <url>] [--tap <url>] --tap-only
#
# Only the owner, or the owner's session on their yes to this version, runs it (AGENTS.md §9).
#
# <folder> is the release package `make release` built and the owner tested: its BUILD record, the
# notarized app as Overcoil-<version>.zip and that zip's Overcoil-<version>.zip.sha256. The commit
# is the one BUILD names, and everything else is read from that commit in a fresh clone of the
# remote, never from the checkout this runs in: the version from Cargo.toml, its section from
# CHANGELOG.md, the release keys and the cask template.
#
# It refuses, before anything is pushed:
#   - a package whose BUILD names no whole commit, another version than the commit's, `notarized no`
#     or no zip, a missing zip or checksum file, and a zip whose SHA-256 differs from either the
#     checksum file's or the BUILD record's;
#   - a commit that isn't on the remote's main branch, or that another release tag already names;
#   - a version the remote already holds a tag for;
#   - a version CHANGELOG.md has no section for, or an empty one;
#   - a commit whose own scripts/check-private.sh --secrets fails, or release notes or a tag message
#     its --text refuses, each with this checkout's list of private words;
#   - a missing release key, no key in scripts/release-signers, and a key that file doesn't name;
#   - a checkout whose user.name is empty or whose user.email is no GitHub no-reply address;
#   - a cask template without its placeholders, and a tap that is the remote itself.
# Nothing reads or rebuilds the app: it is published as `make release` left it.
#
# The tag is v<version>, signed with the release key through git's SSH signing and verified against
# scripts/release-signers before anything is pushed (decision 0046). Its message carries the
# trailers Overcoil-Release, the version, and Overcoil-Zip-SHA256, the zip's SHA-256, so the
# signature covers the download an update installs and not only the source. The key is the private
# key file OC_RELEASE_KEY names; there is no default. Installed copies trust exactly this form, so
# changing it strands them.
#
# Without --push it stops there and says where the tag, the notes and the cask are, to read. With
# --push it pushes the tag, and no branch, then creates the release page v<version>, titled
# "Overcoil <version>", with the section as its notes and the zip and its checksum file as its two
# assets. Last, once the page and its download exist, it writes Casks/overcoil.rb in the tap from
# scripts/homebrew/overcoil.rb, with the version and the zip's SHA-256 in place of @VERSION@ and
# @SHA256@, and pushes it to the tap's main branch as one commit, "overcoil <version>". A tap
# already holding that cask is left alone.
#
# With --release-page-only it creates the page alone, for a version whose tag the remote already
# holds on this commit, then updates the tap. With --tap-only it updates the tap alone, for such a
# version. When a step fails after a push, the script prints the command that finishes the release.
#
# The remote is OC_RELEASE_REMOTE or this checkout's origin, and the tap OC_TAP_REMOTE or
# homebrew-tap beside it, reached the same way. The tag and the tap's commit carry this checkout's
# user.name and user.email, which must be a GitHub no-reply address, since both are public. gh runs with the token of the account the
# repository belongs to, which is read before anything is pushed and never printed.
set -euo pipefail
export LC_ALL=C

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REMOTE="${OC_RELEASE_REMOTE:-$(git -C "$REPO" remote get-url origin 2>/dev/null || true)}"
TAP="${OC_TAP_REMOTE:-}"
PACKAGE=""
RELEASE_KEY="${OC_RELEASE_KEY:-}"
PUSH=0
PAGE_ONLY=0
TAP_ONLY=0
AUTHOR_NAME="$(git -C "$REPO" config user.name || true)"
AUTHOR_EMAIL="$(git -C "$REPO" config user.email || true)"

die() { echo "publish: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --package) PACKAGE="${2:?--package needs a folder}"; shift 2 ;;
    --remote) REMOTE="${2:?--remote needs a url}"; shift 2 ;;
    --tap) TAP="${2:?--tap needs a url}"; shift 2 ;;
    --push) PUSH=1; shift ;;
    --tap-only) TAP_ONLY=1; shift ;;
    --release-page-only) PAGE_ONLY=1; shift ;;
    *) die "unknown argument $1 (usage: publish-release.sh --package <folder> [--remote <url>] [--tap <url>] [--push | --release-page-only | --tap-only])" ;;
  esac
done
[ $((PUSH + PAGE_ONLY + TAP_ONLY)) -le 1 ] || die "give one of --push, --release-page-only and --tap-only"

[ -n "$REMOTE" ] || die "this checkout has no origin; name the repository with --remote"
if [ -z "$TAP" ]; then
  TAP="${REMOTE%/}"
  TAP="${TAP%/*}/homebrew-tap.git"
fi
[ "$TAP" != "$REMOTE" ] || die "the tap is the repository itself ($REMOTE)"

[ -n "$AUTHOR_NAME" ] || die "this checkout has no user.name for the tag and the tap's commit"
case "$AUTHOR_EMAIL" in
  *@users.noreply.github.com) ;;
  *) die "this checkout's user.email is no GitHub no-reply address, and the tag and the tap's commit are public; set it with git config user.email" ;;
esac

# The release package, as `make release` left it: its own files must agree with each other first.
[ -n "$PACKAGE" ] || die "--package names the release package to publish, the folder make release wrote with BUILD and Overcoil-<version>.zip"
PACKAGE="$(cd "$PACKAGE" 2>/dev/null && pwd)" || die "no package folder $PACKAGE"
[ -f "$PACKAGE/BUILD" ] || die "$PACKAGE holds no BUILD record"
build_field() { awk -v key="$1" '$1 == key { sub(/^[^ ]+ /, ""); print; exit }' "$PACKAGE/BUILD"; }
commit="$(build_field commit)"
printf '%s' "$commit" | grep -Eqx '[0-9a-f]{40}' ||
  die "the package was built from ${commit:-no named commit}, which names no whole commit; build it again from a clean checkout"
version="$(build_field version)"
printf '%s' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+' ||
  die "the package's BUILD names no version: '$version'"
tag="v$version"
notarized="$(build_field notarized)"
[ "$notarized" = yes ] ||
  die "the package is not notarized (its BUILD says ${notarized:+notarized }${notarized:-nothing about notarization}); build it again with notarization"
zip_name="Overcoil-$version.zip"
zip="$PACKAGE/$zip_name"
sums="$zip.sha256"
[ -f "$zip" ] || die "$PACKAGE holds no $zip_name"
[ -f "$sums" ] || die "$PACKAGE holds no $zip_name.sha256"
listed="$(awk -v name="$zip_name" 'NF == 2 && $2 == name { print $1 }' "$sums")"
printf '%s' "$listed" | grep -Eqx '[0-9a-f]{64}' || die "$zip_name.sha256 names no SHA-256 of $zip_name"
recorded="$(build_field zip)"
[ "$recorded" = "$zip_name $listed" ] ||
  die "the BUILD record names the zip as '${recorded:-nothing}', not '$zip_name $listed' as its checksum file does"
actual="$(shasum -a 256 "$zip" | awk '{ print $1 }')"
[ "$actual" = "$listed" ] || die "$zip_name has the SHA-256 $actual, not the $listed its checksum file names"

# The GitHub repository the remote names, owner/name, for gh.
github_repo="${REMOTE%/}"
github_repo="${github_repo%.git}"
github_repo="${github_repo##*:}"
github_repo="$(basename "$(dirname "$github_repo")")/$(basename "$github_repo")"
gh_user="${github_repo%%/*}"

work="$(mktemp -d "${TMPDIR:-/tmp}/overcoil-release.XXXXXX")"
clone="$work/clone"
notes="$work/notes.md"

git clone --quiet "$REMOTE" "$clone" || die "cloning $REMOTE failed"
git -C "$clone" rev-parse --verify --quiet "$commit^{commit}" >/dev/null ||
  die "$REMOTE holds no commit $commit, which the package was built from"
git -C "$clone" merge-base --is-ancestor "$commit" refs/remotes/origin/main ||
  die "the package was built from $commit, which isn't on the main branch of $REMOTE"
at_commit() { git -C "$clone" show "$commit:$1" 2>/dev/null; }

named="$(at_commit Cargo.toml | sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' | head -n 1)"
[ -n "$named" ] || die "no [workspace.package] version in Cargo.toml at $commit"
[ "$version" = "$named" ] ||
  die "the package is version $version, but Cargo.toml at $commit says $named"

# The cask the tap gets: the template at the commit with this version and the zip's hash.
cask_template="$(at_commit scripts/homebrew/overcoil.rb)" ||
  die "no scripts/homebrew/overcoil.rb at $commit"
case "$cask_template" in
  *@VERSION@*@SHA256@* | *@SHA256@*@VERSION@*) ;;
  *) die "scripts/homebrew/overcoil.rb at $commit has no @VERSION@ or no @SHA256@ to fill in" ;;
esac
cask="${cask_template//@VERSION@/$version}"
cask="${cask//@SHA256@/$listed}"

# The version's section of CHANGELOG.md at the commit, without its heading and the blank lines
# around it. The working tree's copy is never read: the notes are the ones the release carries.
changelog="$(at_commit CHANGELOG.md)" || die "no CHANGELOG.md at $commit"
status=0
printf '%s\n' "$changelog" | awk -v head="## $version - " '
  index($0, head) == 1 { found = 1; next }
  found && /^## / { exit }
  found { lines[++n] = $0 }
  END {
    if (!found) exit 3
    first = 1
    while (first <= n && lines[first] ~ /^[[:space:]]*$/) first++
    last = n
    while (last >= first && lines[last] ~ /^[[:space:]]*$/) last--
    for (i = first; i <= last; i++) print lines[i]
  }
' >"$notes" || status=$?
[ "$status" != 3 ] || die "CHANGELOG.md at $commit has no section for $version (## $version - <YYYY-MM-DD>)"
[ "$status" = 0 ] || die "cannot read CHANGELOG.md at $commit"
[ -s "$notes" ] || die "CHANGELOG.md at $commit has an empty section for $version"

# Read before anything is pushed, so a push never goes out without the token for its page.
token=""
if [ "$PUSH" = 1 ] || [ "$PAGE_ONLY" = 1 ]; then
  token="$(gh auth token --hostname github.com --user "$gh_user" 2>/dev/null)" ||
    die "gh holds no token for $gh_user on github.com"
  [ -n "$token" ] || die "gh holds no token for $gh_user on github.com"
fi

# Writes the cask into the tap and pushes it, unless the tap already holds it. Each step checks
# its own status: the callers run it under ||, where set -e no longer stops on a failure.
bump_tap() {
  local tap_clone="$work/tap"
  rm -rf "$tap_clone"
  git clone --quiet "$TAP" "$tap_clone" 2>/dev/null || return 1
  (
    cd "$tap_clone" || exit 1
    git checkout --quiet -B main || exit 1
    if git rev-parse --verify --quiet refs/remotes/origin/main >/dev/null; then
      git reset --quiet --hard origin/main || exit 1
    fi
    mkdir -p Casks || exit 1
    printf '%s\n' "$cask" >Casks/overcoil.rb || exit 1
    git add Casks/overcoil.rb || exit 1
    if git diff --cached --quiet; then
      echo "publish: the tap already holds the cask of Overcoil $version"
      exit 0
    fi
    GIT_AUTHOR_NAME="$AUTHOR_NAME" GIT_AUTHOR_EMAIL="$AUTHOR_EMAIL" \
    GIT_COMMITTER_NAME="$AUTHOR_NAME" GIT_COMMITTER_EMAIL="$AUTHOR_EMAIL" \
      git commit --quiet --message "overcoil $version" || exit 1
    git push --quiet origin main || exit 1
    echo "publish: updated the tap's cask to Overcoil $version"
  )
}

# The command that finishes a release from the step `$1` names, after an earlier one went out.
finish_with() {
  local rerun
  rerun="$(printf '%q ' "$REPO/scripts/publish-release.sh" --package "$PACKAGE" --remote "$REMOTE" --tap "$TAP" "$1")"
  printf '%s' "${rerun% }"
}

# The published tag must be the release this package is: on its commit, naming its zip.
require_published_tag() {
  local at hash
  at="$(git -C "$clone" rev-parse --verify --quiet "refs/tags/$tag^{commit}")" ||
    die "$REMOTE holds no $tag, so there is no published version to $1"
  [ "$at" = "$commit" ] || die "$tag is on $at, but the package was built from $commit"
  hash="$(git -C "$clone" for-each-ref --format='%(contents:trailers:key=Overcoil-Zip-SHA256,valueonly)' "refs/tags/$tag" | sed '/^[[:space:]]*$/d')"
  [ "$hash" = "$listed" ] || die "$tag names the zip ${hash:-nothing}, but the package's is $listed"
}

if [ "$TAP_ONLY" = 1 ]; then
  require_published_tag "give the tap"
  bump_tap || die "updating the tap $TAP failed"
  rm -rf "$work"
  exit 0
fi

create_page() {
  GH_TOKEN="$token" gh release create "$tag" -R "$github_repo" --verify-tag \
    --title "Overcoil $version" --notes-file "$notes" "$zip" "$sums" >/dev/null
}

if [ "$PAGE_ONLY" = 1 ]; then
  require_published_tag "give a page"
  create_page || die "creating the release page for $tag on $github_repo failed"
  echo "publish: created the release page for Overcoil $version ($tag) on $github_repo"
  bump_tap || die "the release page is created, but updating the tap $TAP failed; update it alone with: $(finish_with --tap-only)"
  rm -rf "$work"
  exit 0
fi

if git -C "$clone" rev-parse --verify --quiet "refs/tags/$tag" >/dev/null; then
  die "$REMOTE already holds $tag"
fi
released="$(git -C "$clone" tag --list 'v*' --points-at "$commit" | head -n 1)"
[ -z "$released" ] || die "$commit is already released as $released"

# The release key the bundle at the commit pins, which the tag must verify against.
signers="$work/release-signers"
at_commit scripts/release-signers >"$signers" ||
  die "no scripts/release-signers at $commit"
grep -v '^[[:space:]]*#' "$signers" | grep -q '[^[:space:]]' ||
  die "scripts/release-signers at $commit holds no release key, so no updater could trust $tag; add the key's line first"
[ -n "$RELEASE_KEY" ] || die "OC_RELEASE_KEY is not set; set it to the release key's private key file"
[ -f "$RELEASE_KEY" ] || die "no release key at $RELEASE_KEY; set OC_RELEASE_KEY to the private key file"

cd "$clone"
git checkout --quiet --detach "$commit"
[ -x scripts/check-private.sh ] || die "no scripts/check-private.sh at $commit"
# The checkout's own list of private words, which a clone never carries.
words="$(git -C "$REPO" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)/info/private-words"
if [ -f "$words" ]; then mkdir -p .git/info; cp "$words" .git/info/private-words; fi
scripts/check-private.sh --secrets || die "$commit holds something this repository must not; nothing was pushed"
message="Overcoil $version

Overcoil-Release: $version
Overcoil-Zip-SHA256: $listed"
printf '%s\n' "$message" "$AUTHOR_NAME" | scripts/check-private.sh --text - || die "the tag's message holds something private; nothing was pushed"
scripts/check-private.sh --text "$notes" || die "the release notes hold something private; nothing was pushed"

GIT_COMMITTER_NAME="$AUTHOR_NAME" GIT_COMMITTER_EMAIL="$AUTHOR_EMAIL" \
  git -c gpg.format=ssh -c user.signingkey="$RELEASE_KEY" tag --sign "$tag" "$commit" --file - <<<"$message" ||
  die "signing $tag with $RELEASE_KEY failed"
git -c gpg.ssh.allowedSignersFile="$signers" verify-tag "$tag" >/dev/null 2>&1 ||
  die "$tag doesn't verify against scripts/release-signers at $commit, so $RELEASE_KEY isn't the release key; nothing was pushed"

if [ "$PUSH" = 1 ]; then
  git push --quiet origin "refs/tags/$tag"
  echo "publish: pushed $tag, on $commit, to $REMOTE"
  create_page ||
    die "$tag is pushed, but creating its release page on $github_repo failed; create the page and update the tap with: $(finish_with --release-page-only)"
  echo "publish: created the release page for Overcoil $version ($tag) on $github_repo"
  bump_tap ||
    die "Overcoil $version is pushed with its release page, but updating the tap $TAP failed; update it alone with: $(finish_with --tap-only)"
  rm -rf "$work"
else
  printf '%s\n' "$cask" >"$work/overcoil.rb"
  echo "publish: tagged $commit as $tag in $clone, with its notes in $notes and its cask in $work/overcoil.rb; nothing was pushed (pass --push)"
fi

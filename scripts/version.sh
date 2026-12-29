# The product version and build number a bundle carries, sourced by embed-executables.sh and
# build-release.sh with REPO set to the repository root. It sets PRODUCT_VERSION and
# BUILD_NUMBER, or fails.
#
# PRODUCT_VERSION is the workspace version in Cargo.toml, the one value every executable
# compiles in through CARGO_PKG_VERSION, so the bundle's CFBundleShortVersionString and the
# versions `overcoil --version`, `overcoil-runtime --version` and the runtime's hello report
# can only agree. BUILD_NUMBER is CFBundleVersion: the number of commits reachable from HEAD,
# above BUILD_BASE, which grows with every commit on the branch a release is built from and is the
# same for the same commit wherever it is built. A short commit hash is not ordered, and a timestamp differs
# between two builds of one commit.

product_version() {
  awk -F'"' '
    /^\[workspace\.package\]/ { in_package = 1; next }
    /^\[/ { in_package = 0 }
    in_package && /^version[[:space:]]*=/ { print $2; exit }
  ' "$REPO/Cargo.toml"
}

PRODUCT_VERSION="$(product_version)"
printf '%s' "$PRODUCT_VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' ||
  { echo "version: Cargo.toml's [workspace.package] version is not <major>.<minor>.<patch>: '$PRODUCT_VERSION'" >&2; exit 1; }

# Builds up to 0.11.4 counted a longer history than this repository's, up to a little over 3000
# commits, so the count starts above it: of two copies of one version, macOS and the app take the
# one with the higher build number as the newer.
BUILD_BASE=4000

BUILD_NUMBER="$(git -C "$REPO" rev-list --count HEAD 2>/dev/null)" ||
  { echo "version: the build number is the commit count, which needs a git checkout at $REPO" >&2; exit 1; }
case "$BUILD_NUMBER" in
  '' | *[!0-9]*)
    echo "version: git rev-list gave no commit count: '$BUILD_NUMBER'" >&2
    exit 1 ;;
esac
BUILD_NUMBER=$((BUILD_BASE + BUILD_NUMBER))

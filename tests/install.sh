#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Exercise the standalone installer's public entry point without network or sudo.
set -euo pipefail
unset CDPATH
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
[[ -x $repo/install.sh ]] || { printf 'Missing executable install.sh\n' >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export HOME="$work/test home" TMPDIR="$work/tmp" LOG="$work/calls"
export PATH="$work/bin:/usr/bin:/bin"
unset CARGO_HOME CARGO_INSTALL_ROOT
mkdir -p "$HOME" "$TMPDIR" "$work/bin" "$work/source tree"
cp "$repo/install.sh" "$repo/Cargo.toml" "$repo/Cargo.lock" "$work/source tree/"
export SOURCE="$work/source tree"
cd "$HOME"
installer="$SOURCE/install.sh"

stub() {
  printf '#!/usr/bin/env bash\nset -euo pipefail\n%s\n' "$2" > "$work/bin/$1"
  chmod +x "$work/bin/$1"
}
for cmd in git sudo omarchy systemctl makepkg pacman jq; do
  stub "$cmd" 'echo "unexpected ${0##*/}" >> "$LOG"; exit 99'
done
stub cargo '
  echo cargo >> "$LOG"
  [[ $1 == install && $2 == --locked && $3 == --path && $4 == "$SOURCE" ]]
  [[ $# == 6 && $5 == --root && $6 == "${CARGO_INSTALL_ROOT:-$HOME/.cargo}" ]]
  [[ -z ${FAIL_CARGO:-} ]] || exit 17
  mkdir -p "$6/bin"
  printf "#!/bin/sh\necho rusty-hwinfo-test\n" > "$6/bin/rusty-hwinfo"
  chmod +x "$6/bin/rusty-hwinfo"'

"$installer" --help >/dev/null
if "$installer" --bad 2>/dev/null; then exit 1; fi
if "$installer" --with-sampler --sampler-only 2>/dev/null; then exit 1; fi
[[ ! -e $LOG ]]
output=$("$installer" 2>&1)
[[ $(<"$LOG") == cargo && $output == *"$HOME/.cargo/bin"* ]]
[[ -x $HOME/.cargo/bin/rusty-hwinfo ]]
export CARGO_INSTALL_ROOT="$HOME/custom root"
"$installer" >/dev/null
[[ -x $CARGO_INSTALL_ROOT/bin/rusty-hwinfo ]]
: > "$LOG"
if FAIL_CARGO=1 "$installer" > /dev/null 2>&1; then exit 1; fi
[[ $(<"$LOG") == cargo ]]
printf 'App-only install, custom location, argument checks and failure propagation passed.\n'

# Supply a harmless sampler archive in place of the remote transport. Require a
# full commit ID, the matching fetch result and only the headless entry point.
export FIXTURE="$work/fixture"
mkdir -p "$FIXTURE/packaging"
touch "$FIXTURE/manifest.json" "$FIXTURE/LICENSE"
printf '%s\n' '[[ $# == 1 && $1 == --sampler-only ]] || exit 90' \
  'echo sampler >> "$LOG"; exit "${SAMPLER_EXIT:-0}"' > "$FIXTURE/install.sh"
stub git '
  [[ $1 == -C && $2 == "$TMPDIR/"* ]]
  cd "$2"; shift 2
  case $1 in
    init) ;;
    fetch)
      echo fetch >> "$LOG"
      [[ ${@: -2:1} == https://github.com/TyphooN-/omarchy-hwinfo.git ]]
      [[ ${!#} =~ ^[0-9a-f]{40}$ ]]
      printf "%s\n" "${!#}" > pin
      [[ -z ${FAIL_FETCH:-} ]] || exit 19 ;;
    rev-parse) printf "%s\n" "${WRONG_COMMIT:-$(<pin)}" ;;
    archive)
      [[ $2 == "$(<pin)" ]]
      echo archive >> "$LOG"
      tar -C "$FIXTURE" -cf - install.sh manifest.json packaging LICENSE ;;
    *) exit 98 ;;
  esac'
"$installer" --help | grep -q -- '--with-sampler'
: > "$LOG"
"$installer" --sampler-only
[[ $(<"$LOG") == $'fetch\narchive\nsampler' ]]
: > "$LOG"
"$installer" --with-sampler
[[ $(<"$LOG") == $'cargo\nfetch\narchive\nsampler' ]]
for fault in FAIL_FETCH=1 WRONG_COMMIT=0000000000000000000000000000000000000000; do
  : > "$LOG"
  if env "$fault" "$installer" --sampler-only 2>/dev/null; then exit 1; fi
  [[ $(<"$LOG") == fetch ]]
done
: > "$LOG"
if SAMPLER_EXIT=13 "$installer" --sampler-only; then exit 1; else [[ $? == 13 ]]; fi
[[ $(<"$LOG") == $'fetch\narchive\nsampler' ]]
: > "$LOG"
if FAIL_CARGO=1 "$installer" --with-sampler; then exit 1; fi
[[ $(<"$LOG") == cargo ]]
[[ -z $(ls -A "$TMPDIR") ]]
printf 'Sampler-only and combined installs, pin checks, failure paths and cleanup passed.\n'

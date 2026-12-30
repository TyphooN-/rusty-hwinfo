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
unset CARGO_HOME CARGO_INSTALL_ROOT XDG_DATA_HOME
mkdir -p "$HOME" "$TMPDIR" "$work/bin" "$work/source tree"
cp "$repo/install.sh" "$repo/Cargo.toml" "$repo/Cargo.lock" "$work/source tree/"
export SOURCE="$work/source tree"
cp -R "$repo/share" "$SOURCE/"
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
  [[ $5 == --root && $6 == "${CARGO_INSTALL_ROOT:-$HOME/.cargo}" ]]
  [[ $# == 6 || ( $# == 8 && $7 == --features && $8 == gui ) ]]
  [[ -z ${FAIL_CARGO:-} ]] || exit 17
  mkdir -p "$6/bin"
  printf "#!/bin/sh\necho rusty-hwinfo-test\n" > "$6/bin/rusty-hwinfo"
  chmod +x "$6/bin/rusty-hwinfo"
  if [[ $# == 8 ]]; then cp "$6/bin/rusty-hwinfo" "$6/bin/rusty-gui-hwinfo"; fi
  if [[ -z ${MISSING_BMC:-} ]]; then
    printf "#!/bin/sh\n[ \$1 = --help ] || exit 1\n" > "$6/bin/hwinfo-bmc"
    chmod +x "$6/bin/hwinfo-bmc"
  fi'

"$installer" --help >/dev/null
if "$installer" --bad 2>/dev/null; then exit 1; fi
if "$installer" --with-sampler --sampler-only 2>/dev/null; then exit 1; fi
[[ ! -e $LOG ]]
output=$("$installer" 2>&1)
[[ $(<"$LOG") == cargo && $output == *"$HOME/.cargo/bin"* ]]
[[ -x $HOME/.cargo/bin/rusty-hwinfo && $output == *"$HOME/.cargo/bin/hwinfo-bmc"* ]]
if CARGO_INSTALL_ROOT="$HOME/incomplete" MISSING_BMC=1 "$installer" >/dev/null 2>&1; then exit 1; fi
export CARGO_INSTALL_ROOT="$HOME/custom root"
"$installer" >/dev/null
[[ -x $CARGO_INSTALL_ROOT/bin/rusty-hwinfo ]]
: > "$LOG"
if FAIL_CARGO=1 "$installer" > /dev/null 2>&1; then exit 1; fi
[[ $(<"$LOG") == cargo ]]
printf 'App-only install, custom location, argument checks and failure propagation passed.\n'


export XDG_DATA_HOME="$work/desktop data"
launcher="$XDG_DATA_HOME/applications/rusty-gui-hwinfo.desktop"
[[ ! -e $launcher && ! -e "$CARGO_INSTALL_ROOT/bin/rusty-gui-hwinfo" ]]
"$installer" --gui >/dev/null
[[ -x "$CARGO_INSTALL_ROOT/bin/rusty-gui-hwinfo" ]]
grep -Fxq "Exec=\"$CARGO_INSTALL_ROOT/bin/rusty-gui-hwinfo\"" "$launcher"
[[ -f "$XDG_DATA_HOME/icons/hicolor/scalable/apps/rusty-gui-hwinfo.svg" ]]
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$launcher"; fi
"$installer" --gui >/dev/null
printf 'GUI installation with an absolute launcher and a custom Cargo path passed.\n'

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
# The released 1.9 reader can install both units, but its headless mode
# enables only the power timer. Exercise upgrade compatibility before re-pinning.
stub sudo '
  [[ "$*" == "-- /usr/bin/systemctl enable --now omarchy-hwinfo-memory.timer" ]]
  echo memory >> "$LOG"; exit "${MEMORY_EXIT:-0}"'
stub systemctl '
  case "$*" in
    "is-enabled --quiet omarchy-hwinfo-memory.timer") ;;
    "is-active --quiet omarchy-hwinfo-memory.timer") [[ -z ${INACTIVE:-} ]] ;;
    "show --property=ConditionResult --value omarchy-hwinfo-memory.timer") echo "${INACTIVE:?}" ;;
    *) exit 98 ;;
  esac'
"$installer" --help | grep -q -- '--with-sampler'
: > "$LOG"
"$installer" --sampler-only
[[ $(<"$LOG") == $'fetch\narchive\nsampler\nmemory' ]]
: > "$LOG"
"$installer" --with-sampler
[[ $(<"$LOG") == $'cargo\nfetch\narchive\nsampler\nmemory' ]]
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
for fault in MEMORY_EXIT=17 INACTIVE=yes; do
  : > "$LOG"
  if env "$fault" "$installer" --sampler-only; then exit 1; fi
  [[ $(<"$LOG") == $'fetch\narchive\nsampler\nmemory' ]]
done
: > "$LOG"
INACTIVE=no "$installer" --sampler-only
[[ $(<"$LOG") == $'fetch\narchive\nsampler\nmemory' ]]
# New companion: a single headless call must activate both timers, with no
# second sudo invocation from this installer.
touch "$FIXTURE/packaging/umc-reader.c"
printf '%s\n' '[[ $# == 1 && $1 == --readers-only ]] || exit 90' \
  'echo readers >> "$LOG"; exit "${SAMPLER_EXIT:-0}"' > "$FIXTURE/install.sh"
: > "$LOG"
"$installer" --with-sampler
[[ $(<"$LOG") == $'cargo\nfetch\narchive\nreaders' ]]
: > "$LOG"
if SAMPLER_EXIT=13 "$installer" --sampler-only; then exit 1; else [[ $? == 13 ]]; fi
[[ $(<"$LOG") == $'fetch\narchive\nreaders' ]]
[[ -z $(ls -A "$TMPDIR") ]]
printf 'Sampler-only and combined installs, pin checks, failure paths and cleanup passed.\n'

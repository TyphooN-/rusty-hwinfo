#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
set -euo pipefail
unset CDPATH

usage() {
  printf '%s\n' 'Usage: ./install.sh [--gui | --with-sampler | --sampler-only]' \
    'Default: install rusty-hwinfo and hwinfo-bmc in your Cargo bin directory without sudo.' \
    '--gui           Also install the native GUI and a per-user desktop launcher.' \
    '--with-sampler  Install the app and optional power, clock and memory readers.' \
    '--sampler-only  Install only the readers, without Cargo or a desktop.' \
    'Sampler: x86-64 Arch Linux, systemd 253+, base-devel, git, jq and sudo.' \
    'It fetches pinned sources from GitHub and asks for approval to install the' \
    'system package and enable its power and memory timers. Run as a regular user.'
}

fail() { printf 'rusty-hwinfo install: %s\n' "$*" >&2; exit 1; }

(( $# <= 1 )) || { usage >&2; exit 2; }
case ${1-} in
  '') (( $# == 0 )) || { usage >&2; exit 2; } ;;
  --gui|--with-sampler|--sampler-only) ;;
  -h|--help) usage; exit 0 ;;
  *) usage >&2; exit 2 ;;
esac
(( EUID != 0 )) || fail 'run as your regular user, not under sudo'


# No PATH assumption: graphical launchers may not inherit the interactive shell.
install_desktop() (
  local assets=$1 exe=$2 data=${XDG_DATA_HOME:-$HOME/.local/share}
  local app=rusty-gui-hwinfo file tmp line
  [[ $data == /* && $exe == /* && $exe != *[[:cntrl:]]* && $exe != *['"\$`%=']* ]] ||
    fail 'use absolute XDG and Cargo directories and a launcher-safe Cargo path'
  "$exe" --version
  install -Dm644 -- "$assets/$app.svg" "$data/icons/hicolor/scalable/apps/$app.svg"
  mkdir -p -- "$data/applications"
  file=$data/applications/$app.desktop
  tmp=$(mktemp -- "$file.XXXXXX")
  trap 'rm -f -- "$tmp"' EXIT
  while IFS= read -r line; do
    if [[ $line == Exec=* ]]; then printf 'Exec="%s"\n' "$exe"; else printf '%s\n' "$line"; fi
  done < "$assets/$app.desktop" > "$tmp"
  chmod 644 "$tmp"
  mv -T -- "$tmp" "$file"
  printf 'Installed %s\n' "$exe" "$file"
)

install_app() {
  local source prefix bin
  command -v cargo >/dev/null || fail 'install a recent stable Rust toolchain with Cargo'
  source=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
  prefix=${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}
  cargo install --locked --path "$source" --root "$prefix" "$@"
  bin=$prefix/bin/rusty-hwinfo
  "$bin" --version
  "$prefix/bin/hwinfo-bmc" --help >/dev/null
  if (( $# )); then install_desktop "$source/share" "$prefix/bin/rusty-gui-hwinfo"; fi
  printf 'Installed %s\n' "$bin" "$prefix/bin/hwinfo-bmc"
  if [[ $(command -v rusty-hwinfo || true) != "$bin" ]]; then
    printf 'To use this build in your current shell: export PATH=%q:"$PATH"\n' "$prefix/bin"
  fi
}

# Reuse the native readers and their confinement policy. Never run a moving
# branch, a sibling checkout or a downloaded script under sudo.
install_sampler() (
  umask 077
  readonly repo=https://github.com/TyphooN-/omarchy-hwinfo.git
  readonly commit=e24e55423a52b0a14f171e0f3302cafa7b610764
  for cmd in git tar jq makepkg pacman sudo systemctl; do
    command -v "$cmd" >/dev/null || fail "missing $cmd; see ./install.sh --help for sampler requirements"
  done
  work=$(mktemp -d -- "${TMPDIR:-/tmp}/rusty-hwinfo-sampler.XXXXXX")
  trap 'rm -rf -- "$work"' EXIT
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
  export GIT_NO_REPLACE_OBJECTS=1
  printf 'Fetching sampler sources: %s at %s\n' "$repo" "$commit"
  git -C "$work" init --quiet --template= --object-format=sha1
  git -C "$work" fetch --quiet --depth=1 --no-tags --no-recurse-submodules "$repo" "$commit"
  fetched=$(git -C "$work" rev-parse --verify 'FETCH_HEAD^{commit}')
  [[ $fetched == "$commit" ]] || fail 'unexpected sampler revision'
  git -C "$work" archive "$commit" -- install.sh manifest.json packaging LICENSE | tar -x -C "$work"
  if grep -q -- '--readers-only' "$work/install.sh"; then
    bash "$work/install.sh" --readers-only
  else
    # The pinned 1.9 installer ships both readers but enables only RAPL.
    printf '%s\n' 'Also enabling the memory timer to share controller settings locally on supported Xeons.'
    bash "$work/install.sh" --sampler-only
    memory=omarchy-hwinfo-memory.timer
    sudo -- /usr/bin/systemctl enable --now "$memory"
    systemctl is-enabled --quiet "$memory"
    if ! systemctl is-active --quiet "$memory"; then
      # An unmatched PCI layout intentionally skips this unit.
      [[ $(systemctl show --property=ConditionResult --value "$memory") == no ]] || fail 'memory timer inactive'
    fi
  fi
)

case ${1-} in
  --gui) install_app --features gui ;;
  --sampler-only) install_sampler ;;
  --with-sampler) install_app; install_sampler ;;
  *) install_app ;;
esac

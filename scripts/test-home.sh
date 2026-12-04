#!/usr/bin/env bash
# Build a Test home on a Mac: placeholder projects as real git repos with their own registry,
# Keitora home, herdr home, fake agent CLIs and the `keitora` CLI its hooks run, under
# $TMPDIR/keitora-test-home by default. The Windows twin is scripts/test-home.ps1.
#
#   scripts/test-home.sh                          # build it (or refresh the existing one)
#   scripts/test-home.sh --reset                  # delete and rebuild it
#   scripts/test-home.sh --dir ~/scratch/th
#   scripts/test-home.sh --launch app --herdr-bin ~/scratch/keitora-herdr/keitora-herdr
#   scripts/test-home.sh --launch harness screenshot out.png --view rail
#
# --launch starts the exe with an environment built only from `keitora-test-home env --lines`
# (nothing else of this shell's) and `--home <the Test home>`, passes every further argument
# on, and prints its PID. It never touches a process it did not start. A harness launch also
# sets KEITORA_SERVER_LIFE=kill-on-close, so its terminal server ends with the run.
#
# A debug build has no bundled keitora-herdr beside it, so `--launch app` needs
# `--herdr-bin <path to a keitora-herdr build at the commit scripts/herdr-fork.json pins>`.
#
# This script never deletes anything itself: the keitora-test-home binary deletes a folder
# only when it holds the Test home marker and lies clear of every real Keitora, herdr or
# agent CLI home.

set -euo pipefail

die() {
  printf '%s\n' "test-home.sh: $1" >&2
  exit "${2:-1}"
}

usage="usage: scripts/test-home.sh [--reset] [--dir <path>] [--launch app|harness [args...]]"

[[ "$(uname -s)" == Darwin ]] || die "this script is for macOS; on Windows use scripts/test-home.ps1"

repo="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
reset=""
dir=""
launch=""
rest=()

while (($#)); do
  case "$1" in
    --reset)
      reset=1
      shift
      ;;
    --dir)
      [[ -n "${2:-}" ]] || die "--dir needs a path" 2
      dir="$2"
      shift 2
      ;;
    --launch)
      launch="${2:-}"
      [[ "$launch" == app || "$launch" == harness ]] || die "--launch takes app or harness" 2
      shift 2
      rest=("$@")
      break
      ;;
    -h | --help)
      printf '%s\n' "$usage"
      exit 0
      ;;
    *) die "unknown argument $1
$usage" 2 ;;
  esac
done

# `$1` as a path with no links, `.` or `..`, also when its last folders don't exist yet.
resolved() {
  local path="$1" tail=""
  [[ "$path" == /* ]] || path="$PWD/$path"
  while [[ ! -d "$path" && "$path" != / ]]; do
    case "${path##*/}" in
      "" | .) ;;
      ..) return 1 ;;
      *) tail="/${path##*/}$tail" ;;
    esac
    path="${path%/*}"
    path="${path:-/}"
  done
  path="$(cd -- "$path" && pwd -P)" || return 1
  printf '%s\n' "${path%/}$tail"
}

# A cheap early echo of the rails (the binary stays the authority): never one of the real
# homes or a folder under one. Mac volumes ignore case by default, so this does too.
if [[ -n "$dir" ]]; then
  full="$(resolved "$dir")" || die "refusing $dir: give a path without '..'"
  for home in .keitora .herdr .claude .codex "Library/Application Support" .local/state; do
    real="$(resolved "${HOME:?}/$home")" || die "can't resolve the real home $HOME/$home"
    low_full="$(printf '%s' "$full" | tr '[:upper:]' '[:lower:]')"
    low_real="$(printf '%s' "$real" | tr '[:upper:]' '[:lower:]')"
    if [[ "$low_full" == "$low_real" || "$low_full" == "$low_real"/* ]]; then
      die "refusing $dir: it lies under the real home $real"
    fi
  done
  dir="$full"
fi

# Arrays that may be empty expand this way: macOS's own bash 3.2 calls an empty one unset.
dir_args=()
[[ -z "$dir" ]] || dir_args=("$dir")
create_args=(create)
[[ -z "$reset" ]] || create_args+=(--reset)

cd -- "$repo"

# The fake agent CLIs and the keitora CLI are built beside keitora-test-home, which installs
# them.
cargo build -q -j 4 -p keitora-fake-agents -p keitora-cli -p keitora-test-home
cargo run -q -j 4 -p keitora-test-home -- "${create_args[@]}" ${dir_args[@]+"${dir_args[@]}"}
[[ -n "$launch" ]] || exit 0

lines="$(cargo run -q -j 4 -p keitora-test-home -- env --lines ${dir_args[@]+"${dir_args[@]}"})"
pairs=()
while IFS= read -r line; do
  pairs+=("$line")
done <<<"$lines"

# The Test home's own folder, as the binary names it.
root="$(cargo run -q -j 4 -p keitora-test-home -- env --json ${dir_args[@]+"${dir_args[@]}"} |
  plutil -extract root raw -o - -)"

# The harness's runs (screenshot, perf, smoke) need its features.
if [[ "$launch" == app ]]; then
  name=keitora-app
  cargo build -q -j 4 -p keitora-app
else
  name=keitora-harness
  cargo build -q -j 4 -p keitora-harness --features perf,screenshot
fi
target="${CARGO_TARGET_DIR:-$repo/target}"
exe="$target/debug/$name"
[[ -f "$exe" && -x "$exe" ]] || die "no $exe after the build"

if [[ "$launch" == app ]]; then
  herdr_flag=""
  for arg in ${rest[@]+"${rest[@]}"}; do
    case "$arg" in --herdr-bin | --herdr-patched-bin) herdr_flag=1 ;; esac
  done
  if [[ -z "$herdr_flag" && ! -f "$target/debug/herdr/keitora-herdr" ]]; then
    die "no bundled keitora-herdr beside the app: pass --herdr-bin <path to a keitora-herdr build at the commit scripts/herdr-fork.json pins>"
  fi
  argv=(--home "$root" ${rest[@]+"${rest[@]}"})
else
  # A harness run's server ends with the run; the app's stays, so its next launch adopts it.
  pairs+=(KEITORA_SERVER_LIFE=kill-on-close)
  # The harness's command comes first: its Run settings' flags follow the command's name.
  argv=(${rest[@]+"${rest[@]}"} --home "$root")
fi

# Only the Test home's environment: nothing of this shell's reaches the run.
cd -- "$root"
env -i "${pairs[@]}" "$exe" "${argv[@]}" &
pid=$!
disown "$pid"
printf '%s\n' "started $name on $root: PID $pid"

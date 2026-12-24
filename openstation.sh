#!/bin/sh
# OpenStation setup-and-run script for Linux and macOS (POSIX sh).
#
#   ./openstation.sh [command] [options] [-- extra arguments]
#   ./openstation.sh help
#
# On Windows use openstation.cmd; under Git Bash / MSYS / Cygwin this script
# hands over to the PowerShell implementation in scripts/openstation.ps1.
#
# It asks before it installs anything and shows every sudo command before it
# runs. The Windows twin is scripts/openstation.ps1; keep the command sets equal.

set -u

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P) || exit 1
APP_PACKAGE=openstation-app
APP_BIN=openstation-app
RC=0
PROBE_ERROR=

say()  { printf '[openstation] %s\n' "$*"; }
warn() { printf '[openstation] warning: %s\n' "$*" >&2; }
err()  { printf '[openstation] error: %s\n' "$*" >&2; }
die()  { err "$*"; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
row()  { printf '  %-8s %-14s %s\n' "$1" "$2" "$3"; }

# --- platform ---------------------------------------------------------------

# OPENSTATION_PLATFORM overrides the detection; it exists for testing only.
PLATFORM=${OPENSTATION_PLATFORM:-}
if [ -z "$PLATFORM" ]; then
  case $(uname -s 2>/dev/null) in
    Linux) PLATFORM=linux ;;
    Darwin) PLATFORM=macos ;;
    MINGW* | MSYS* | CYGWIN*) PLATFORM=windows ;;
    *) PLATFORM=unix ;;
  esac
fi

if [ "$PLATFORM" = windows ]; then
  have powershell.exe || die 'powershell.exe was not found; run openstation.cmd from a Windows prompt instead.'
  ps1=$ROOT/scripts/openstation.ps1
  if have cygpath; then ps1=$(cygpath -w "$ps1"); fi
  exec powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "$ps1" ${1+"$@"}
fi

# --- command line -----------------------------------------------------------

COMMAND=
RELEASE=0
DEBUG=0
VENDOR=0
YES=0
DRY_RUN=0
HELP=0
case ${1:-} in
  '' | -*) ;;
  *)
    COMMAND=$1
    shift
    ;;
esac

# Recognized options are consumed; everything else stays in "$@", in order.
# BEFORE counts the kept arguments that came before "--". The cargo commands
# (build, test) keep the "--" itself so it reaches cargo; run and smoke drop it.
BEFORE=0
remaining=$#
after_dashes=0
while [ "$remaining" -gt 0 ]; do
  arg=$1
  shift
  remaining=$((remaining - 1))
  if [ "$after_dashes" = 1 ]; then
    set -- ${1+"$@"} "$arg"
    continue
  fi
  case $arg in
    --)
      after_dashes=1
      case $COMMAND in build | test) set -- ${1+"$@"} "$arg" ;; esac
      ;;
    --release) RELEASE=1 ;;
    --debug) DEBUG=1 ;;
    --offline-sources) VENDOR=1 ;;
    --yes | -y) YES=1 ;;
    --dry-run) DRY_RUN=1 ;;
    --help | -h) HELP=1 ;;
    --accept-microsoft-license) ;; # Windows only
    --linker)                      # Windows only; takes a value
      if [ "$remaining" -gt 0 ]; then
        shift
        remaining=$((remaining - 1))
      fi
      ;;
    *)
      set -- ${1+"$@"} "$arg"
      BEFORE=$((BEFORE + 1))
      ;;
  esac
done

# Starting the app builds it optimized (several times faster at work)
# unless --debug asks for the quick-to-compile build; perf measures the
# build users run, so it is optimized too; build, test, check and smoke
# stay in the debug profile unless --release is given.
if [ "$DEBUG" = 1 ]; then
  RELEASE=0
else
  case $COMMAND in '' | start | run | perf) RELEASE=1 ;; esac
fi

PROFILE_DIR=debug
PROFILE_FLAG=
if [ "$RELEASE" = 1 ]; then
  PROFILE_DIR=release
  PROFILE_FLAG=--release
fi

CARGO_HOME_DIR=${CARGO_HOME:-${HOME:-}/.cargo}
add_cargo_bin_to_path() {
  if [ -d "$CARGO_HOME_DIR/bin" ]; then
    case ":$PATH:" in
      *":$CARGO_HOME_DIR/bin:"*) ;;
      *)
        PATH=$CARGO_HOME_DIR/bin:$PATH
        export PATH
        ;;
    esac
  fi
}

confirm() {
  [ "$YES" = 1 ] && return 0
  if [ ! -t 0 ]; then
    warn "cannot ask \"$1\" without a terminal; pass --yes to allow it."
    return 1
  fi
  printf '[openstation] %s [y/N] ' "$1"
  read -r reply || return 1
  case $reply in
    y | Y | yes | YES | Yes) return 0 ;;
    *) return 1 ;;
  esac
}

# --- facts about this machine (read-only) -----------------------------------

toolchain_ready() {
  # cargo, rustfmt and clippy of the toolchain rust-toolchain.toml pins answer.
  have cargo || return 1
  (cd "$ROOT" && cargo --version && cargo fmt --version && cargo clippy --version) >/dev/null 2>&1
}

link_probe() {
  # Builds a dependency-free hello-world with the same cargo configuration the
  # real build uses: proves the Rust toolchain and the C linker in about a
  # second, instead of finding out at the end of a long first build.
  PROBE_ERROR=
  if ! have cargo; then
    PROBE_ERROR='cargo was not found'
    return 1
  fi
  probe_dir=$(mktemp -d "${TMPDIR:-/tmp}/openstation-probe.XXXXXX") || {
    PROBE_ERROR='could not create a temporary folder'
    return 1
  }
  mkdir -p "$probe_dir/src"
  printf '[package]\nname = "openstation-link-probe"\nversion = "0.0.0"\nedition = "2021"\n\n[workspace]\n' >"$probe_dir/Cargo.toml"
  printf 'fn main() {\n    println!("ok");\n}\n' >"$probe_dir/src/main.rs"
  if (cd "$ROOT" && cargo build --quiet --offline --manifest-path "$probe_dir/Cargo.toml" --target-dir "$probe_dir/target") >"$probe_dir/log" 2>&1; then
    probe_rc=0
  else
    probe_rc=1
    PROBE_ERROR=$(grep '^error' "$probe_dir/log" 2>/dev/null | head -n 1)
    [ -n "$PROBE_ERROR" ] || PROBE_ERROR='cargo build failed'
  fi
  rm -rf "$probe_dir"
  return "$probe_rc"
}

target_dir() {
  (cd "$ROOT" && cargo metadata --format-version 1 --no-deps --locked 2>/dev/null) |
    sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p' | head -n 1
}

app_exe() {
  tdir=$(target_dir)
  [ -n "$tdir" ] || return 1
  printf '%s\n' "$tdir/$PROFILE_DIR/$APP_BIN"
}

work_dir() {
  # The app saves stations and packages relative to its working folder; keep
  # that out of the source checkout.
  if [ -n "${OPENSTATION_WORKDIR:-}" ]; then
    printf '%s\n' "$OPENSTATION_WORKDIR"
    return
  fi
  docs=
  if have xdg-user-dir; then docs=$(xdg-user-dir DOCUMENTS 2>/dev/null || true); fi
  if [ -z "$docs" ] || [ "$docs" = "${HOME:-}" ]; then docs=${HOME:-.}/Documents; fi
  printf '%s\n' "$docs/OpenStation"
}

# A stamp in the build folder records the toolchain that passed the link
# probe, so everyday commands skip the probe until the toolchain changes.
ready_stamp() { (cd "$ROOT" && rustc -vV 2>/dev/null); }

stamp_matches() {
  tdir=$(target_dir)
  [ -n "$tdir" ] && [ -f "$tdir/.openstation-ready" ] || return 1
  now=$(ready_stamp)
  [ -n "$now" ] && [ "$now" = "$(cat "$tdir/.openstation-ready")" ]
}

save_stamp() {
  tdir=$(target_dir)
  now=$(ready_stamp)
  if [ -n "$tdir" ] && [ -n "$now" ]; then
    mkdir -p "$tdir" 2>/dev/null && printf '%s\n' "$now" >"$tdir/.openstation-ready"
  fi
}

# Linux: the shared libraries the app loads at run time. These checks are
# advisory (they never fail `doctor`): a Wayland-only or X11-only desktop is
# fine with one of the two sets.
# ASSUMPTION: the library and package names below come from the dependency
# tree (winit / wgpu) and distribution package indexes, not from a run on a
# real Linux machine yet - see docs/decisions.md (setup script note).
LDCACHE=
load_ldcache() {
  ldconfig_bin=
  if have ldconfig; then
    ldconfig_bin=ldconfig
  elif [ -x /sbin/ldconfig ]; then
    ldconfig_bin=/sbin/ldconfig
  elif [ -x /usr/sbin/ldconfig ]; then
    ldconfig_bin=/usr/sbin/ldconfig
  fi
  [ -n "$ldconfig_bin" ] || return 0
  LDCACHE=$("$ldconfig_bin" -p 2>/dev/null || true)
  case $LDCACHE in
    *libc.so*) ;;
    *) LDCACHE= ;; # no usable cache listing (musl, minimal containers)
  esac
}

has_lib() { printf '%s\n' "$LDCACHE" | grep -F -q "$1 "; }

linux_display_libs() { # prints ok | missing | unknown
  if [ -z "$LDCACHE" ]; then
    echo unknown
  elif { has_lib libX11.so.6 && has_lib libxkbcommon-x11.so.0; } ||
    { has_lib libwayland-client.so.0 && has_lib libxkbcommon.so.0; }; then
    echo ok
  else
    echo missing
  fi
}

linux_graphics_libs() { # prints ok | missing | unknown
  if [ -z "$LDCACHE" ]; then
    echo unknown
  elif has_lib libvulkan.so.1 || has_lib libEGL.so.1; then
    echo ok
  else
    echo missing
  fi
}

# --- setup steps ------------------------------------------------------------

linux_packages() {
  # $1 = 1 when curl is needed too (rustup is about to be downloaded).
  with_curl=
  [ "$1" = 1 ] && with_curl=' curl ca-certificates'
  auto=
  pkg_pre=
  if have apt-get; then
    [ "$YES" = 1 ] && auto=' -y'
    pkg_pre='apt-get update'
    pkg_cmd="apt-get install$auto build-essential libx11-6 libxcursor1 libxrandr2 libxi6 libxkbcommon-x11-0 libvulkan1 mesa-vulkan-drivers$with_curl"
  elif have dnf; then
    [ "$YES" = 1 ] && auto=' -y'
    pkg_cmd="dnf install$auto gcc libX11 libXcursor libXrandr libXi libxkbcommon-x11 vulkan-loader mesa-vulkan-drivers$with_curl"
  elif have pacman; then
    [ "$YES" = 1 ] && auto=' --noconfirm'
    pkg_cmd="pacman -S --needed$auto base-devel libx11 libxcursor libxrandr libxi libxkbcommon-x11 vulkan-icd-loader$with_curl"
  else
    warn 'no supported package manager found (apt-get, dnf, pacman). Install with your own:'
    warn '  a C toolchain (gcc or clang, providing "cc"), the X11 or Wayland client'
    warn '  libraries with libxkbcommon, and a Vulkan driver (Mesa or vendor).'
    return 1
  fi
  sudo_cmd=
  if [ "$(id -u)" != 0 ]; then
    if have sudo; then
      sudo_cmd='sudo '
    else
      warn "sudo is not available; run this as root: ${pkg_pre:+$pkg_pre && }$pkg_cmd"
      return 1
    fi
  fi
  shown="${pkg_pre:+$sudo_cmd$pkg_pre && }$sudo_cmd$pkg_cmd"
  if [ "$DRY_RUN" = 1 ]; then
    say "would run: $shown"
    return 0
  fi
  say "system packages are needed; this runs: $shown"
  confirm 'Install them now?' || return 1
  if [ -n "$pkg_pre" ]; then
    # shellcheck disable=SC2086 # word splitting is the point
    $sudo_cmd$pkg_pre || return 1
  fi
  # shellcheck disable=SC2086
  $sudo_cmd$pkg_cmd
}

setup_system() {
  # C toolchain (the linker rustc drives) and, on Linux, the run-time libraries.
  rust_missing=0
  have cargo || rust_missing=1
  case $PLATFORM in
    macos)
      if xcode-select -p >/dev/null 2>&1 && have cc; then return 0; fi
      if [ "$DRY_RUN" = 1 ]; then
        say 'would run: xcode-select --install   (Apple Command Line Tools: the C toolchain)'
        return 0
      fi
      say "Apple's Command Line Tools (the C toolchain) are missing; starting their installer."
      xcode-select --install || true
      die 'finish the Command Line Tools installation in the dialog that opened, then run setup again.'
      ;;
    linux)
      load_ldcache
      need=0
      have cc || need=1
      [ "$(linux_display_libs)" = missing ] && need=1
      [ "$(linux_graphics_libs)" = missing ] && need=1
      [ "$rust_missing" = 1 ] && ! have curl && need=1
      [ "$need" = 1 ] || return 0
      want_curl=0
      [ "$rust_missing" = 1 ] && ! have curl && want_curl=1
      if ! linux_packages "$want_curl"; then
        have cc || die 'a C toolchain ("cc") is required to build; install it and run setup again.'
        warn 'continuing without installing packages; the app may fail to open a window.'
      fi
      ;;
    *)
      have cc || die 'a C toolchain ("cc") is required to build; install it and run setup again.'
      ;;
  esac
}

install_rustup() {
  shown='curl --proto =https --tlsv1.2 -sSf https://sh.rustup.rs -o <temp file> && sh <temp file> -y --profile minimal'
  if [ "$DRY_RUN" = 1 ]; then
    say "would run: $shown"
    return 0
  fi
  have curl || die 'curl is needed to download rustup (https://rustup.rs); install curl and run setup again.'
  say 'Rust is not installed. rustup (https://rustup.rs) installs it for the current user; no root needed.'
  confirm 'Download and install Rust now?' || die 'Rust is required. Install it from https://rustup.rs and run setup again.'
  installer=$(mktemp "${TMPDIR:-/tmp}/openstation-rustup.XXXXXX") || die 'could not create a temporary file.'
  # Downloaded to a file first, so a failed download cannot look like success.
  if ! curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o "$installer"; then
    rm -f "$installer"
    die 'downloading the rustup installer failed.'
  fi
  sh "$installer" -y --profile minimal
  install_rc=$?
  rm -f "$installer"
  [ "$install_rc" = 0 ] || die "the rustup installer failed (exit code $install_rc)."
  add_cargo_bin_to_path
}

setup_toolchain() {
  toolchain_ready && return 0
  have rustup || die 'cargo, clippy or rustfmt is missing and rustup is not installed; install Rust from https://rustup.rs.'
  if [ "$DRY_RUN" = 1 ]; then
    say 'would run: rustup toolchain install   (the toolchain and components rust-toolchain.toml pins)'
    return 0
  fi
  say 'installing the Rust toolchain pinned by rust-toolchain.toml ...'
  (cd "$ROOT" && rustup toolchain install) || true
  # rustup older than 1.28 wants the components named.
  toolchain_ready || (cd "$ROOT" && rustup component add clippy rustfmt) || true
  toolchain_ready || die 'the pinned Rust toolchain (with clippy and rustfmt) could not be installed; see the rustup output above.'
}

do_setup() {
  add_cargo_bin_to_path
  setup_system
  if ! have cargo; then
    install_rustup
    if [ "$DRY_RUN" = 1 ]; then
      say 'would then install the pinned toolchain and check it with a link probe.'
      say 'dry run: nothing was changed.'
      return 0
    fi
  fi
  setup_toolchain
  if link_probe; then
    say 'ready: a test program compiles and links.'
    if [ "$DRY_RUN" = 1 ]; then
      say 'dry run: everything needed to build is in place.'
    else
      save_stamp
    fi
    return 0
  fi
  if [ "$DRY_RUN" = 1 ]; then
    say "a test program does not link yet ($PROBE_ERROR)."
    say 'dry run: nothing was changed.'
    return 0
  fi
  die "a test program does not link ($PROBE_ERROR). Run: ./openstation.sh doctor"
}

ensure_ready() {
  # Everyday commands: trust the stamp of the last passing link probe, and
  # fall back to the full setup when the toolchain is missing or changed.
  add_cargo_bin_to_path
  if have cargo && stamp_matches; then return 0; fi
  do_setup
}

# --- the transfer archive ---------------------------------------------------
#
# After every successful build of the app (and with `pack`), the checkout goes
# into dist/OpenStation-transfer.tar.gz: the sources, launchers, docs and
# scripts, and this system's optimized program when it has been built. Private
# samples, build output and other archives stay out. OPENSTATION_NO_PACK=1
# skips the automatic packing. (openstation.cmd writes the same as a .zip.)

pack_files() {
  if have git && [ -d "$ROOT/.git" ]; then
    (cd "$ROOT" && git -c core.quotepath=off ls-files --cached --others --exclude-standard)
  else
    (cd "$ROOT" && find . -type f | sed 's|^\./||')
  fi | grep -Ev '(^|/)(\.git|target|dist|RobotStudioExampleFiles)/' | grep -Ev '\.(zip|tar|gz|tgz|7z)$'
}

do_pack() {
  if [ "${1:-}" = auto ] && [ "${OPENSTATION_NO_PACK:-}" = 1 ]; then return 0; fi
  out_dir=$ROOT/dist
  out=$out_dir/OpenStation-transfer.tar.gz
  tdir=$(target_dir) || tdir=
  exe=
  if [ -n "$tdir" ] && [ -x "$tdir/release/$APP_BIN" ]; then exe=$tdir/release/$APP_BIN; fi
  # pack's own build failed: the program stays out (and the archive is written).
  if [ "${PACK_NO_PROGRAM:-0}" = 1 ]; then exe=; fi
  # An optimized program older than the sources is another version (a
  # debug build, e.g. smoke, leaves it behind): it stays out.
  if [ -n "$exe" ]; then
    stale=$(pack_files | while IFS= read -r f; do
      case $f in crates/* | Cargo.toml | Cargo.lock | .cargo/config.toml) ;; *) continue ;; esac
      if [ -f "$ROOT/$f" ] && [ "$ROOT/$f" -nt "$exe" ]; then echo x; break; fi
    done)
    if [ -n "$stale" ]; then
      say 'pack: the optimized program is older than the sources, so it is left out (sh openstation.sh or build --release makes it).'
      exe=
    fi
  fi
  if [ "${2:-}" != vendor ] && [ "${PACK_NO_PROGRAM:-0}" != 1 ] && [ -f "$out" ]; then
    newer=$(pack_files | while IFS= read -r f; do
      if [ -f "$ROOT/$f" ] && [ "$ROOT/$f" -nt "$out" ]; then echo x; break; fi
    done)
    if [ -n "$exe" ] && [ "$exe" -nt "$out" ]; then newer=x; fi
    if [ -z "$newer" ]; then
      [ "${1:-}" = auto ] || say "transfer archive up to date: $out"
      return 0
    fi
  fi
  mkdir -p "$out_dir" || { warn 'cannot create dist/'; return 0; }
  stage=$(mktemp -d 2>/dev/null) || { warn 'cannot make a temporary folder'; return 0; }
  pack_files | while IFS= read -r f; do
    [ -f "$ROOT/$f" ] || continue
    mkdir -p "$stage/OpenStation/$(dirname -- "$f")" && cp -p "$ROOT/$f" "$stage/OpenStation/$f"
  done
  arch=$(uname -m 2>/dev/null || echo unknown)
  if [ -n "$exe" ]; then
    mkdir -p "$stage/OpenStation/bin/$PLATFORM-$arch" && cp -p "$exe" "$stage/OpenStation/bin/$PLATFORM-$arch/$APP_BIN"
  fi
  vendor_note='- The first build downloads the Rust libraries OpenStation uses (internet needed once).'
  if [ "${2:-}" = vendor ]; then
    say 'pack: copying every Rust library the build uses (cargo vendor)...'
    if (cd "$ROOT" && cargo vendor --locked "$stage/OpenStation/vendor" >/dev/null); then
      mkdir -p "$stage/OpenStation/.cargo"
      {
        if [ -f "$ROOT/.cargo/config.toml" ]; then cat "$ROOT/.cargo/config.toml"; echo; fi
        printf '# Every Rust library comes from vendor/ (pack --offline-sources).\n[source.crates-io]\nreplace-with = "vendored-sources"\n\n[source.vendored-sources]\ndirectory = "vendor"\n'
      } >"$stage/OpenStation/.cargo/config.toml.new" && mv "$stage/OpenStation/.cargo/config.toml.new" "$stage/OpenStation/.cargo/config.toml"
      vendor_note='- vendor/ holds every Rust library OpenStation uses: building needs no internet once Rust itself is installed.'
    else
      warn 'pack: cargo vendor failed; the archive has the sources only.'
    fi
  fi
  commit='a copy without git history'
  if have git && [ -d "$ROOT/.git" ]; then
    h=$(cd "$ROOT" && git rev-parse --short HEAD 2>/dev/null) && commit="commit $h"
    if [ -n "$(cd "$ROOT" && git status --porcelain --untracked-files=no 2>/dev/null)" ]; then commit="$commit with uncommitted changes"; fi
  fi
  version=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$ROOT/Cargo.toml" | head -n 1)
  exe_note='- No prebuilt program for this system is inside: build it with sh openstation.sh.'
  if [ -n "$exe" ]; then
    exe_note="- A prebuilt program for $PLATFORM ($arch): bin/$PLATFORM-$arch/$APP_BIN (the same kind of system needs only its graphics driver)."
  fi
  cat >"$stage/OpenStation/TRANSFER.md" <<EOF
# OpenStation ${version:-} - transfer archive

Made $(date '+%Y-%m-%d %H:%M') from $commit.

## Linux and macOS

- In a terminal in this folder: sh openstation.sh (sets up Rust, builds the optimized app and starts it).
$exe_note
$vendor_note

## Windows (64-bit)

- Double-click openstation.cmd (sets up Rust, asking before every install, builds the optimized app and starts it).

## Inside

- crates/ (the program), docs/ (USER_GUIDE.md first), e2e/, scripts/, Cargo.toml, Cargo.lock, rust-toolchain.toml, .cargo/config.toml, the launchers, README.md, CHANGELOG.md.
- scripts/openstation_client.py drives a running OpenStation from Python.
- Not inside: private samples, build output, other archives.
EOF
  if (cd "$stage" && tar -czf "$out.part" OpenStation) && mv "$out.part" "$out"; then
    say "transfer archive: $out (TRANSFER.md inside says how to run it)"
  else
    warn 'could not write the transfer archive'
  fi
  rm -rf "$stage"
}

# --- commands ---------------------------------------------------------------
build_app() {
  (cd "$ROOT" && cargo build --locked -p "$APP_PACKAGE" ${PROFILE_FLAG:+"$PROFILE_FLAG"} ${1+"$@"})
  RC=$?
  if [ "$RC" != 0 ]; then
    err 'the build failed (see the compiler output above).'
    exit "$RC"
  fi
}

# pack builds the optimized app with its commit, so --version, About and the
# diagnostics bundle of the packed program name it. Only pack sets
# OPENSTATION_COMMIT: a value that changes with every commit would make every
# everyday build compile the app again. The next everyday build compiles the
# app crate once, because the value went away. When the program cannot be built
# (no cargo, a checkout that does not compile), PACK_NO_PROGRAM=1 makes do_pack
# write the sources and leave the program out: it may be stale and names no
# commit.
build_for_pack() {
  PACK_NO_PROGRAM=0
  add_cargo_bin_to_path
  if ! have cargo; then
    warn 'pack: cargo was not found, so the archive holds the sources only (sh openstation.sh setup installs Rust).'
    PACK_NO_PROGRAM=1
    return 0
  fi
  ensure_ready
  PROFILE_DIR=release
  PROFILE_FLAG=--release
  commit=
  if have git; then commit=$(cd "$ROOT" && git rev-parse --short HEAD 2>/dev/null) || commit=; fi
  if [ -n "$commit" ]; then
    say "pack: building the optimized app for commit $commit"
    (cd "$ROOT" && OPENSTATION_COMMIT=$commit && export OPENSTATION_COMMIT && cargo build --locked -p "$APP_PACKAGE" --release)
  else
    say 'pack: building the optimized app (no git commit found to name in it)'
    (cd "$ROOT" && cargo build --locked -p "$APP_PACKAGE" --release)
  fi
  RC=$?
  if [ "$RC" != 0 ]; then
    warn 'pack: the build failed (see the compiler output above), so the archive holds the sources only.'
    PACK_NO_PROGRAM=1
  fi
  return 0
}

run_app() {
  exe=$(app_exe) || exe=
  if [ -z "$exe" ] || [ ! -x "$exe" ]; then die "the built program was not found (${exe:-unknown path})."; fi
  wd=$(work_dir)
  mkdir -p "$wd" || die "cannot create the working folder $wd."
  say "starting OpenStation (stations and packages are saved under $wd)"
  # shellcheck disable=SC2086 # RUNNER is "xvfb-run -a" or empty
  (cd "$wd" && exec ${RUNNER:-} "$exe" ${1+"$@"})
  RC=$?
}

run_tests() {
  if [ "$BEFORE" -gt 0 ]; then
    (cd "$ROOT" && cargo test --locked ${PROFILE_FLAG:+"$PROFILE_FLAG"} ${1+"$@"})
  else
    (cd "$ROOT" && cargo test --locked ${PROFILE_FLAG:+"$PROFILE_FLAG"} --workspace ${1+"$@"})
  fi
  RC=$?
}

run_check() {
  # The Definition-of-Done gate. All three steps run even when one fails.
  failed=0
  summary=
  for step in format clippy tests; do
    case $step in
      format)
        say 'check: cargo fmt --all --check'
        (cd "$ROOT" && cargo fmt --all --check)
        ;;
      clippy)
        say 'check: cargo clippy --workspace --all-targets --locked -- -D warnings'
        (cd "$ROOT" && cargo clippy --workspace --all-targets --locked -- -D warnings)
        ;;
      tests)
        say 'check: cargo test --workspace --locked'
        (cd "$ROOT" && cargo test --workspace --locked)
        ;;
    esac
    step_rc=$?
    if [ "$step_rc" = 0 ]; then
      summary="$summary
  ok       $step"
    else
      summary="$summary
  FAILED   $step (exit code $step_rc)"
      failed=$((failed + 1))
    fi
  done
  say "check summary:$summary"
  if [ "$failed" -gt 0 ]; then RC=1; else RC=0; fi
}

run_smoke() {
  build_app
  do_pack auto
  tdir=$(target_dir)
  [ -n "$tdir" ] || die 'cannot find the build output folder.'
  shot=$tdir/openstation-smoke.png
  rm -f "$shot"
  RUNNER=
  if [ "$PLATFORM" = linux ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    have xvfb-run || die 'no display found (DISPLAY / WAYLAND_DISPLAY are unset) and xvfb-run is not installed.'
    RUNNER='xvfb-run -a'
  fi
  run_app --smoke-shot "$shot" ${1+"$@"}
  if [ "$RC" != 0 ] || [ ! -s "$shot" ]; then
    err "smoke run failed (exit code $RC; screenshot expected at $shot)."
    [ "$RC" != 0 ] || RC=1
    exit "$RC"
  fi
  say "smoke run passed; screenshot: $shot"
}

# The perf check of the 3D view: the app writes a generated torus of about
# one million triangles to the temporary folder, imports it, turns the view
# in every display mode with vsync off, prints the load time and the frame
# intervals with the graphics adapter, and exits 1 when a figure misses its
# budget. Run for the indexed and the unindexed model; both always run.
# Timing needs a real window on a real GPU: this is not a CI step.
run_perf() {
  say 'perf: if OpenStation is open from this build folder, close it first.'
  build_app
  do_pack auto
  RUNNER=
  if [ "$PLATFORM" = linux ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    have xvfb-run || die 'no display found (DISPLAY / WAYLAND_DISPLAY are unset) and xvfb-run is not installed.'
    warn 'perf: no display, running under xvfb-run: the figures will not say anything about a GPU.'
    RUNNER='xvfb-run -a'
  fi
  failed=0
  for kind in indexed unindexed; do
    say "perf: $kind model"
    if [ "$kind" = unindexed ]; then
      run_app --perf-check --unindexed ${1+"$@"}
    else
      run_app --perf-check ${1+"$@"}
    fi
    if [ "$RC" != 0 ]; then
      warn "perf: the $kind model did not pass (exit code $RC)."
      failed=$((failed + 1))
    fi
  done
  if [ "$failed" -gt 0 ]; then
    err "perf: $failed of 2 runs did not pass (see the lines above)."
    RC=1
  else
    say 'perf: both runs passed.'
    RC=0
  fi
}

run_doctor() {
  add_cargo_bin_to_path
  missing=0
  say "doctor: $PLATFORM (this command changes nothing)"

  if have rustup; then
    row ok rustup "$(rustup --version 2>/dev/null | head -n 1)"
  else
    row note rustup 'not found (fine when Rust was installed another way)'
  fi

  rust_version=$(cd "$ROOT" && rustc -vV 2>/dev/null) || rust_version=
  if [ -n "$rust_version" ]; then
    row ok rust "rustc $(printf '%s\n' "$rust_version" | sed -n 's/^release: //p'), host $(printf '%s\n' "$rust_version" | sed -n 's/^host: //p')"
  else
    row MISSING rust 'the toolchain rust-toolchain.toml pins is not installed'
    missing=$((missing + 1))
  fi

  if toolchain_ready; then
    row ok components 'cargo, clippy, rustfmt'
  else
    row MISSING components 'cargo, clippy or rustfmt does not run'
    missing=$((missing + 1))
  fi

  if have cc; then
    row ok 'c toolchain' "$(command -v cc)"
  else
    row MISSING 'c toolchain' '"cc" was not found (the linker rustc drives)'
    missing=$((missing + 1))
  fi

  if link_probe; then
    row ok 'link probe' 'a test program compiles and links'
  else
    row MISSING 'link probe' "$PROBE_ERROR"
    missing=$((missing + 1))
  fi

  if [ "$PLATFORM" = linux ]; then
    load_ldcache
    case $(linux_display_libs) in
      ok) row ok 'display libs' 'X11 or Wayland client libraries with libxkbcommon' ;;
      missing) row warn 'display libs' 'neither libX11 + libxkbcommon-x11 nor libwayland-client + libxkbcommon found' ;;
      *) row note 'display libs' 'cannot list shared libraries here (no ldconfig cache)' ;;
    esac
    case $(linux_graphics_libs) in
      ok) row ok 'graphics libs' 'Vulkan loader or EGL' ;;
      missing) row warn 'graphics libs' 'neither libvulkan.so.1 nor libEGL.so.1 found' ;;
      *) row note 'graphics libs' 'cannot list shared libraries here (no ldconfig cache)' ;;
    esac
  fi

  tdir=$(target_dir)
  if [ -n "$tdir" ]; then
    row note 'build output' "$tdir"
    if [ -x "$tdir/$PROFILE_DIR/$APP_BIN" ]; then
      row ok app "$tdir/$PROFILE_DIR/$APP_BIN"
    else
      row note app 'not built yet (./openstation.sh build)'
    fi
  fi
  row note 'work folder' "$(work_dir)"

  if [ "$missing" -gt 0 ]; then
    say "$missing required item(s) missing. Run: ./openstation.sh setup"
    RC=1
  else
    say 'everything needed to build is in place.'
    RC=0
  fi
}

show_help() {
  cat <<'EOF'
OpenStation - setup and run

Usage:
  ./openstation.sh [command] [options] [-- extra arguments]

Commands:
  (none)   set up whatever is missing, build (optimized), and start the app
  setup    install and verify the build prerequisites (asks before each install)
  run      build (optimized) and start the app (extra arguments go to the app)
  build    build the app                  (extra arguments go to cargo build)
  test     run the tests                  (extra arguments go to cargo test;
                                           without any: --workspace)
  check    the full gate: cargo fmt --check, clippy -D warnings, all tests
  smoke    start the app, save one screenshot, and exit
  perf     build (optimized), then time loading and turning a generated
           1M-triangle model, indexed and unindexed (extra arguments go to
           the app, e.g. -- --triangles 200000); needs a GPU, not run in CI
  doctor   report what is installed; changes nothing
  pack     build (optimized, with the git commit in --version and About) and put
           everything into dist/OpenStation-transfer.tar.gz for another computer;
           if that build fails, the sources only (also done, without a build,
           after every successful build of the app)
  help     this text

Options:
  --release    optimized build for build/test/smoke (starting the app and perf are optimized already)
  --debug      start the app (or perf) from the quick-to-compile, slow-to-run debug build
  --offline-sources  with pack: add every Rust library (about 470 MB) so the archive
               builds without internet
  --yes, -y    answer yes to install questions
  --dry-run    with setup: show what would be done, change nothing
  --help, -h   this text
  (--linker and --accept-microsoft-license are Windows-only and ignored here)

Environment:
  OPENSTATION_WORKDIR   folder the app starts in (default: Documents/OpenStation)
  OPENSTATION_NO_PACK   1: do not write the transfer archive after a build
  CARGO_TARGET_DIR      build output folder (default: target/ in the checkout)

Examples:
  ./openstation.sh
  ./openstation.sh run -- --demo-sim 0.75
  ./openstation.sh test -p kine
  ./openstation.sh perf
  ./openstation.sh setup --dry-run
EOF
}

# --- main -------------------------------------------------------------------

if [ "$HELP" = 1 ] || [ "$COMMAND" = help ]; then
  show_help
  exit 0
fi

case $COMMAND in
  '' | start | setup | run | build | test | check | smoke | perf | doctor | pack) ;;
  *)
    err "unknown command '$COMMAND'. Run: ./openstation.sh help"
    exit 2
    ;;
esac

if [ "$DRY_RUN" = 1 ] && [ "$COMMAND" != setup ]; then
  err '--dry-run only applies to setup.'
  exit 2
fi

# Checks must not trigger a silent toolchain download; setup installs explicitly.
RUSTUP_AUTO_INSTALL=0
export RUSTUP_AUTO_INSTALL

case $COMMAND in
  setup) do_setup ;;
  doctor) run_doctor ;;
  build)
    ensure_ready
    build_app ${1+"$@"}
    say "built: $(app_exe)"
    do_pack auto
    ;;
  pack)
    build_for_pack
    if [ "$VENDOR" = 1 ]; then do_pack manual vendor; else do_pack manual; fi
    ;;
  test)
    ensure_ready
    run_tests ${1+"$@"}
    ;;
  check)
    ensure_ready
    run_check
    ;;
  smoke)
    ensure_ready
    run_smoke ${1+"$@"}
    ;;
  perf)
    ensure_ready
    run_perf ${1+"$@"}
    ;;
  *)
    ensure_ready
    build_app
    do_pack auto
    run_app ${1+"$@"}
    ;;
esac
exit "$RC"

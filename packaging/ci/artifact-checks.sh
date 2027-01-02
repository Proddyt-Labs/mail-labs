#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# What the published release files are, held against the security baseline
# (docs/casa-requirements.md): one line a finding, `<ID> ok|bad <words>`, for
# `cargo xtask baseline --results`. The files are read, never run.
#
#   packaging/ci/artifact-checks.sh linux <dir> [--part]
#                                                   the Linux and Windows programs (readelf,
#                                                   llvm-readobj, gitleaks), the .deb, the signed checksums
#   packaging/ci/artifact-checks.sh macos <dir>     the .dmg's app and the CLI (macOS only)
#   packaging/ci/artifact-checks.sh macos-damaged <dir>
#                                                   a test of these checks: the signature check
#                                                   passes the app and the CLI as they are, and
#                                                   refuses copies changed in either architecture
#
# <dir> holds the release's files: all of them, or, with --part (a look by hand), at least those
# the checks open. A file that isn't there is an error: nothing is passed over.
# The Windows signatures are checked by the workflow itself, on Windows. Bash 3.2 (macOS) runs it.
set -euo pipefail

mode="${1:?linux, macos or macos-damaged}"
part="${3:-}"
[[ -z "$part" || "$part" == --part ]] || { echo "--part, not $part" >&2; exit 2; }
dir="$(cd "${2:?the folder with the release files}" && pwd)"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

die() {
  echo "::error::$*" >&2
  exit 1
}

# `say <ID> <name> <words> <command...>`: whether the file is what the words say (ok) or not (bad).
# The words are the same either way: `xtask/artifact-failures.txt` names a check by them.
say() {
  local id="$1" name="$2" words="$3"
  shift 3
  if "$@"; then echo "$id ok $name: $words"; else echo "$id bad $name: $words"; fi
}
has() { grep -qE -- "$1" "$2"; }
hasnt() { ! grep -qE -- "$1" "$2"; }

# gitleaks finds nothing in a program's text. (It doesn't know the Google Desktop client's value,
# which is there by design: the baseline's DASA-1.2.4.) Its rules for named kinds of key only: the
# generic one guesses from the words beside a string, and in a program those are any others.
printf '[extend]\nuseDefault = true\ndisabledRules = ["generic-api-key"]\n' >"$work/gitleaks.toml"
clean() { strings -n 8 "$1" | gitleaks stdin --config "$work/gitleaks.toml" --no-banner --redact --log-level error >&2; }

# The one file in $dir that a pattern names.
one() {
  local found
  found="$(find "$dir" -maxdepth 1 -name "$1" | LC_ALL=C sort)"
  [[ -n "$found" ]] || die "no $1 in $dir"
  [[ "$(printf '%s\n' "$found" | wc -l)" -eq 1 ]] || die "more than one $1 in $dir"
  printf '%s\n' "$found"
}

elf() { # <program> <name>
  local h="$work/h" s="$work/s"
  readelf -hldW "$1" >"$h"
  readelf --dyn-syms -W "$1" >"$s"
  say DASA-4.1.1 "$2" "PIE" has 'Type: +DYN' "$h"
  say DASA-4.1.1 "$2" "a stack that can't run code" has 'GNU_STACK .* RW +0' "$h"
  say DASA-4.1.2 "$2" "RELRO" has 'GNU_RELRO' "$h"
  say DASA-4.1.2 "$2" "bound at start" has 'BIND_NOW|Flags:.* NOW' "$h"
  say DASA-4.1.2 "$2" "with stack canaries" has '__stack_chk_(fail|guard)' "$s"
  say DASA-4.1.3 "$2" "with fortified functions" has '__[a-z]+_chk(@|$| )' "$s"
  say DASA-1.5.2 "$2" "free of a run path" hasnt '\((RPATH|RUNPATH)\)' "$h"
  say DASA-1.2.4 "$2" "free of known secrets" clean "$1"
}

pe() { # <program> <name> <x64|x86|arm64>
  local h="$work/h"
  llvm-readobj --file-headers --coff-load-config "$1" >"$h"
  say DASA-2.1.1 "$2" "ASLR" has 'CHARACTERISTICS_DYNAMIC_BASE' "$h"
  say DASA-2.1.1 "$2" "DEP" has 'CHARACTERISTICS_NX_COMPAT' "$h"
  say DASA-2.1.2 "$2" "Control Flow Guard" has 'CHARACTERISTICS_GUARD_CF' "$h"
  # What it imports comes from System32 (LOAD_LIBRARY_SEARCH_SYSTEM32), and so does what it asks for
  # by name while it runs (the manifest); packaging/ci/planted-dll.ps1 tries both.
  say DASA-1.5.2 "$2" "importing from System32 alone" has 'DependentLoadFlags: 0x800$' "$h"
  say DASA-1.5.2 "$2" "with a manifest that names System32" has 'loadFrom="%SystemRoot%.system32' "$1"
  if [[ "$3" = x86 ]]; then
    say DASA-2.1.4 "$2" "SafeSEH" has 'SEHandlerCount: [1-9]' "$h"
  else
    say DASA-2.1.3 "$2" "high-entropy ASLR" has 'CHARACTERISTICS_HIGH_ENTROPY_VA' "$h"
  fi
  say DASA-1.2.4 "$2" "free of known secrets" clean "$1"
}

# SHA256SUMS.txt is signed with one of the program's own release keys, and every file in $dir is in
# it and matches; every file of the list is here, unless --part. (The build's provenance is made
# after the list and isn't in it.)
sums() {
  local key raw f version ok=1
  # The release's version, from a file every release has.
  version="$(one 'mailcraft-[0-9]*-linux-x86_64.deb')"
  version="${version##*/mailcraft-}"
  version="${version%-linux-x86_64.deb}"
  sed -E 's/^[0-9a-f]{64} [ *]//' "$dir/SHA256SUMS.txt" >"$work/listed"
  while IFS= read -r f; do
    case "$f" in
      SHA256SUMS.txt | SHA256SUMS.txt.sig | SHA256SUMS.txt.asc | "mailcraft-$version.intoto.jsonl") continue ;;
    esac
    grep -qxF -- "$f" "$work/listed" ||
      { echo "::error::$f isn't in SHA256SUMS.txt" >&2; return 1; }
  done < <(cd "$dir" && find . -mindepth 1 -maxdepth 1 | sed 's|^\./||')
  (cd "$dir" && sha256sum --quiet --strict ${part:+--ignore-missing} -c SHA256SUMS.txt) >&2 || return 1
  openssl base64 -d -A -in "$(one SHA256SUMS.txt.sig)" -out "$work/sig" || return 1
  # shellcheck disable=SC2013 # one key a word, no spaces in base64
  for key in $(grep -E '^pub const RELEASE_KEYS' "$root/crates/net/src/update.rs" | grep -oE '[A-Za-z0-9+/]{43}='); do
    raw="$work/key.der"
    # An ed25519 public key as DER: this header, then the 32 bytes.
    { printf '\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00'; printf '%s' "$key" | openssl base64 -d -A; } >"$raw"
    if openssl pkeyutl -verify -pubin -keyform DER -inkey "$raw" -rawin -in "$dir/SHA256SUMS.txt" -sigfile "$work/sig" >/dev/null 2>&1; then ok=0; fi
  done
  return "$ok"
}

# SHA256SUMS.txt.asc is a good GPG signature of the list by the release's key, kept in the
# repository. There is neither yet (the baseline's D6): the check fails until there are both.
gpg_signed() { gpg_verify "$dir/SHA256SUMS.txt.asc" "$dir/SHA256SUMS.txt"; }

gpg_verify() { # <signature> <file>
  local key="$root/packaging/release-gpg.asc" home="$work/gpg"
  [[ -s "$key" && -s "$1" ]] || return 1
  { mkdir -p "$home" && chmod 700 "$home"; } || return 1
  gpg --homedir "$home" --batch --quiet --import "$key" >&2 || return 1
  gpg --homedir "$home" --batch --verify "$1" "$2" >&2
}

# The .deb carries a signature (debsigs' `_gpgorigin`, over its three members in their order) that
# verifies with that same key. A member of that name alone is no signature.
deb_signed() { # <deb>
  local control data
  control="$(ar t "$1" | grep '^control\.tar')" || return 1
  data="$(ar t "$1" | grep '^data\.tar')" || return 1
  ar t "$1" | grep -x _gpgorigin >/dev/null || return 1
  ar p "$1" _gpgorigin >"$work/deb.sig" || return 1
  { ar p "$1" debian-binary && ar p "$1" "$control" && ar p "$1" "$data"; } >"$work/deb.signed" || return 1
  gpg_verify "$work/deb.sig" "$work/deb.signed"
}

linux() {
  local arch f at
  command -v gitleaks >/dev/null || die "gitleaks not found (packaging/ci/install-gitleaks.sh)"
  command -v llvm-readobj >/dev/null || die "llvm-readobj not found (apt-get install llvm)"
  for arch in x86_64 aarch64; do
    at="$work/linux-$arch"
    mkdir "$at"
    f="$(one "mailcraft-[0-9]*-linux-$arch.tar.gz")"
    tar -xzf "$f" -C "$at"
    for p in mailcraft mailcraft-cli; do
      f="$(find "$at" -type f -name "$p" -path '*/bin/*' | head -n 1)"
      [[ -n "$f" ]] || die "no $p in the $arch tar.gz"
      elf "$f" "linux-$arch/$p"
    done
  done
  for arch in x64 x86 arm64; do
    at="$work/windows-$arch"
    mkdir "$at"
    f="$(one "mailcraft-[0-9]*-windows-$arch-portable.zip")"
    unzip -q "$f" -d "$at"
    for p in mailcraft.exe mailcraft-cli.exe; do
      f="$(find "$at" -type f -name "$p" | head -n 1)"
      [[ -n "$f" ]] || die "no $p in the $arch zip"
      pe "$f" "windows-$arch/$p" "$arch"
    done
  done
  say DASA-1.6.3 "deb" "signed" deb_signed "$(one 'mailcraft-[0-9]*-linux-x86_64.deb')"
  say DASA-1.6.2 "SHA256SUMS.txt" "signed with a release key, and every file here matching" sums
  say DASA-4.2.1 "SHA256SUMS.txt" "signed with GPG" gpg_signed
}

macho() { # <what codesign reads> <program> <name>
  local h="$work/h" s="$work/s" e="$work/e" a
  for a in x86_64 arm64; do
    otool -arch "$a" -hv "$2" >"$h"
    nm -arch "$a" -u "$2" >"$s"
    say DASA-3.1.1 "$3 ($a)" "PIE" has '[[:space:]]PIE([[:space:]]|$)' "$h"
    say DASA-3.1.2 "$3 ($a)" "with stack canaries" has '___stack_chk_(fail|guard)' "$s"
    # Each architecture has a signature of its own, and codesign shows this computer's alone.
    codesign -d -a "$a" --verbose=4 "$1" >"$h" 2>&1 || die "$3 ($a): codesign can't read it"
    codesign -d -a "$a" --entitlements - --xml "$1" >"$e" 2>/dev/null || die "$3 ($a): codesign can't read its entitlements"
    say DASA-3.3.1 "$3 ($a)" "under the Hardened Runtime" has 'flags=.*runtime' "$h"
    say DASA-3.3.2 "$3 ($a)" "free of dangerous entitlements" hasnt 'com\.apple\.security\.cs\.' "$e"
    say DASA-3.2.1 "$3 ($a)" "signed with a Developer ID" has '^Authority=Developer ID Application' "$h"
  done
  # What is above is only what the signature says; this is whether the code still matches it.
  say DASA-3.2.1 "$3" "as it was signed" sealed "$1"
}

# Whether the code of an app or a program is what was signed, in every architecture.
sealed() { codesign --verify --strict --all-architectures "$1"; }

# Mount the disk image at $work/mnt and unpack the CLI into $work/cli.
unpack_macos() {
  local dmg mnt="$work/mnt"
  mkdir "$mnt" "$work/cli"
  dmg="$(one 'mailcraft-[0-9]*-macos-universal.dmg')"
  hdiutil attach "$dmg" -nobrowse -readonly -mountpoint "$mnt" >&2
  # ($work and not $mnt, which is gone by the time the script ends. Nothing is removed under a
  # disk image that is still mounted.)
  trap 'hdiutil detach "$work/mnt" >&2 && rm -rf "$work"' EXIT
  ditto -x -k "$(one 'mailcraft-cli-[0-9]*-macos-universal.zip')" "$work/cli"
  cli="$(find "$work/cli" -type f -name mailcraft-cli | head -n 1)"
  [[ -n "$cli" ]] || die "no mailcraft-cli in the zip"
}

macos_damaged() {
  local a app at cli
  unpack_macos
  app="$work/mnt/MailCraft.app"
  sealed "$app" || die "the app's signature doesn't verify as it is"
  sealed "$cli" || die "the CLI's signature doesn't verify as it is"
  for a in x86_64 arm64; do
    rm -rf "$work/copy.app" "$work/copy"
    ditto "$app" "$work/copy.app"
    ditto "$cli" "$work/copy"
    damage "$work/copy.app/Contents/MacOS/MailCraft" "$a"
    damage "$work/copy" "$a"
    for at in "$work/copy.app" "$work/copy"; do
      if sealed "$at" 2>/dev/null; then die "${at##*/} changed in its $a code still verifies"; fi
      echo "refused, as it should be: ${at##*/} changed in its $a code"
    done
  done
}

# Change a few bytes in the middle of one architecture of a universal program.
damage() { # <program> <architecture>
  local offset size was now
  read -r offset size < <(lipo -detailed_info "$1" |
    awk -v a="$2" '$1 == "architecture" { on = $2 == a } on && $1 == "offset" { o = $2 } on && $1 == "size" { print o, $2; exit }')
  [[ -n "$offset" && -n "$size" ]] || die "no $2 in $1"
  chmod u+w "$1"
  was="$(shasum -a 256 <"$1")"
  printf 'MailCraft test' | dd of="$1" bs=1 seek=$((offset + size / 2)) conv=notrunc 2>/dev/null
  now="$(shasum -a 256 <"$1")"
  [[ "$was" != "$now" ]] || die "$1 wasn't changed"
}

macos() {
  local dmg cli mnt="$work/mnt"
  unpack_macos
  dmg="$(one 'mailcraft-[0-9]*-macos-universal.dmg')"
  macho "$mnt/MailCraft.app" "$mnt/MailCraft.app/Contents/MacOS/MailCraft" "macos/MailCraft.app"
  spctl -a -vv -t exec "$mnt/MailCraft.app" >"$work/g" 2>&1 || true
  say DASA-3.2.1 "macos/MailCraft.app" "accepted by Gatekeeper as notarized" has 'source=Notarized Developer ID' "$work/g"
  say DASA-3.2.1 "macos/MailCraft.app" "stapled" xcrun stapler validate -q "$mnt/MailCraft.app"
  spctl -a -vv -t open --context context:primary-signature "$dmg" >"$work/g" 2>&1 || true
  say DASA-1.6.3 "dmg" "signed by a known developer" has 'accepted' "$work/g"
  say DASA-3.2.1 "dmg" "stapled" xcrun stapler validate -q "$dmg"
  macho "$cli" "$cli" "macos/mailcraft-cli"
  # (A bare program can't carry a ticket: Apple is asked for it.)
  say DASA-3.2.1 "macos/mailcraft-cli" "notarized" codesign --verify --strict --check-notarization -R=notarized "$cli"
}

case "$mode" in
  linux) linux ;;
  macos) macos ;;
  macos-damaged) macos_damaged ;;
  *) die "linux, macos or macos-damaged, not $mode" ;;
esac

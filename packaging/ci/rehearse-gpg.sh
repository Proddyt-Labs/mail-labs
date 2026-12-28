#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# The GPG signing of a release (packaging/sign-gpg.sh), rehearsed with a throwaway key on the files
# of a dry run, so that its first run isn't in a release (docs/releasing.md › The GPG key):
#
#   packaging/ci/rehearse-gpg.sh <folder with the .deb files and SHA256SUMS.txt>
#
# The files themselves are left as they are: copies are signed. It fails if one of them can't be
# signed, if a signature doesn't verify, or if one that shouldn't verify does.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
dir="${1:?usage: packaging/ci/rehearse-gpg.sh <folder>}"
unset MAILCRAFT_GPG_KEY MAILCRAFT_GPG_PUBLIC
fail() { echo "::error::$1"; exit 1; }

work="$(mktemp -d)"
end() {
  for home in "$work/key" "$work/other"; do gpgconf --homedir "$home" --kill all 2>/dev/null || true; done
  rm -rf "${work:?}"
}
trap end EXIT
mkdir "$work/files"
cp "$dir"/*.deb "$dir/SHA256SUMS.txt" "$work/files/"

# Two keys as docs/releasing.md has the owner make one: ed25519, for signing alone, no passphrase.
for name in key other; do
  mkdir -m 700 "$work/$name"
  gpg --homedir "$work/$name" --batch --quiet --pinentry-mode loopback --passphrase '' \
    --quick-generate-key "MailCraft rehearsal ($name)" ed25519 sign 1d 2>/dev/null
  gpg --homedir "$work/$name" --batch --armor --export >"$work/$name.asc"
done
key="$(gpg --homedir "$work/key" --batch --pinentry-mode loopback --passphrase '' --armor --export-secret-keys)"
sign() { MAILCRAFT_GPG_KEY="$key" MAILCRAFT_GPG_PUBLIC="$work/$1.asc" "$root/packaging/sign-gpg.sh" "$2" "$work/files"; }

# With another public key in the repository than the secret's, nothing may pass.
if sign other sums >/dev/null 2>&1; then fail "a signature by another key was taken for good"; fi
rm -f "$work/files/SHA256SUMS.txt.asc"

sign key debs
sign key sums

# Read back as whoever checks a download does, with the public key alone.
mkdir -m 700 "$work/check"
gpg --homedir "$work/check" --batch --quiet --import "$work/key.asc" 2>/dev/null
good() { gpg --homedir "$work/check" --batch --quiet --verify "$1" "$2" 2>/dev/null; }
good "$work/files/SHA256SUMS.txt.asc" "$work/files/SHA256SUMS.txt" || fail "SHA256SUMS.txt.asc doesn't verify"
for deb in "$work/files"/*.deb; do
  name="$(basename "$deb")"
  [[ "$(ar t "$deb" | tail -n 1)" == _gpgorigin ]] || fail "$name has no signature in it"
  ar p "$deb" _gpgorigin >"$work/signature"
  ar t "$deb" | head -n 3 | while read -r part; do ar p "$deb" "$part"; done >"$work/parts"
  good "$work/signature" "$work/parts" || fail "the signature in $name doesn't verify"
  printf 'x' >>"$work/parts"
  if good "$work/signature" "$work/parts"; then fail "the signature in $name verifies for something else"; fi
  if command -v dpkg-deb >/dev/null; then dpkg-deb --info "$deb" >/dev/null || fail "dpkg can't read $name once it is signed"; fi
done
echo "the GPG signing works, with a throwaway key"

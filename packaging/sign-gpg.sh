#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# GPG signatures for a release, for what people on Linux check downloads with (DASA-4.2.1,
# DASA-1.6.3; docs/releasing.md › The GPG key):
#
#   MAILCRAFT_GPG_KEY=… packaging/sign-gpg.sh debs <folder>   each .deb, in place (`_gpgorigin`, as debsigs)
#   MAILCRAFT_GPG_KEY=… packaging/sign-gpg.sh sums <folder>   SHA256SUMS.txt.asc beside SHA256SUMS.txt
#
# `debs` comes before the checksums are made, `sums` after. The key is an armoured private key
# without a passphrase, a secret of the protected `release` environment: it comes in through the
# environment only, and is kept in a throwaway key ring that goes when this ends. What it signs must
# verify by the public key in the repository, packaging/release-gpg.asc, or this fails. Without the
# secret nothing is signed, that is said, and the release carries on (forks, dry runs).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
public="${MAILCRAFT_GPG_PUBLIC:-$root/packaging/release-gpg.asc}"
what="${1:-}"
dir="${2:-}"
if [[ "$what" != debs && "$what" != sums ]] || [[ ! -d "$dir" ]]; then
  echo "usage: packaging/sign-gpg.sh debs|sums <folder>" >&2
  exit 2
fi
if [[ -z "${MAILCRAFT_GPG_KEY:-}" ]]; then
  echo "no GPG signature: MAILCRAFT_GPG_KEY isn't set"
  exit 0
fi
[[ -s "$public" ]] || { echo "::error::$public isn't there: nobody could check the signature"; exit 1; }

work="$(mktemp -d)"
end() {
  gpgconf --homedir "$work/secret" --kill all 2>/dev/null || true
  rm -rf "${work:?}"
}
trap end EXIT
mkdir -m 700 "$work/secret" "$work/check"
printf '%s\n' "$MAILCRAFT_GPG_KEY" | gpg --homedir "$work/secret" --batch --quiet --import 2>/dev/null ||
  { echo "::error::MAILCRAFT_GPG_KEY isn't a private key gpg can read"; exit 1; }
unset MAILCRAFT_GPG_KEY
gpg --homedir "$work/check" --batch --quiet --import "$public"

# sign <file> <signature> [gpg option]: made, then checked by the public key alone.
sign() {
  gpg --homedir "$work/secret" --batch --yes --pinentry-mode loopback --passphrase '' --digest-algo SHA512 \
    ${3:+"$3"} --detach-sign -o "$2" "$1"
  gpg --homedir "$work/check" --batch --quiet --verify "$2" "$1" 2>/dev/null ||
    { echo "::error::the signature of $(basename "$1") doesn't verify by $public"; exit 1; }
}

if [[ "$what" == sums ]]; then
  sign "$dir/SHA256SUMS.txt" "$dir/SHA256SUMS.txt.asc" --armor
  echo "signed SHA256SUMS.txt: SHA256SUMS.txt.asc"
  exit 0
fi

found=0
for deb in "$dir"/*.deb; do
  [[ -f "$deb" ]] || continue
  found=1
  # The three parts of a .deb in their order, and nothing else in it.
  mapfile -t parts < <(ar t "$deb")
  if [[ ${#parts[@]} != 3 || "${parts[0]}" != debian-binary || "${parts[1]}" != control.tar* || "${parts[2]}" != data.tar* ]]; then
    echo "::error::$(basename "$deb") isn't an unsigned .deb: ${parts[*]}"
    exit 1
  fi
  for part in "${parts[@]}"; do ar p "$deb" "$part"; done >"$work/parts"
  sign "$work/parts" "$work/_gpgorigin"
  cp "$deb" "$work/signed.deb"
  ar q "$work/signed.deb" "$work/_gpgorigin"
  cat "$work/signed.deb" >"$deb"
  echo "signed $(basename "$deb")"
done
[[ $found == 1 ]] || { echo "::error::no .deb in $dir"; exit 1; }

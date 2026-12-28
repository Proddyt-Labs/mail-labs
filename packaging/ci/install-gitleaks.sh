#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# Put gitleaks (MIT; the secret scan of the security baseline) on a Linux x64 runner's PATH: the
# program itself, pinned by its SHA-256. (Its GitHub action needs a licence key.)
set -euo pipefail

version=8.30.1
sum=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb

: "${RUNNER_TEMP:?for GitHub Actions runners}" "${GITHUB_PATH:?for GitHub Actions runners}"
at="$RUNNER_TEMP/gitleaks"
mkdir -p "$at"
curl --proto '=https' --tlsv1.2 -fsSL --retry 5 --retry-all-errors --max-time 120 -o "$at/gitleaks.tar.gz" \
  "https://github.com/gitleaks/gitleaks/releases/download/v$version/gitleaks_${version}_linux_x64.tar.gz"
echo "$sum  $at/gitleaks.tar.gz" | sha256sum -c -
tar -xzf "$at/gitleaks.tar.gz" -C "$at" gitleaks
echo "$at" >>"$GITHUB_PATH"

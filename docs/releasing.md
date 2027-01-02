# Releasing MailCraft

> **Last reviewed:** 2026-10-18 · **Last updated:** 2027-01-02 · **Change:** minor · **Status:** releases v0.1.0 to v0.20.0 were built and published by `release.yml` and `package.yml` on GitHub's runners, for every platform in the table below; v0.5.0 is the first with MailCraft's own release signature (`SHA256SUMS.txt.sig`, verified by the in-use key), and the Windows files are signed by UCS Care Group Limited since v0.17.0; the macOS ones aren't signed with an Apple certificate yet (gap #18).

This file is MailCraft's release recipe. The scripts in `packaging/` are WordCraft's with MailCraft's
names, and differ from them only where the program does (what it opens, its description, its
permissions, its own installer identity), so a release has exactly the files a Craft app's has,
under the same names.

MailCraft lives outside the storytold organisation, so it cannot use the organisation's shared
release workflow (that one needs the organisation's runners and its `release` environment).
`.github/workflows/release.yml` and `package.yml` are MailCraft's own and run on GitHub's
standard runners in any public repository, a fork included. If the repository moves into the
organisation, call `storytold/craft-common-actions/.github/workflows/release.yml` instead, as
WordCraft does.

1. Release notes: `packaging/release-notes.md` is the release's text on GitHub and on the
   website's changelog, which shows it as written. It opens with **MailCraft <version> in short**:
   a headline list of six to ten lines, a few words each, of what a tester would notice (the main
   new features, then safety and sturdiness in a line each, then a line pointing to the fixes), each with
   its issue linked where there is one. **What's new** then says what each feature does. Under
   **Fixes**, one line for each user-visible fix, each linking the issue it resolves (or its PR
   when there was no issue) in full, `[#123](https://github.com/GITHUB_REPOSITORY/issues/123)`,
   because the website does not link a bare `#123`; thank whoever reported it. Check the list
   against everything merged since the
   last tag, `gh pr list --state merged --search "merged:>YYYY-MM-DD" --json number,title,closingIssuesReferences`:
   every user-visible change is in the notes, and a security fix always is. Lines are added as
   fixes merge and cleared when the next release's notes start.

   A pull request doesn't edit **Fixes** or **What's new** in `packaging/release-notes.md`: it
   adds its line as a file of its own, `packaging/release-notes.d/fixes/<issue>.md` (a feature:
   `new/<issue>.md`), named by the issue it resolves, or its own number, or a short name when it
   has neither, and holding the line exactly as it reads under the heading (`- …`, more than one
   if it needs). So two pull requests never conflict over the notes. `cargo xtask release-notes`
   prints the notes with every fragment joined in, newest first, and changes nothing; `cargo xtask
   ci` checks that they join. A release run builds the draft's notes this way, from the commit
   it builds, and changes nothing in the repository: the notes are not public until the release
   is published (step 5). **In short** is written on the draft. After Publish, a pull request
   puts the published text into `packaging/release-notes.md` and removes the fragments it holds
   (step 6).

   Google Play has its own short notes, `packaging/play-notes.txt`: the version on the first line,
   then the text for Android, at most 500 characters. Write them in the pull request that bumps the
   version (step 2); a test fails until their first line is the new version. The release run puts
   them on the draft in Play Console.

   The documents' tables are joined the same way: a pull request adds its row of a document's
   **Revision history** (or of `ROADMAP.md`'s **Progress log**) as a file of its own,
   `docs/log.d/<document without .md>/revisions/<name>.md` (`progress/` for the progress log;
   [`docs/log.d/README.md`](log.d/README.md)). `cargo xtask docs-log` prints the documents with
   the rows joined in and changes nothing; `cargo xtask ci` checks them. In the pull request
   after Publish (step 6), `cargo xtask docs-log --write` puts the rows into their tables by
   date, newest first, and removes the fragments. Then set the status line of each document that
   got rows: **Last updated** is its newest row's date, and **Change** is the largest kind among
   them. Pull requests don't touch status lines, so this is the only place they change.
   Before the release run, a maintainer reads every row of
   [`casa-requirements.md`](casa-requirements.md) against the commit to be released. A requirement
   that no longer holds stops the release, as a failing check would. Once the release is
   published, the Release artifact checks workflow (`.github/workflows/release-artifacts.yml`)
   looks at the published files' hardening and signatures and holds them against that document: a
   red run there is a release blocker for the next one, at least. A failure that is known is in
   `xtask/artifact-failures.txt`, check by check; take a line out when it is fixed. On a pull
   request the files are those of the last release, so what that release was known to fail is only
   a warning there, and the change that fixes a gap can make its row a PASS. A run started by
   hand uses the baseline of the branch it is started on and says so: it doesn't clear a red run
   made at publication.
2. Bump the version in a pull request of its own: `cargo xtask version set 0.2.0` (the one source
   of truth is `[workspace.package] version`; the app shows it in `--version` and About, with the
   commit from `MAILCRAFT_BUILD_SHA`) and `Cargo.lock`, nothing else, so it says nothing about the
   release but its number (a minor version for new features, a patch for fixes alone). It merges
   through the queue like any other.
3. Start the release run on `main`:
   `gh workflow run release.yml --ref main -f kind=release -f sha=$(git rev-parse origin/main)`
   (after a `git fetch`; or Actions › Release › Run workflow, kind `release`, with the commit in
   `sha`). Only someone on the allow-list in `packaging/ci/release-gate.sh` may start one:
   `benandez`, `James-Chapman`, `Jeremy8776` (compared without regard to case). It builds the
   top of `main` at that moment; with `sha` given, it refuses unless that top is the commit you
   checked, so a pull request merged in between doesn't ship unannounced. The first job
   (`version`) refuses the run unless it is on `main`, `ci-ok` passed on its commit (below), the
   person who started it is on the list, and the version in `Cargo.toml` has neither a published
   release nor a tag yet. Each job that signs then waits in the `release` environment for one of
   its required reviewers (the same three people) to approve it: Actions › the run › Review
   deployments › `release` › Approve and deploy. The person who started the run may approve it.
   The jobs reach the environment at different times (Windows and macOS once they are built,
   Android, then the draft), so approve each as it comes. Then it builds:

| Platform | Artifacts | Signing |
|---|---|---|
| macOS | universal `MailCraft.app` in a `.dmg`, universal CLI zip | Developer ID + notarization (`APPLE_*` secrets) |
| Windows | x64, x86 and arm64 `.msi` + portable `.zip` | Azure Artifact Signing (`AZURE_*` secrets, OIDC sign-in) or a certificate (`WINDOWS_CERTIFICATE*`) |
| Linux | x86_64 and aarch64 `.AppImage` (+ `.zsync` for AppImageUpdate), `.flatpak` bundle, `.deb`, `.rpm`, `.tar.gz` | checksums |
| FreeBSD | x86_64 `.tar.gz` (built in a FreeBSD VM; tried on every release run, on a test build only when asked for; when the VM build fails, the release goes out without it and the run shows a warning) | checksums |
| Web | `mailcraft-web-<version>.tar.gz` (static site: `index.html`, wasm, glue, `manifest.json`) | checksums; the manifest's SHA-256 is in the release notes |

4. The run makes ONE **draft** GitHub release, `MailCraft v<version>`, at the commit it built,
   with every file and a `SHA256SUMS.txt` (`sha256sum` format). The draft has **no tag**: GitHub
   makes the tag `v<version>` when the draft is published. Its notes are
   `packaging/release-notes.md` with every fragment of that commit joined in, so they start
   from the previous release's text with the new lines at the top of each section. Starting the
   run again for the same version makes a new draft at the new commit with the new files
   ("Re-run failed jobs" keeps the old commit) and **never deletes or changes the earlier
   draft**. The new draft starts with the earlier draft's **notes**, which may have been edited:
   when they differ from the new commit's, the run says so in a warning, and any new lines
   (`cargo xtask release-notes` at that commit) go in by hand. It is named apart from the
   earlier one, `MailCraft v<version> (new draft, run <n> at <commit>)`, and the run's summary
   names the earlier draft's id: compare the two drafts' notes (an edit made to the earlier one
   while the run uploaded is only there), bring any edit across, delete the earlier draft by
   hand, and rename the new one `MailCraft v<version>` before publishing. With two drafts of the
   version left, the next run stops until one is deleted. The workflow works on its own draft by
   its id alone and never changes a published release: when the version is already published,
   or is published while the run uploads, the run deletes its own draft (only while it is still
   a draft) and fails, and says so. A version with a suffix
   (`0.2.0-rc.1`) is marked as a pre-release. Once the draft holds every file, the run's
   artifacts are deleted, all but `android-signed-aab` (not in the draft; kept its day for a
   Google Play upload by hand). When the Android run failed, none is deleted: "Re-run failed
   jobs" runs Android and the draft job again, and the draft job needs them. A deletion that
   fails is a warning: the artifact expires after its day anyway. On a failure they all expire
   after a day, so "Re-run failed jobs" works within that day; after it, start a new run.
5. Check the draft, and **publish nothing while a release run is still going** (it may be
   uploading to a new draft). Check its files, names and checksums, the Windows signature lines
   in the log, the APK. Write **In short** into its notes and take out the previous release's
   lines (those below the new ones in each section). Right before publishing, check again what
   anyone with write access could have changed since: the draft's target is the commit the run
   built (the run's summary names it); its files match `SHA256SUMS.txt` and the signature
   (`gh release download v0.2.0 -D check && cd check && sha256sum -c SHA256SUMS.txt`, and
   Checking by hand, below); and no tag `v0.2.0` exists yet (`git ls-remote --tags origin
   v0.2.0` prints nothing; Publish would otherwise take that tag's commit). Then a repository
   admin publishes it: Releases › the draft › Edit › Publish release, or `gh release edit v0.2.0
   --draft=false`. An edit of the draft through the API (`gh api -X PATCH …/releases/<id>`) names the
   tag every time (`-f tag_name=v0.2.0`): without it GitHub gives the draft the tag
   `untagged-…`, and Publish would lock that one. Only an admin can, because publishing makes the `v*` tag and the **Release
   tags** ruleset lets only admins make one (Repository settings, below). With immutable
   releases on, nothing of a published release (its files, its tag) can be changed afterwards.
   The tag and the notes are not public until Publish; the run's log and step summary (the
   version, the file names, the checksums) are public on a public repository, and so are its
   artifacts, for at most a day (below). The update check and the website read published
   releases only.
6. Right after Publish, a documentation-only pull request **through the queue** (not merged past
   it, which would leave the top of `main` without the `ci-ok` the next release run needs) brings the
   repository up to date, with only what the released commit held: `packaging/release-notes.md`
   becomes the published text (`gh release view v0.2.0 --json body --jq .body`, with the
   repository's name turned back into `GITHUB_REPOSITORY`), the release-note fragments of the
   released commit are removed (`git ls-tree -r --name-only <commit> packaging/release-notes.d`),
   and `cargo xtask docs-log --write` joins the document rows, with any fragment added after the
   released commit set aside while it runs. The tagged commit's own notes file is therefore the
   previous release's; the binaries are what was tagged.
7. Announce it to the testers: a comment on [#11](https://github.com/UCSLabs/mailcraft/issues/11)
   headed `## MailCraft v<version> is out`, with the download link and the release's headlines
   (the tester welcome promises it): the notes' **in short** list. Add anyone who signed up since to #11's Testers table.

A run of `release.yml` builds only on `main`, and only a commit `ci-ok` passed on: the first job
(`version`) checks both and every other job needs it, so a run on a branch, or on a commit that
CI never passed, stops before anything is built. Only CI's own run for `main` counts: the
`ci-ok` of `.github/workflows/ci.yml` on a push to `main` or in the merge queue, on that very
commit. The merge queue runs the whole suite; so does a push, unless the merge queue's run already
passed on the same commit. A pull request's `ci-ok` (which may have run only the tests
of the packages it changed) and a job named `ci-ok` in any other workflow don't, and when any of
CI's `ci-ok` checks on the commit failed or is still running, the run is refused. Every pull
request merged through the queue gets one, documentation alone included, so the bump's merge
commit can be released as soon as it is merged. A pull request merged by an admin past the queue
gets none when it changes documentation alone (the push run skips it): merge the next one through
the queue, or start the release once a commit with CI's `ci-ok` is at the top of `main`. This is
a quality gate, not a security boundary: whoever can merge to `main` decides what CI runs. The
boundary is the `release` environment's required reviewers (below).

Who may start a release run is the allow-list in `packaging/ci/release-gate.sh`. The `version`
job runs that gate, and so does every job that signs, as its first step after the checkout:
each stops unless the run was started by hand (`workflow_dispatch`) with kind `release`, on
`main`, by someone on the list, and, for a re-run, re-run by someone on it too. Logins are
compared without regard to case, as GitHub treats them. The list is repository code, which
anything merged to `main` can change, so it is a second check, not the boundary: the boundary is
the `release` environment's required reviewers, the same people, which GitHub enforces whatever
the repository's code says (below). A change to the list changes the reviewers too. The `version` job
says `release=true` only after all its checks, and only then do the jobs that sign start.
`cargo xtask workflows` fails when a workflow can be started by a tag, when a job that holds
signing material doesn't run the gate first (with no `if:`, no `continue-on-error`, in bash or
pwsh, after a checkout of this commit alone), sets `SIGN` to anything but its own `sign` input or
holds its environment in a test build, runs a step with `always()`, `failure()` or
`cancelled()` that holds a secret or a signing script, names its environment by any expression
but the signing one, or (in `release.yml`) doesn't wait for `version`'s `release`; when the
`version` job takes a `ci-ok` from anything but CI; and when a release run's artifacts are kept
longer than a day (three on a test build) or the draft job doesn't delete them. It is a check
against mistakes in reviewed code, not against someone who can change it. Building and signing are separate jobs. The Windows and macOS
programs are compiled in jobs that hold no signing secret and name no environment
(`package.ps1 -BuildOnly`, `package.sh --build-only`); each hands its binaries on as an artifact
with a list of their SHA-256 and gives that list's digest as a job output
(`packaging/ci/handoff.sh`). The jobs that sign check out the scripts afresh, check what they
downloaded against that digest, and sign and package it (`-SkipBuild -NoRun`,
`--skip-build --no-run`) with the systems' own signing tools and the pinned Artifact Signing
client; they never run cargo, rustup or a program built here. The programs are run (the CLI,
the window's `--version`, the MSI installed and removed) in check jobs that hold no secret. Every
release file comes with the digest of the job that made it, and the job that makes the draft
checks them all before it makes `SHA256SUMS.txt`, which it signs with the runner's OpenSSL, not
with anything compiled from this repository. `cargo xtask workflows` (part of `cargo xtask ci`)
fails when a job with a signing secret, an Azure sign-in, a keychain import or the `release`
environment runs cargo, rustup or a built program. Its one exception is the Google Play
uploader (below): built in a job without secrets and handed on by digest, it may run in a job
whose only secret is the Play key, and nothing else built may run there. Release builds use no build cache
(`Swatinem/rust-cache` is for CI only). The Google desktop client (`MAILCRAFT_GOOGLE_CLIENT_ID`,
`MAILCRAFT_GOOGLE_CLIENT_SECRET`) is read by the build jobs, which name no environment, so it is
a secret of the repository, not of the `release` environment.

Signing secrets (`APPLE_*`, `WINDOWS_CERTIFICATE*` and `AZURE_*`) are secrets of the `release`
environment, not of the repository. Windows signing with Azure Artifact Signing has no client
secret: the job signs in with GitHub's OIDC token (`azure/login`), which the app registration's
federated credential accepts only from the `release` environment; its secrets are
`AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT` and
`AZURE_CERT_PROFILE`. Keep that credential's subject `environment:release`: never widen it to
`ref:refs/heads/main`, which would let a test build's Windows job (which runs on `main`, with
`id-token: write` and no environment) sign in to Azure. That environment accepts the branch
`main` only, and each job in it waits for one of its required reviewers (`benandez`,
`James-Chapman`, `Jeremy8776`; whoever started the run may approve it) to approve it: anything
merged to `main` can change the workflows and the allow-list, so the approval, which GitHub
enforces outside the repository, is what keeps the signing keys from a change nobody on the list
saw. The Windows and macOS jobs that sign, the Android signing and Google Play jobs, and the job
that makes the draft run in it, and only on a release run. Publishing is a repository admin's
alone (the **Release tags** ruleset), and immutable releases keep a published release as it was.
What a stolen account could still do: one of the three can start a run and approve it itself, so
with one of those accounts someone could sign a draft of whatever is on `main` (which that
account may have merged); only an admin's account could then publish it. Run artifacts on a public repository can be downloaded by anyone signed in to GitHub
while they exist: a release run's are kept a day and deleted as soon as the draft holds the
files, so they are there for about as long as the run takes; when the Android run failed, or the
run failed before the draft, they stay their day, and `android-signed-aab` always does. Without the secrets the builds are unsigned
(ad-hoc on macOS) and the scripts say so, so forks still build. The Windows files are
signed since v0.17.0; the Apple secrets aren't set yet, so the macOS builds are signed ad hoc. There is no riscv64 Linux build, and no Flathub manifest is published.

### Repository settings

The settings a release depends on, which an admin changes by hand (Settings, on GitHub), in this
order. The order keeps a required reviewer on the `release` environment at every moment:

1. **Immutable releases:** Settings › General › Releases › tick **Enable release immutability**.
   A published release's files and tag can then no longer be changed or moved.
2. **Release tags ruleset:** Settings › Rules › Rulesets › **Release tags** (target `refs/tags/v*`;
   creating, updating and deleting restricted) › Bypass list: remove **Maintain**, keep
   **Repository admin** only. Save. Publishing a draft makes its tag, so only an admin can publish.
3. **Required reviewers:** Settings › Environments › `release` › Deployment protection rules: tick
   **Required reviewers** and add `benandez`, `James-Chapman` and `Jeremy8776` (the allow-list);
   leave **Prevent self-review** unticked; leave **Allow administrators to bypass configured
   protection rules** unticked. Save protection rules. (Keep the tag rule for now: the reviewer is
   there before anything else changes.)
4. Merge the pull request that moved releases to `main` (#2606).
5. **Deployment branches:** Settings › Environments › `release` › Deployment branches and tags ›
   Selected branches and tags: in the same edit, add the rule `main` (type **Branch**) and delete
   the `v*` tag rule. Until this step a release run is refused by the environment, so no release
   is made between steps 4 and 5.
6. Read it all back:
   - `gh api repos/UCSLabs/mailcraft/environments/release`: `required_reviewers` lists the three,
     `prevent_self_review` is `false`, `can_admins_bypass` is `false`;
   - `gh api repos/UCSLabs/mailcraft/environments/release/deployment-branch-policies`: one policy,
     `main`, type `branch`;
   - `gh api repos/UCSLabs/mailcraft/rulesets --jq '.[] | select(.name == "Release tags") | .id'`,
     then `gh api repos/UCSLabs/mailcraft/rulesets/<id> --jq .bypass_actors`: the admin role (5)
     alone;
   - `gh api repos/UCSLabs/mailcraft/immutable-releases`: `enabled` is `true`.
7. A test build, then the first release run: each signing job waits for a reviewer; a maintainer
   who isn't an admin cannot publish the draft; publishing starts no workflow.

When the allow-list in `packaging/ci/release-gate.sh` changes, change the reviewers in step 3 to
match, in the same sitting. The Azure federated credential keeps its subject
`environment:release`.

## Google Desktop OAuth release readiness

Desktop Google sign-in (#232) uses IMAP/SMTP XOAUTH2; it does not ship browser Gmail (#233).
The [account guide](google-accounts.md) is the user-facing reference. Before advertising Google
sign-in for general use, the maintainer should (done for MailCraft's registration in December
2026: verified by Google after a CASA assessment at AL1; repeat the checks for each
re-verification and the yearly CASA revalidation):

1. Supply and own the official **Desktop app** registration and its matching ID/registration
   value through the approved build configuration. Development accounts and personal test-client
   values must not become release defaults. Verify the produced binary and its ID/secret pair;
   the public client-ID option alone cannot configure a release. The registration secret comes
   only from the build or process environment, never a File → Options preference. Blank, invalid
   or mismatched registration must explain why Google sign-in is unavailable and retain
   app-password setup.
2. Confirm the requested scopes (`https://mail.google.com/ openid email`), audience, support and
   privacy information. MailCraft holds itself to every applicable CASA requirement
   ([`casa-requirements.md`](casa-requirements.md), which says which are open) whether or not
   Google asks for an assessment: it is the project's own minimum and the evidence for one. Complete the applicable [restricted-scope verification][google-verification]
   before unrestricted public rollout; review Google's assessment requirements for the actual
   data flow rather than assuming either that a server assessment is always required or that a
   native client is exempt from all verification. Changing publishing status alone is not proof
   of approval. Development/testing exceptions and test-user warnings are not public verification.
3. Exercise OAuth-first setup, explicit app-password fallback, unchanged existing accounts,
   canceled and successful same-primary-address conversion, rejection of Workspace aliases as
   account identities, restart/reconnect and token renewal against the release configuration.
   Verify that changing a public client ID cannot reuse another registration's secret. Keep
   ordinary automated CI on synthetic accounts and stand-ins.
   Manual real-account acceptance requires the account owner's approval and isolated saved data.
   An SMTP AUTH/QUIT check proves authentication, not delivery; sending needs a separately
   approved test recipient and message.
4. Retest the final patch with an unskipped `cargo xtask ci` and the relevant platform packages.
   Focused tests or a prior build's successful gates do not substitute for the final source tree.
   Windows manual acceptance does not certify every platform, Workspace policy or public client.
5. Keep review, merge and public release distinct. A development implementation can be reviewed
   before Google verification is finished; maintainer approval, the contributor's own CLA,
   project-owned registration and the applicable release requirements are still required.

As of the November 3 desktop acceptance, developer registrations demonstrated Gmail and
Workspace sign-in, legacy password restart/conversion, refresh and incoming synchronization;
SMTP authentication was checked on TLS 465 and STARTTLS 587 without sending. The project's
production registration and public verification are not claimed complete. The broader
interoperability limits remain in [gaps](gaps.md) and [Google acceptance scope](google-accounts.md#what-has-been-verified-and-what-has-not).

[google-verification]: https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification

## The release signature (`SHA256SUMS.txt.sig`)

Besides the operating systems' signatures, every release is signed by MailCraft itself: the job
that makes the draft signs `SHA256SUMS.txt` with an ed25519 key and puts the signature beside it
as `SHA256SUMS.txt.sig` (64 bytes in base64, one line). A copy of MailCraft that updates itself
takes a downloaded file only when that signature verifies by one of the two public keys it carries
(`RELEASE_KEYS` in `crates/net/src/update.rs`: the key in use and a spare), the file's SHA-256 is
the one the signed list gives for its name, and its version is newer than the running one. Until
the program carries real keys, it downloads nothing.

Such a file is installed when the owner presses Restart to update or quits: on Windows by Windows
Installer (`msiexec /i <file> /passive /norestart`, from a copy of the program in the data folder
once MailCraft has gone), on macOS by attaching the disk image read-only and swapping the app (it
must pass `codesign --verify` when the running app is signed), and for an AppImage by renaming the
new file over the old. Windows Installer and `hdiutil` are given a copy of the file in a folder
made for it alone, checked against the signed list's SHA-256 as it is opened, never the download
itself. So a release's packages must keep their names
(`mailcraft-<version>-<os>-<arch>.<ext>`), the `.dmg` must hold the app at its top, and the `.msi`
must keep its `UpgradeCode` and `AllowDowngrades` (going back installs the older `.msi` over the
newer), and it must install over an existing install into that install's folder (read from the
per-machine `App Paths` value, which only an administrator can change; an `INSTALLFOLDER` on the
command line wins), so that an update never moves a copy installed in a custom folder. An organisation installs the `.msi` with `DISABLEAUTOMATICUPDATES=1` to turn updating by
itself off for every user of the computer.

**On macOS a copy doesn't install updates by itself for now** (#497): it says a new version is
out, with a link to its page, as a copy installed by a package manager does. The builds are signed
ad hoc and not notarized (the project has no Apple Team ID yet), and an app swapped in place by
the program, in a folder it may not fully control, is what macOS's checks then judge; one update
that went wrong (0.8.1) left an app that wouldn't start. The code that installs from the disk
image is still built and tested, and comes back on with one switch, `MAC_SELF_INSTALL` in
`apps/mailcraft/src/install.rs`, once releases are signed with a Developer ID and notarized and
`mac_swap` requires the project's Team ID of the new app. On every system, a copy whose folder
(the one holding the app or the AppImage) it can't write to is told of new versions and installs
nothing; the `.msi`, installed by Windows Installer, isn't affected.

- **Making the keys (once):** `cargo xtask release-key new <folder>` writes two private keys,
  `mailcraft-release-key-in-use.pkcs8.b64` and `mailcraft-release-key-spare.pkcs8.b64` (base64
  PKCS#8, readable by their owner only), and prints the two public keys. It never writes over
  keys that are there. Keep both private keys offline, in two places; the spare is never used
  until the key in use is lost or stolen.
- **The secret:** the key in use goes into the `release` environment as `MAILCRAFT_RELEASE_KEY`
  (Settings › Environments › release › Environment secrets, or
  `gh secret set MAILCRAFT_RELEASE_KEY --env release < mailcraft-release-key-in-use.pkcs8.b64`),
  and nowhere else. The public keys go into `RELEASE_KEYS`; they are not secret.
- **Signing:** `packaging/sign-sums.sh <folder>` signs `<folder>/SHA256SUMS.txt` with the key
  from the environment, using OpenSSL 3 (`openssl pkeyutl -sign -rawin`, the same signature
  `cargo xtask release-key sign` makes). In the workflow it is the runner's OpenSSL, checked
  against its package's file list (`dpkg --verify`) before the key is handed to it; nothing is
  compiled or downloaded in that job, and no program built from this repository runs with the
  key. Locally, without OpenSSL 3, the script falls back to `cargo xtask release-key sign`.
  The dry run makes a throwaway key with `cargo xtask release-key new` and checks that the
  script's signature is byte for byte the one `cargo xtask release-key sign` makes with it (that
  job holds no secret, so it may build). The key is never printed or written to a file; the step names the public key
  it signed with. Without the secret (a fork, a dry run) it says "unsigned" and the run goes on:
  such a release has no `.sig`, and no copy of MailCraft installs it by itself.
- **Checking by hand:** the signature is a plain ed25519 signature over the bytes of
  `SHA256SUMS.txt`; any ed25519 tool verifies it with the public key from `RELEASE_KEYS`.
- **A lost or stolen key:** there is no way to take a key back from copies already out. Every
  copy shipped trusts both keys in its `RELEASE_KEYS` for good, and asks nobody whether one of
  them has been withdrawn, so whoever holds a leaked key can sign a release those copies will
  install, for as long as they run. When the key in use leaks (or may have):
  1. Take `MAILCRAFT_RELEASE_KEY` out of the `release` environment at once, and put the spare in
     its place; the leaked key never signs again.
  2. Make a new spare (`cargo xtask release-key new <another folder>`; keep its private half
     offline as before), and set `RELEASE_KEYS` to the old spare and the new one, dropping the
     leaked key.
  3. Ship that as a release straight away, signed with the old spare, said loudly in its notes:
     which key leaked (its public key) and from when.
  4. Tell owners, on the release page, the website and wherever else they listen, to update by
     hand from the release page rather than wait for the copy to do it, and to check what they
     download: its SHA-256 against `SHA256SUMS.txt`, the signature against the new public keys,
     and the build provenance (`gh attestation verify`, below). A copy that has installed this
     release no longer trusts the leaked key.

  Copies that never install that release, by hand or by themselves, go on trusting the leaked
  key; nothing can be done about them from here. When the spare leaks, the same steps, keeping
  the key in use and replacing the spare. When both leak, the release that drops them can't be
  signed by a key the copies out there trust: owners can only be told to install it by hand.

Every file of a release also gets a build provenance attestation (`actions/attest-build-provenance`):
a signed statement, kept by GitHub outside the release, of the workflow run and commit that made
it. Check a download with `gh attestation verify <file> -R UCSLabs/mailcraft`.

What the build fetches is pinned: every action by full commit SHA (Dependabot moves them, a week
after their release), the shared workflows of `storytold/craft-common-actions` by full commit SHA
(moved by hand), and every tool downloaded by URL by exact version and
sha256, checked before it is used: nfpm (`package.yml`), appimagetool and the AppImage runtime
(`packaging/linux/package.sh`), the Artifact Signing client (`packaging/windows/sign.ps1`),
rustup-init on FreeBSD and wasm-opt (`package.yml`). WiX 5.0.2 and its two extensions are NuGet
packages: `package.yml` downloads each by exact version and checks its sha256 before installing
the tool from the checked file (the extensions are fetched by `wix extension add`, after their
packages' hashes have been checked). trunk and wasm-bindgen come pinned through
`taiki-e/install-action`, and trunk runs offline so it downloads nothing itself; the
wasm-bindgen version in `package.yml` follows the one in `Cargo.lock`. To move a tool, change
its version and its sha256 together, taken from the file itself, in `package.yml` and
`reproducible.yml` (the browser build's tools) both.

Test build (dry run): `gh workflow run release.yml --ref main` (kind `dry-run`, the default)
builds everything on `main`, unsigned, and keeps the files as workflow artifacts for three days
(FreeBSD only when asked for, `-f freebsd=true`: it is slow), and their `SHA256SUMS.txt` as
`dry-run-sums` (the signing step says "unsigned"). Any maintainer may start one. It goes through
the same jobs as a release run (build, then package, then check), checks every file against the
digest of the job that made it, checks that OpenSSL and xtask sign alike with a throwaway key, and
rehearses the GPG signing with another (`packaging/ci/rehearse-gpg.sh`). A test build names no environment, is given no secrets and publishes nothing; the Android
emulator run happens on test builds, not on release runs.


Each release also carries `mailcraft-<version>.intoto.jsonl`: the build provenance GitHub attests
(which workflow run, at which commit, made each file), as a file, so it can be checked without
GitHub's command line (`gh attestation verify <file> -R UCSLabs/mailcraft` does the same
online).
## The GPG key

Linux package managers check GPG signatures, not the ed25519 one above. `packaging/sign-gpg.sh`
signs each .deb inside itself (`_gpgorigin`, as `debsigs` does) and `SHA256SUMS.txt` beside itself
(`SHA256SUMS.txt.asc`), and checks every signature with the public key alone before it is published.
Until there is a key it says so and the release goes on without. The dry run rehearses it on copies of
its own files with a throwaway key (`packaging/ci/rehearse-gpg.sh <folder>`, which runs on any computer
with `gpg` and `ar`): each signature must verify, and one by another key must not.

- **Making the key (once, by the owner, offline):** an ed25519 signing key of the project's own, with
  no passphrase and an expiry date: `gpg --quick-generate-key "MailCraft releases" ed25519 sign 2y`.
- **Why ed25519, which a quantum computer would break:** what checks these signatures can check nothing
  stronger yet. RFC 9980 gives OpenPGP post-quantum signatures (ML-DSA, SLH-DSA), but GnuPG, up to
  2.5.25 (December 2026), neither makes nor checks them, and `gpg` is what people check
  `SHA256SUMS.txt.asc` with and what `debsig-verify` runs by default. A signature is of no use to
  somebody who records it today: the risk is a forged one later, which the key's two years bound.
  Look again each time the key is renewed, and when a stable GnuPG checks RFC 9980 signatures: then
  the new key is one of those (ML-DSA-87 with Ed448, or SLH-DSA-SHAKE-256s, as mailbox keys have).
- **The public key** goes into the repository as `packaging/release-gpg.asc`
  (`gpg --armor --export <fingerprint>`), and its fingerprint on the website.
- **The secret** goes into the `release` environment as `MAILCRAFT_GPG_KEY`
  (`gpg --armor --export-secret-keys <fingerprint>`), and nowhere else. The script holds it in a folder
  of its own, removed when it ends.
- **Checking by hand:** `gpg --import packaging/release-gpg.asc`, then
  `gpg --verify SHA256SUMS.txt.asc SHA256SUMS.txt`.

## The Android release

**On again from 0.17.0:** `release.yml`'s `android` and `android-e2e` jobs run only when the
repository variable `ANDROID_RELEASE` is `true` (it was off from 0.14.0 to 0.16.0, so those
releases have no APK). It is set, with the secrets below, before 0.17.0 is tagged. Google Play
takes a new app's first build only by hand: 0.17.0's signed AAB (version code 170099) was
uploaded in Play Console, so the release run's upload of the same version code is refused, which
is a warning, not a failed release. From the next release the AAB goes up as below. Before a
release with Android is published, check that the draft has the signed APK and that its notes
say no more about Google Play than is true that day.

The same release run builds the Android app (`.github/workflows/android.yml`, called from
`release.yml` beside `package.yml`). It has the desktop's shape:

1. **Build, no secrets.** cargo-ndk builds the Rust library, Gradle makes the unsigned release APK
   and AAB (`versionName` is the release's version; `versionCode` comes from `cargo xtask version-code`:
   `major*1000000 + minor*10000 + patch*100 + N`, N being a release candidate's number, 1 to 98,
   and 99 for the release, so `1.2.3-rc.1` < `1.2.3-rc.2` < `1.2.3` each have their own code and
   Play takes them in turn; minor and patch stay under 100, major under 2100, and a version
   without a code, another kind of prerelease among them, stops the build), and the files are
   handed on by digest. The release build passes `-Pmailcraft.release=true`, so the screenshot-test
   plugin (Paparazzi, tests only) is neither resolved nor applied. Gradle resolves its plugins in
   a `help` run first, retried up to three times, and runs with `--info`: a failure prints the
   log's tail and keeps the whole log as the artifact `gradle-info-log` for a day.
2. **Sign, in the `release` environment, on a release run only.** The job runs the release gate
   first, checks the
   digest, decodes the upload keystore into the runner's temp folder, signs the APK (`zipalign`
   with 16 KB alignment, `apksigner`) and the AAB (`jarsigner`) with the Android SDK's own tools,
   verifies both and deletes the keystore (also when a step fails). Passwords are read from the
   environment by the tools and are never on a command line or in a log. No Gradle, cargo or built
   program runs in this job, so the signing configuration is not in the Gradle build at all
   (`cargo xtask workflows` checks the shape).
3. **Release.** The signed APK is `mailcraft-<version>-android.apk` in the GitHub release, in
   `SHA256SUMS.txt` and the provenance like every other file. `release.yml`'s `publish` takes it
   only when the Android run succeeded: an Android failure never blocks the desktop release.
4. **Google Play.** The signed AAB goes to the **internal** testing track as a draft with our own
   uploader, `cargo xtask play-upload` (`xtask/src/play_upload.rs`); no third party's action
   holds the Play key. A job without secrets builds it and hands it on by digest; the `play` job,
   in the `release` environment with `PLAY_SERVICE_ACCOUNT_JSON` as its only secret, checks the
   digests of the uploader and of the signed AAB and runs it. It makes Google's five requests
   (Android Publisher API v3) with the runner's `curl`, HTTPS only: an access token for the
   service account (a JWT signed RS256 with its key, scope `androidpublisher`, from
   `oauth2.googleapis.com/token`), `edits.insert`, `edits.bundles.upload`, `edits.tracks.update`
   (`internal`, status `draft`, the version code Play read from the bundle, the notes in
   `packaging/play-notes.txt`, which are built into the uploader) and `edits.commit`.
   The service account's JSON is read from the environment only, and it, its key and the access
   token are never on a command line, in a file or in a log: curl reads each request from its
   standard input, and an error names the step and the HTTP status alone. The release is promoted
   by hand in Play Console. A failed upload is a warning, not a failed release: the `play` job may
   fail without failing the Android run. The Gradle Play Publisher plugin isn't used: it would add
   a build dependency (and a hash entry in `gradle/verification-metadata.xml`) to the app's own
   tree for something only the release job does.

**Secrets the owner adds** (in the `release` environment, none anywhere else):

| Secret | What |
|---|---|
| `ANDROID_UPLOAD_KEYSTORE_BASE64` | the upload keystore, `base64 -w0 upload.keystore` |
| `ANDROID_UPLOAD_KEYSTORE_PASSWORD` | its password |
| `ANDROID_UPLOAD_KEY_ALIAS` | the key's alias |
| `ANDROID_UPLOAD_KEY_PASSWORD` | the key's password (optional: the store's is used when it is absent) |
| `PLAY_SERVICE_ACCOUNT_JSON` | the Play service account's JSON (needs release rights on the app) |

The upload key is not the app signing key: Play keeps the app signing key and re-signs what is
uploaded. Without the first three secrets the Android files stay **unsigned**, a notice says so,
and they are kept as the workflow artifact `android-unsigned` (on a release run, until the draft
is made; nothing goes to the release or to Play). Without `PLAY_SERVICE_ACCOUNT_JSON` the signed AAB is kept as `android-signed-aab` and
not uploaded (for a day, on a release run). A test build builds unsigned and holds no secret.

**Release-note lines for a phone app** are fragments named with a platform marker:
`packaging/release-notes.d/new/<issue>.android.md` (or `.ios.md`, `fixes/` too). Joining puts
`**Android:**` (or `**iOS:**`) after each line's dash; a fragment without a marker is the
desktop's (or everyone's) and is joined as written. An unknown marker fails `cargo xtask ci`.

## ArtCraft Launcher

The launcher installs a Craft app from its GitHub releases, finding the right file by name
(`<app>-<version>-<os>-<arch>.<ext>`) and checking it against `SHA256SUMS.txt`. What it needs of
MailCraft, and where each part stands:

| Needs | State |
|---|---|
| One release per version with Craft file names and `SHA256SUMS.txt` | The workflow above produces it; twenty-five have been published, v0.1.0 to v0.16.0 |
| An icon in the Craft style: an engraved animal in black ink and cream on one flat app colour, in the rounded tile (`rx` 112 of 512, the figure clipped 6 units in) | MailCraft's icon is its own instead (an envelope that is also a calendar page, on a blue tile): `cargo xtask icon` builds every size from `assets/app-icon/source/mailcraft.svg`. The launcher takes its 128 px PNG as it is |
| A row in the launcher's catalog (`crates/core/src/catalog.rs` in `storytold/craft-launcher`): id, name, tagline, what it is like, colours, `owner/repo`; for an app outside the organisation also its own reverse-DNS id and publisher (the "community apps" group) | A pull request on that repository, after the first release; the 128 px icon goes with it |

## What the installers do

- **Windows (`.msi`, WiX 5):** per-machine install into Program Files, a Start Menu shortcut, an
  App Paths entry, and the registrations that let the owner choose MailCraft in Settings › Default
  apps for `mailto:` links and `.eml`, `.ics` and `.vcf` files ("Open with" for `.mbox`). It never
  takes a type over from another program; only MailCraft's own `.mailcraft` opens with it by
  default. `mailcraft.exe` is a Windows program with no console window; `mailcraft-cli.exe` is the
  console program. The portable `.zip` holds the same two files and registers nothing.
- **Linux (`.deb`, `.rpm`, `.AppImage`, `.tar.gz`):** `/usr/bin/mailcraft` and `mailcraft-cli`, a
  desktop entry that offers MailCraft for `mailto:` links, messages, calendar files and contact
  cards, AppStream metadata and the icons. The binaries need glibc 2.35 or later.
- **macOS (the app in a disk image):** `Info.plist` declares messages, calendar files and contact
  cards, each as an alternative (`LSHandlerRank` Alternate), so MailCraft is offered in Open With
  and never takes a type over. There is no `mailto:` declaration yet: a link would arrive as an
  Apple event the app can't receive (#505).
- **One window per mailbox:** started a second time (the shortcut again, a link, a file from the
  file manager), MailCraft hands what it was started with to the window already open, which comes
  to the front, and exits (`apps/mailcraft/src/single_instance.rs`), so two windows never save
  over each other. No installer makes MailCraft the default for anything but its own
  `.mailcraft`: the owner chooses it in the system's settings.
- **Product identity:** the MSI's UpgradeCode and component GUIDs are MailCraft's own. Never copy
  them from or into a sibling Craft app (Windows would treat the two as one product).

## Building the packages on your own machine

Windows (needs the MSVC Rust toolchain, the Windows SDK and the .NET SDK):

```
dotnet tool install --global wix --version 5.0.2
wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2
pwsh packaging/windows/package.ps1 -Arch x64
```

Linux (build on Ubuntu 22.04 so the result runs on newer systems; these are the packages the
release workflow installs):

```
sudo apt-get install -y build-essential pkg-config libxkbcommon-dev libwayland-dev libx11-dev \
  libxrandr-dev libxi-dev libgl1-mesa-dev desktop-file-utils appstream zsync
# nfpm 2.47.0 from https://github.com/goreleaser/nfpm/releases, then:
packaging/linux/package.sh
```

Both write to `dist/release/`. Also: `packaging/macos/package.sh --arch universal`,
`packaging/linux/flatpak-bundle.sh` (after `package.sh`) and `packaging/web/package.sh`.

## The Rust toolchain

Every workflow that builds MailCraft (CI, the packages, the release, FreeBSD) uses one pinned Rust
version, **1.98.1**, not whatever `stable` is that day, so a release built again from its tag uses
the same compiler, with `Cargo.lock` pinning the crates and the actions pinned by commit. Fuzzing
alone uses nightly, as cargo-fuzz needs, and a dated one (`NIGHTLY` at the top of
`.github/workflows/fuzz.yml`), so its build cache's key changes only when the date does. A
maintainer moves it by hand, when moving the pinned Rust (or sooner, when `fuzz/`'s lock needs a
newer compiler): set it to a recent date whose `channel-rust-nightly.toml` lists
`x86_64-unknown-linux-gnu`, and run the Fuzz workflow on the pull request (changing `fuzz.yml`
fuzzes every target). The first weekly run after the merge writes the cache for the new date.
Moving to a newer Rust is a change of its own: replace the
version in `.github/workflows/ci.yml`, `package.yml`, `reproducible.yml` and `release.yml` together, and run
`cargo xtask ci` with it first. There is no `rust-toolchain.toml`: the workflows say the version,
and a contributor's own toolchain is theirs to choose (`rust-version` in `Cargo.toml` is the floor).

Every cargo command CI and the release run uses `--locked` (`cargo xtask` passes it on to the
commands it runs, and CI starts it with `cargo run --locked --package xtask`), so the lock that is
tested and audited is the one that is built. `audit.yml` runs cargo-deny every day, on the
workspace and on `fuzz/`'s own lock, and Dependabot alerts report known
vulnerabilities in crates. Crate updates are made by hand.

## Reproducible builds

The same source builds to the same bytes. The Reproducible build workflow
(`.github/workflows/reproducible.yml`, weekly and on demand) builds the Linux app and CLI twice,
from two checkouts in different folders, and fails when they differ. What makes it hold: one Rust
version for every build, `Cargo.lock` with `--locked`, actions pinned by commit, and the folders
a build runs in mapped to fixed names (`--remap-path-prefix`). To check a release yourself, build
its tag the same way and compare the SHA-256 with `SHA256SUMS.txt`. The packages around the
programs (the `.msi`, `.dmg` and AppImage) carry signatures and timestamps of their own, so it is
the programs inside them that compare.

### The browser build

The browser build is reproducible too, and the archive says what it holds. The same workflow builds
it twice (`packaging/web/package.sh` from two checkouts) and compares the archives. What makes it
hold: the tools are pinned (trunk 0.21.14, wasm-bindgen 0.2.129 which must be the one in
`Cargo.lock`, wasm-opt from binaryen version_123 by sha256; `package.yml` and `reproducible.yml`
name the same ones), trunk runs offline, the build folder, Cargo's and rustup's are mapped to fixed
names (`packaging/web/build.sh`), and the archive is made with sorted names, owner 0, time 0 and
`gzip -n` (GNU tar). The page has no inline script or style (`cargo xtask web-externalise` moves
trunk's start script into `init-<hash>.js`; the style sheet is `style.css`), so the site can send
a Content-Security-Policy. The build was loaded under the strictest one (`connect-src 'self'`,
`frame-ancestors 'none'`, in `packaging/web/README.md`); the sample `_headers` and `.htaccess` send a
looser default (`connect-src 'self' https:`, no `frame-ancestors`) so JMAP servers on other
origins and iframe embedding keep working.

`manifest.json`, made by `cargo xtask web-manifest <folder> --version <version>` (`--check`
changes nothing and fails on a file the manifest doesn't list, a listed file that is missing or
changed, or a manifest that isn't what the files give; the web job runs it), is indented JSON with
a final newline (`files` first, then `version`):

```json
{
  "files": {
    "NOTICE": "<sha256>",
    "index.html": "<sha256>",
    "mailcraft-web-<hash>_bg.wasm": "<sha256>"
  },
  "version": "0.18.0"
}
```

`files` holds every file of the folder except `manifest.json` itself, by path relative to the
folder (`/`-separated), sorted by path, each with its lowercase hex SHA-256. The draft's notes end
with `Web build manifest SHA-256:` and the SHA-256 of `manifest.json` itself. To check a release:
check out its tag, run `bash packaging/web/package.sh` on Linux with the tools above (the Rust
version of `.github/workflows/reproducible.yml`), and compare the SHA-256 of the new
`dist/release/mailcraft-web-<version>.tar.gz` with `SHA256SUMS.txt`, or only the manifest's
(`sha256sum mailcraft-web-<version>/manifest.json`) with the notes. A host that serves the files
makes `manifest.json` again if it changed or added a file (`cargo xtask web-manifest`), checks the
folder against it (`--check`), and signs it last with its own key (for example
`minisign -S -m manifest.json`, giving `manifest.json.minisig`). The signature is no listed file:
it is kept out of the folder whenever the manifest is made or checked.

## What has been checked, and what has not

Checked on 2026-10-12, on a Windows 11 machine and an Ubuntu 22.04 WSL distribution:

- `package.ps1 -Arch x64` builds `mailcraft-<version>-windows-x64.msi` and the portable zip; the
  MSI was read back (identity, files, shortcut, registrations) and unpacked; the program in it is
  a GUI program and the CLI answers `--version`.
- `package.sh` builds the AppImage (with `.zsync`), `.deb`, `.rpm` and `.tar.gz`; the `.deb` was
  installed on a bare system, the CLI ran on the sample mailbox, the window started under a
  virtual X server, answered the control channel and drew itself, and the package uninstalled.
- Found and fixed on the way: the MSI carried WordCraft's UpgradeCode and component GUID; on X11
  the window needs `libxkbcommon-x11`, which the packages did not ask for; the desktop entry
  could not receive a `mailto:` link (`%F`) and named two main categories.

Since then, on GitHub's runners with every release: the x64 MSI is installed, checked and
uninstalled, the x86_64 and aarch64 `.deb` installed, started and removed, and the `.dmg` checked;
the x86 and arm64 Windows builds, the Flatpak bundles and the FreeBSD tarball are built.

Not checked yet: the x86 and arm64 Windows installers, the Flatpak and the FreeBSD tarball
installed and run on a machine of their own; macOS on a real Mac (and it has no DMG artwork yet:
`packaging/macos/dmg/README.md`); signing. On
macOS, `mailto:` links are handed to the program (`CFBundleURLTypes`, #514), not yet tried with
a release build. On Linux a
sign-in remembered in the Secret Service across a restart is still to be seen on GNOME and KDE,
and in the Flatpak (which is granted `org.freedesktop.secrets` for it).
The Flatpak is also granted `org.kde.StatusNotifierWatcher` (and nothing wider) so Close to system tray can register its icon, which there owns no bus name of its own (#1443); to be tried on a desktop with a tray.

## Revision history

| Date | Change |
|---|---|
| 2027-01-02 | patch: the status line names v0.20.0 |
| 2026-12-28 | patch: #3337: the `.msi` installs over an existing install into that install's folder (read from the per-machine `App Paths` value), an explicit `INSTALLFOLDER` wins; what is not yet covered (per-user, #2492) |
| 2026-12-28 | The Flatpak may talk to the StatusNotifier watcher (and nothing wider) so the tray icon can register (#1443) |
| 2026-12-26 | #2688: CI's run on a push to `main` leaves out the suite when the merge queue passed the same commit, but to make a missing build cache; what a release run asks for is unchanged |
| 2026-12-23 | Dependabot opens one grouped pull request for actions and none for crates: its alerts cover crates, not actions pinned by SHA |
| 2026-12-23 | patch: the status line names v0.19.0; an API edit of the draft names its tag, or GitHub replaces it |
| 2026-12-22 | B11: The GPG key: signing the .deb files and `SHA256SUMS.txt` |
| 2026-12-22 | The published files are checked by the Release artifact checks workflow; the wording on CASA no longer says every requirement is met; which files are signed |
| 2026-12-22 | The GPG key: why it is ed25519, and when to look again |
| 2026-12-22 | The dry run rehearses the GPG signing with a throwaway key |
| 2026-12-19 | #984: Google desktop OAuth release readiness done for MailCraft's registration; repeat for re-verification and yearly CASA revalidation |
| 2026-12-19 | patch: macOS declares `mailto:` (`CFBundleURLTypes`) and hands such a link to the program (#514) |
| 2026-12-15 | minor: before every release a maintainer reads the CASA requirements against the release commit; Google readiness meets them whether or not Google asks for an assessment |
| 2026-12-14 | patch: the status line names v0.18.0 and the Windows signature |
| 2026-12-13 | #1525: the browser build, its manifest.json of file hashes and its archive are built twice and compared; the manifest's SHA-256 goes in the release notes; the page has no inline script or style, and the sample headers carry a Content-Security-Policy |
| 2026-12-10 | #2606: the release gate runs under the macOS runner's Bash 3.2 (`cargo xtask workflows` checks the scripts it runs); notes edited in the earlier draft while a run uploads are kept: that draft stays and the run fails, to be re-run |
| 2026-12-10 | #2606: a release run never deletes an earlier draft: its new draft carries the earlier notes and is named apart, and the summary asks the maintainer to compare, delete the earlier one by hand and rename the new one (replaces keeping the earlier draft only when its notes were edited during the run) |
| 2026-12-09 | #2606: a release starts by hand on `main` (`kind=release`, the allow-list in `packaging/ci/release-gate.sh`, compared without regard to case, and an optional `sha`), not by a pushed tag; each signing job waits for a required reviewer of the `release` environment, which accepts `main` only; only CI's own `ci-ok` on the commit counts; the draft has no tag until an admin publishes it, each run makes a new draft by id and keeps the earlier draft's notes, its notes are built from the fragments, the run's artifacts are deleted once the draft holds the files (kept when Android failed); the repository settings and the order to change them; the notes and document rows go into the repository in a pull request after Publish |
| 2026-12-09 | The Android release build leaves out the screenshot-test plugin, resolves Gradle plugins with up to three tries and keeps a `--info` log of a failed build |
| 2026-12-09 | The Android release is on again from 0.17.0; the first Play build goes up by hand |
| 2026-12-08 | Twenty-five releases published, v0.1.0 to v0.16.0, in the status line and the checklist |
| 2026-12-07 | Fuzzing uses a dated nightly (`NIGHTLY` in `fuzz.yml`); who moves it, how, and when its build cache follows |
| 2026-11-29 | Twenty-four releases published, v0.1.0 to v0.15.0, in the status line and the checklist |
| 2026-11-22 | Twenty-three releases published, v0.1.0 to v0.14.0, in the status line and the checklist |
| 2026-11-20 | The Android jobs in `release.yml` are kept off by the repository variable `ANDROID_RELEASE` instead of `if: false`, which actionlint refuses |
| 2026-11-19 | Android left out of releases for now: `release.yml`'s `android` and `android-e2e` jobs are off |
| 2026-11-16 | MB4.2: the Android release (signed APK in the release, signed AAB to Play's internal track with our own uploader, `cargo xtask play-upload`, which `cargo xtask workflows` lets run beside the Play key alone), its secrets, each version and release candidate its own rising Android version code (`cargo xtask version-code`), and platform markers on release-note fragments |
| 2026-11-16 | Tagging a merge commit on its pull request's `ci-ok` holds for a pull request that ran the whole suite (the release's always does); otherwise wait for CI on `main` |
| 2026-11-15 | Releases published: twenty-two, v0.1.0 to v0.13.0 |
| 2026-11-07 | AU3-04: release programs are built in jobs without signing material and handed on by digest; the jobs that sign never run cargo or a built program, the programs are run in check jobs without secrets, the checksums are signed with OpenSSL, and `cargo xtask workflows` checks the shape |
| 2026-11-06 | Pull requests leave status lines alone; the release pull request sets each one from the rows it joins in |
| 2026-11-04 | The rows of the documents' revision histories and of the progress log are fragments, `docs/log.d/<document>/{revisions,progress}/<name>.md`, joined into their tables by `cargo xtask docs-log --write` in the release's pull request, beside the release notes' |
| 2026-11-04 | #232: require a matching release registration pair, retain only a public client-ID option, and check primary-address and alias behavior |
| 2026-11-03 | #232: reconcile Google desktop setup, explicit conversion, credential boundaries and verified acceptance scope with current main; retain public release requirements |
| 2026-11-02 | The merge commit of an up-to-date pull request is tagged at once, on its pull request's `ci-ok`, without waiting for CI on `main` |
| 2026-11-01 | The dead link to the shared release playbook is gone: this file is the recipe |
| 2026-10-31 | The launcher's icon row: MailCraft's own icon, rendered from `assets/app-icon/source/mailcraft.svg` |
| 2026-10-26 | #497: macOS copies don't install updates by themselves until the builds are signed with a Developer ID and notarized (`MAC_SELF_INSTALL`); a copy that can't write to its own folder is told of new versions only |
| 2026-10-26 | #505: the macOS bundle's file types, one per kind and never the default; the hand-over brings the window to the front |
| 2026-10-26 | #464: Fixes and What's new lines are fragments, `packaging/release-notes.d/{fixes,new}/<issue>.md`, joined into the notes by `cargo xtask release-notes --write` before tagging, so pull requests don't conflict over the notes; `cargo xtask ci` checks they join |
| 2026-10-24 | Release notes open with **MailCraft <version> in short**, a headline list, before What's new and Fixes; the announcement in #11 uses it |
| 2026-10-23 | A tag builds and signs only from `main` with a passing `ci-ok`; compile and sign in separate steps; WiX checked by hash; no build cache in release builds; `--locked` everywhere; a daily cargo-deny run and Dependabot for crates |
| 2026-10-21 | Step 6: each release announced to the testers in #11, and new sign-ups added to its table |
| 2026-10-21 | Release notes: a Fixes section, each fix's issue linked in full for the website's changelog; checked against what merged since the last tag |
| 2026-10-20 | Build provenance attached to each release as `mailcraft-<version>.intoto.jsonl` |
| 2026-10-20 | Reproducible builds: the Linux app and CLI built twice in different folders and compared, weekly |
| 2026-10-20 | One pinned Rust version, 1.98.1, for CI, the packages and the release |
| 2026-10-19 | v0.5.0, the first release signed with MailCraft's own release key |
| 2026-10-19 | A leaked release key: copies already out trust both keys for good; moving to the spare, a release that drops the leaked key, owners told to update by hand and check what they download |
| 2026-10-18 | How a copy that updates itself installs a release (Windows Installer, the disk image, the AppImage), what the packages must keep for it, and `DISABLEAUTOMATICUPDATES=1` |
| 2026-10-18 | MailCraft's own release signature: `SHA256SUMS.txt.sig` made in the `release` environment with `MAILCRAFT_RELEASE_KEY`, `cargo xtask release-key new` and `sign`, `packaging/sign-sums.sh`; the dry run's checksums |
| 2026-10-16 | Status as it is: v0.1.0 to v0.4.1 published by `release.yml` and `package.yml`, unsigned; riscv64 and the Flathub manifest out of the table (neither is built); what the runners check on every release |
| 2026-10-16 | Signing secrets in the protected `release` environment, used only for a pushed version tag; dry runs unsigned with no secrets; the workflow makes a draft that a maintainer publishes |
| 2026-10-16 | Pinned build tools (version and sha256) and build provenance for every release file |
| 2026-10-15 | Linux packages: the Secret Service for remembered sign-ins (the Flatpak may talk to `org.freedesktop.secrets`; the .deb and .rpm suggest a keyring); what is still to be checked |
| 2026-10-12 | First local builds of the Windows and Linux packages; installer identity, file types and `mailto:`, one window per mailbox, X11 dependency; what is and is not checked |
| 2026-10-12 | A release workflow of MailCraft's own (tag-triggered, standard runners), FreeBSD script, release notes; what ArtCraft Launcher needs |
| 2026-10-11 | First version |

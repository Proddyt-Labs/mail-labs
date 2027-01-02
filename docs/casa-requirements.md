# CASA and DASA: the security baseline

> **Last reviewed:** 2026-12-22 · **Last updated:** 2027-01-02 · **Change:** minor · **Spec:** App Defense Alliance ASA-WG v2.2.0 (CASA, on OWASP ASVS 4.0.3, and DASA)

This is MailCraft's security baseline: the 48 requirements of the App Defense Alliance's **Cloud
Application Security Assessment (CASA)** and the 41 of its **Desktop Application Security
Assessment (DASA)**, with where MailCraft stands on each and the evidence. Meeting every one that
applies is an **absolute minimum**, not a target. MailCraft's own rules build on it:
[`AGENTS.md`](../AGENTS.md), [`mail-privacy-rules.md`](mail-privacy-rules.md) and
[`threat-model.md`](threat-model.md). Where one of those is stricter, the stricter rule applies.

**MailCraft doesn't meet this minimum yet.** The table below counts what is open. A PASS here is
our own finding from the evidence named. It is not a certificate.

| Standard | PASS | FAIL | UNKNOWN | N/A | Total |
|---|---|---|---|---|---|
| CASA | 8 | 2 | 27 | 11 | 48 |
| DASA | 21 | 11 | 8 | 1 | 41 |

**Every change is checked against this list** by whoever makes it
([Before you raise a pull request](#before-you-raise-a-pull-request)), and so is every security
review. A change that makes a row untrue does not merge. A row that doesn't hold in the code is a
security bug: report it as [`SECURITY.md`](../SECURITY.md) says.

## Source

| | |
|---|---|
| Repository | <https://github.com/appdefensealliance/ASA-WG> |
| Pinned at | tag `v2.2.0`, commit `63be51be0977512225c0bedf69c5dd69b98eab90` |
| CASA | `CASA/CASA Specification.md` and `CASA/CASA Test Guide.md`: 48 requirements. At this tag the files still say version 2.1.1 (2026-06-03) |
| DASA | `DASA/DASA Specification.md` and `DASA/DASA Test Guide.md`: 41 requirements, version 2.2.0 (2026-06-11) |

Always write an ID with its prefix, `CASA-1.1.1` or `DASA-1.1.1`: the numbers overlap and mean
different things. The test guide at the pinned commit decides what passes. Moving the pin is a
change of its own, with every row checked again.

## Scope

**Components.** Each row names the ones it is about.

| Name | What it is | Standard |
|---|---|---|
| **WEB** | The browser build (`apps/mailcraft-web`): static files, WebAssembly drawn to a canvas, mail over JMAP. Planned, not deployed yet (2026-12-22) | CASA |
| **RELAY** | The problem-report relay, `https://mailcraft.work/api/report`, on Microsoft Azure. Ours, but its source is in another repository, so what it does on its side is UNKNOWN here | CASA |
| **HOST** | The website `mailcraft.work`, its DNS, the GitHub organisation, the `release` environment and the signing and sign-in registrations | CASA |
| **APP** | The desktop app (`apps/mailcraft`) and the command line (`apps/mailcraft-cli`) | DASA |
| **INST** | Installers and packages: MSI, portable zip, dmg, deb, rpm, AppImage, Flatpak bundle, tar.gz (`packaging/`) | DASA |
| **UPD** | The updater (`updater.rs`, `self_update.rs`, `crates/net/src/update*.rs`) | DASA |
| **PORT** | The control port (`apps/mailcraft/src/control_server.rs`), the single-instance hand-over (`single_instance.rs`) and the MCP server (`crates/mcp`) | **Both**: a local IPC endpoint of the desktop app (DASA 1.7), and an API that signs callers in, decides what each may do and gives out mail (CASA 1 to 3) |
| **AUTH** | Sign-in and the clients of the providers' services (`crates/net`, `crates/jmap`, `crates/ews`, `crates/dav`, `crates/zimbra`) | **Both**: part of the desktop client (DASA 1.1, 1.3), and the use of others' sign-in and user-data APIs, which CASA's scoping guidance covers |

- **Systems shipped:** Windows x64, x86 and arm64; macOS universal; Linux x86_64 and aarch64. All
  three DASA annexes apply. FreeBSD is built too, but DASA has no annex for it. The Android and
  iOS apps belong to the Alliance's mobile standard (MASA) and are not assessed here.
- **Ways in:** messages and server answers, files that are opened or imported, `mailto:` links,
  drag and drop, the clipboard, the command line, the control port, the hand-over between two
  starts, MCP over stdio, the sign-in loopback, D-Bus and the gpg agent, update files, the relay's
  answer.
- **Sensitive data:** mail, contacts, calendars and tasks; passwords, access and refresh tokens;
  private keys and their passphrases; the control-port key; release signing keys; reports people
  send, and their IP addresses at the relay.
- **Trust boundaries:** the owner and other users of the computer; the owner and an agent; MailCraft
  and every message, file and server; the browser page and the servers it calls; **the desktop app
  and the relay**; a pull request and the release jobs that sign.
- **The desktop app is untrusted from the relay's side.** A check in the app (such as the size
  check in `crates/net/src/report.rs`) never counts towards a CASA requirement on the relay.
- **No embedded web view.** MailCraft uses no Electron, CEF, Tauri or system web view, so there are
  no `LOCAL-WEB-*` controls. Adding one brings them in: renderer isolation, no direct native access
  from web content, a restrictive CSP, limits on navigation and new windows, checked and
  allowlisted native commands, and protection from XSS.

If MailCraft ever runs a server that holds or passes on anyone's mail, every CASA requirement
applies to that server in full, before it ships.

**Google.** Gmail's `https://mail.google.com/` scope is restricted. Google's
[restricted-scope verification](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification)
can require a CASA assessment by an ADA-authorised lab, at Assurance Level 1 (the developer's
evidence, reviewed by the lab) or 2 (the lab tests the app itself). Google, not the developer,
chooses the level. The ADA asks for revalidation every year. This document is where the evidence
starts ([`releasing.md`](releasing.md#google-desktop-oauth-release-readiness)).

**Assessment.** MailCraft passed its CASA assessment at **Assurance Level 1 (AL1)** in December
2026, and Google then verified its access to Gmail. Revalidation is due by December 2027. The
lab's report is not in this repository, so no row here rests on it. If it holds evidence for an
UNKNOWN row (a scan, an SSL Labs report), record it there. There has been no DASA assessment.

## Before you raise a pull request

**Whoever raises a pull request is responsible for it not eroding this floor**: a contributor, a
maintainer, or an agent working for either. That holds for every change, not only ones labelled
"security": a feature, a refactor, a dependency bump, a build or CI change and a documentation
change can each weaken a control. Review is a second line of defence, not the first.

1. **Go through the [security baseline gate](../AGENTS.md#security-baseline-gate)** on the whole
   diff, and use [the table below](#how-a-security-review-uses-this-list) to find the rows.
2. **Check that nothing erodes.** The change does not:
   - turn a PASS into FAIL or UNKNOWN, make a FAIL worse, or turn anything into N/A without a
     reason that holds;
   - remove, weaken or skip the code or test a row names as its evidence;
   - widen an N/A reason, or bring in a surface that makes it untrue (a new server, a new port, a
     new platform, a new way in for commands or mail);
   - add a switch, build feature or environment variable that turns a control off or loosens it;
   - loosen one of [MailCraft's own minimums](#beyond-casa-mailcrafts-own-minimums).

   If the work can't be done without one of these, stop and ask the owner before raising it.
3. **Update the rows** whose evidence or wording the change alters, in the same pull request.
4. **Highlight what was already wrong.** A problem that was there before the change doesn't block
   it. Correct its row, and record it under [Found, not caused](#found-not-caused) and
   [Gaps](#gaps); if it can be exploited, only once the fix is published ([below](#found-not-caused)).
   Code the change exposes or relies on in a new way counts as the change's own, and
   so does anything you can't show was there before.
5. **Put the gate's report in the pull request.** The pull-request template asks for it.

`cargo xtask baseline` (part of `cargo xtask ci`) checks that all 89 IDs are here once, each with a
valid status, that the counts add up, and that the files and tests named as evidence exist (write
`file`: `name` for a name that more than one file has). It warns of an exception whose date has
passed. With `--base <rev>` it also refuses a status that got worse since the branch left `<rev>`, unless the change records an
exception or says that the problem was found, not caused; it then shows a warning. A change to N/A
always needs an exception, and a FAIL that becomes UNKNOWN is a warning. It can't
judge whether the evidence is right: that is yours and the reviewer's to do.

## How a security review uses this list

1. **Find the requirements the change touches.** Use this table as a guide. When in doubt, include
   the requirement.

   | The change touches | CASA | DASA |
   |---|---|---|
   | Sign-in, OAuth, passwords, tokens, the credential store | 1.1–1.3, 2.1–2.4, 3.2, 6.5, 6.7 | 1.2, 1.3 |
   | The control port, the MCP server, the hand-over, anything else that takes commands | 1.2, 2.1, 3.1, 6.3, 6.5 | 1.4, 1.7, 1.8, 2.3 |
   | Connections, TLS, certificates, S/MIME, OpenPGP, any cryptography | 4.1 | 1.1 |
   | Anything read from outside: messages, HTML, links, pictures, attachments, server answers, files | 5.1, 5.2 | 1.4 |
   | Dependencies, `Cargo.lock`, `deny.toml`, the toolchain | 6.1 | 1.5, 2.1, 3.1, 4.1 |
   | Logs, error text, diagnostics, `Debug` output | 6.5 | 1.2.1, 1.8 |
   | Build features, environment variables, command-line switches | 6.2 | 1.8.2, 1.1.2 |
   | Files and folders MailCraft writes | 6.6 | 1.2, 1.9 |
   | Windows, titles, notifications, secret fields | | 1.10 |
   | The browser build's storage, cookies, page headers | 2.3, 5.1.7, 6.3, 6.6 | |
   | Packaging, signing, updates, release workflows | 6.7 | 1.5.2, 1.6, 2.1, 2.2, 3.1–3.3, 4.1, 4.2 |
   | The report client or the relay's API | 3.1, 4.1, 5.1, 6.3, 6.5 | 1.1, 1.4 |
   | Domains, DNS, the website, release hosting, the GitHub organisation | 3.3, 6.4 | 4.2 |

2. **Check each touched requirement** on the client and on the server separately, against the
   pinned test guide. Confirm the evidence is still there and still shows what the row says.
3. **A failure the change introduces or makes worse blocks it, whatever its CWE or severity.** One
   that was there before is highlighted and doesn't.
4. **A newly found gap** goes into [Gaps](#gaps) and into [`gaps.md`](gaps.md) (one that can be
   exploited, only once its fix is published), and is fixed in a
   change of its own, before other feature work (as [`SECURITY.md`](../SECURITY.md) asks for every security problem). A fix
   comes with a test that covers every site of its root cause ([`CONTRIBUTING.md`](../CONTRIBUTING.md)).
5. **Then go beyond the floor.** Check [MailCraft's own minimums](#beyond-casa-mailcrafts-own-minimums),
   the threat model and the mail privacy rules.

**Before every release,** a maintainer reads the whole table against the release commit. **After
it,** the Release artifact checks workflow runs on the published files. **Once a year,** and
whenever the ADA publishes a new version, the whole list is checked against it, the pin is moved
and **Last reviewed** above is updated.

## The requirements

**Status**

- **PASS:** the evidence meets the pinned test guide's criteria.
- **FAIL:** the evidence shows that it does not. The row names its entry under [Gaps](#gaps).
- **UNKNOWN:** not verified. The row says what is **missing**.
- **N/A:** the thing the requirement is about isn't here. The row gives the reason, which is
  checked again whenever a platform, component, data type or trust boundary is added.

A row has one status: the worst among its components (FAIL, then UNKNOWN, then PASS). Its
evidence says how each stands. Evidence is a file and symbol, a test (a name like
`hostile_params_never_panic`) or a run (**V1** to **V15**, under [Verification runs](#verification-runs)).
Summaries are in our own words. For a requirement whose AL1 evidence is a DAST scan, tests in this
repository are noted but don't make it a PASS while a deployed component is unscanned.

### CASA requirements

#### CASA 1 Authentication

**1.1 Implement strong password security measures**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-1.1.1 | AUTH, PORT | Signing in can't be brute-forced (ASVS 2.2.1) | PASS | MailCraft has no password of its own: no app lock, no local or server account. Mail sign-ins happen on the provider's own page or server. The one secret MailCraft checks is the control port's key: 256 random bits per start, compared in constant time; a wrong key closes the connection, and the first authorised request must come within 30 s (`apps/mailcraft/src/control_server.rs`: `random_key`, `keys_match`). **PORT:** a 256-bit random key meets the strength criterion; tests `a_wrong_key_is_refused_and_closed`, `random_keys_are_256_bits`, `the_first_request_limit_is_one_overall_deadline`. **AUTH:** delegated to the providers. **RELAY, WEB:** no sign-in (`PRIVACY.md` › What the relay sees). | `cargo test -p mailcraft --locked control_server`; read `random_key` and `keys_match` | `control_server.rs`, `crates/control-key`; any new sign-in, account or lock |
| CASA-1.1.2 | AUTH, PORT | Passwords or activation codes the system makes up are securely random and expire soon (ASVS 2.3.1) | N/A | MailCraft issues none. The control-port key it makes is random, lives only while its window runs and is removed when it closes (`crates/control-key`, `KeyFile::remove`). No component issues an initial password or an activation code. The control-port key is a per-run API key, not an initial password; it is covered by 1.1.1. | Search the diff for generated passwords, codes or invitations | Account creation, pairing, invitations |
| CASA-1.1.3 | AUTH | Stored passwords resist offline attack (ASVS 2.4.1) | N/A | MailCraft keeps no password hashes to check against. A mail password it must send to a server is held in memory, or in the operating system's credential store when the owner asks, never in MailCraft's files (`apps/mailcraft/src/secrets.rs`; [`mail-privacy-rules.md`](mail-privacy-rules.md) › Secrets). No component of ours verifies a user's password, so no password verifier is stored. How a password is kept to be *sent* to a server is a client matter: DASA-1.3.2, DASA-1.2.2. | Confirm no password check was added on a server of ours | Any server-side account; `apps/mailcraft/src/secrets.rs` |

**1.2 Disable any default accounts for public application access interfaces**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-1.2.1 | PORT, WEB, RELAY | No default credentials on an exposed interface (ASVS 2.5.4) | PASS | No built-in account or key anywhere. The control port is off unless started with `--control`, listens on `127.0.0.1` only, and its key is new at every start (`control_server.rs`: `start`). The MCP server runs over stdio (`crates/mcp`). Literal passwords appear only in tests and fake servers. Test `a_request_without_the_key_is_refused_and_closed`, `a_stale_key_file_is_replaced`. WEB and RELAY have no accounts, so no default ones (`PRIVACY.md`). | `cargo test -p mailcraft --locked control_server`; search for literal keys (V5) | `control_server.rs`, `crates/mcp`, deployment templates |

**1.3 Out of band verifiers shall be random and not reused**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-1.3.1 | AUTH | An out-of-band code expires in a reasonable time (ASVS 2.7.2) | N/A | MailCraft sends no codes by mail, text or push. The nearest thing, a sign-in's PKCE verifier and `state`, dies with the sign-in: the loopback wait ends after 5 minutes or when cancelled (`crates/net/src/oauth.rs`: `SIGN_IN_TIMEOUT`, `wait_for`). No out-of-band verifier (mailed link, texted or app code) is issued by any component. | Test `a_sign_in_nobody_finishes_times_out` covers the nearest thing | MFA, password reset, mailed links; `crates/net/src/oauth.rs` |
| CASA-1.3.2 | AUTH | An out-of-band code is used once (ASVS 2.7.3) | N/A | The verifier and `state` are made for one sign-in and the listener is dropped once a code arrives (`oauth.rs`). As CASA-1.3.1. | As CASA-1.3.1 | As CASA-1.3.1 |
| CASA-1.3.3 | AUTH, PORT | An out-of-band code is securely random (ASVS 2.7.6) | N/A | The verifier (32 bytes) and `state` (24 bytes) come from the operating system's random source through `ring` (`oauth.rs`: `random`; `oauth/google.rs`, `oauth/custom.rs`); so does the bridge's challenge (`crates/control-key/src/proof.rs`). As CASA-1.3.1. | As CASA-1.3.1 | As CASA-1.3.1; any use of a random source |
| CASA-1.3.4 | AUTH, PORT | An out-of-band code can't be brute-forced (ASVS 2.7.6) | N/A | 192 and 256 bits, compared in constant time, for one sign-in of at most 5 minutes. As CASA-1.3.1. | As CASA-1.3.1 | As CASA-1.3.1 |

#### CASA 2 Session Management

**2.1 URLs shall not expose authentication material**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-2.1.1 | AUTH, WEB, PORT | No password or session token in a URL (ASVS 3.1.1) | UNKNOWN | Tokens go in request bodies and the `Authorization` header, never a query string. The one sign-in value that comes in a URL is the authorization code on the loopback redirect, which RFC 8252 prescribes: single use, bound to the PKCE verifier, never logged (`oauth.rs`: `brought`). No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). In our code: tests `revoke_posts_only_the_token_as_a_form_and_succeeds_on_200`, `a_client_secret_goes_to_the_token_address_alone_and_never_into_an_error`. **Missing:** the scan of the deployed browser build. The relay takes no sign-in. | Authenticated DAST of the deployed browser build; `cargo test -p mailcraft-net --locked oauth` | `crates/net/src/oauth*`, `crates/jmap`, `fetch.rs`; any new URL that is built |

**2.2 Implement session invalidation on logout, user request, and password change**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-2.2.1 | AUTH, WEB | Signing out ends the session, refresh tokens included (ASVS 3.3.1) | FAIL | Removing an account deletes its password, refresh token, outgoing-server password, client secret and calendar passwords from the credential store (`crates/ui-egui/src/lib.rs`: `forget_secrets`); where a locked store doesn't show that a noted one is gone, its name is kept for a later try and the owner is told (`forget_entries`; test `removing_one_thing_says_what_may_have_stayed`). Google's tokens are revoked at Google (RFC 7009; `crates/net/src/oauth/google.rs`: `revoke_google`), and an own identity provider's when it has a revocation address (`revoke_own_sign_in`). Microsoft offers no revocation of one program's tokens, so a Microsoft refresh token is forgotten here but stays valid at Microsoft until it expires. MailCraft points the owner to Microsoft's page for removing the program's access, and for a work or school account offers to end every session at Microsoft (`crates/ui-egui/src/microsoft_removed.rs`; `crates/net/src/graph/sessions.rs`: `end_sessions`), with a permission asked for on that click alone. Still open: a personal account, for which Microsoft has no such call, an owner who declines, and an organisation whose administrator hasn't approved the permission, which Microsoft leaves to administrators alone (`oauth::admin_scope` asks for it with the rest). It was never tried against Microsoft itself. Gap G1. Tests `ending_every_sign_in_asks_for_that_alone_and_for_the_same_account`, `a_work_account_can_be_signed_out_everywhere_after_a_question`. Test for Google: `the_real_endpoint_is_google_over_tls`; own provider: `revoking_gives_the_refresh_token_back_where_the_provider_says`; what is offered for Microsoft: `the_button_opens_the_page_and_puts_the_line_away`. | `cargo test -p mailcraft-net --locked revok`; G1 | `oauth/`, `microsoft_removed.rs`, `forget_secrets`, account removal |
| CASA-2.2.2 | AUTH | After a password change, other sessions can be ended (ASVS 3.3.3) | N/A | MailCraft doesn't change passwords: that happens at the provider, whose sessions are its own. When a password changes, the stored one fails and the owner is asked again. A server change drops the stored secrets, since they are kept per server. | Confirm no password change was added | Password change; a server that holds sessions |
| CASA-2.2.3 | AUTH | A token that can't be revoked expires within 24 hours (ASVS 3.3.4) | N/A | MailCraft issues no tokens. The providers' access tokens last about an hour, are kept only in memory and are never stored. | Confirm no token is issued by a component of ours | A server that issues tokens |

**2.3 Implement and secure application session tokens**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-2.3.1 | WEB, RELAY | Session cookies are `Secure` (ASVS 3.4.1) | N/A | MailCraft sets and keeps no cookies anywhere. The browser build's requests use `credentials: "omit"` (`apps/mailcraft-web/src/fetch.rs`); the picture fetcher sends none and keeps none it is sent (`crates/net/src/pictures.rs`, with a test). No session cookie exists. V12: no `Set-Cookie` from `mailcraft.work` or from the relay's address. | `curl -sSI` on each host; search for `Set-Cookie` | `fetch.rs`, `packaging/web`, relay, hosting |
| CASA-2.3.2 | WEB, RELAY | Session cookies are `HttpOnly` (ASVS 3.4.2) | N/A | As 2.3.1. As CASA-2.3.1. | As CASA-2.3.1 | As CASA-2.3.1 |
| CASA-2.3.3 | AUTH, PORT | Session tokens rather than static API keys (ASVS 3.5.2) | PASS | OAuth tokens wherever the provider offers them (Microsoft, Google, an own identity provider, JMAP bearer tokens). A password or app password is used only for servers that offer nothing else (IMAP, SMTP, Exchange, DAV), which the spec exempts as legacy. Tests `signing_in_brings_back_the_tokens`, `refreshing_brings_new_tokens`; the port's key is new at every start (`random_key`). What the relay uses towards GitHub is a server-side secret: CASA-6.7.1. | `cargo test -p mailcraft-net --locked oauth` | Sign-in methods, `crates/proto` authentication, the control port |
| CASA-2.3.4 | AUTH | Stateless tokens can't be tampered with or replayed (ASVS 3.5.3) | N/A | MailCraft issues none; the providers sign their own. Tokens travel only over TLS, to the provider they belong to. | Confirm no token is issued or validated as a session by a component of ours | A server that issues or takes stateless tokens; `oauth.rs`: `identity` |

**2.4 Protect sensitive account modifications**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-2.4.1 | AUTH, PORT | Full sign-in or re-authentication before a sensitive change (ASVS 3.7.1) | PASS | A new sign-in method or server needs a fresh sign-in at the provider. Removing an account and removing all of MailCraft's data ask first in the window (`crates/ui-egui/src/dialogs.rs`, `data_removal.rs`). An agent's change to accounts, sending, deleting or settings needs the owner's yes in the window (`crates/engine/src/agent.rs`, class Owner); a time in the question is the one the command takes, with its clock named when that isn't this computer's own, and the yes holds only by the time zones it was asked by (`crates/engine/src/agent/clock.rs`); every param of the call is in the question, in words or as it came, and none is cut: one too long to read is refused (`crates/engine/src/agent/said.rs`); what it names is said by its name, text in it can't end its quotation or hide a character, and the yes about messages holds to what they said (`crates/engine/src/agent/named.rs`, `bind.rs`; `what_a_call_names_by_its_number_is_named`, `no_text_gets_out_of_its_quotation`, `a_draft_written_to_while_the_owner_is_asked_isnt_moved`), and so is what a command takes by itself, the first account or what is selected (`crates/ui-egui/src/agent_takes.rs`; `a_question_names_what_is_selected_only_for_a_command_that_takes_it`, `a_question_names_what_its_command_takes_by_itself`, `a_question_says_to_which_side_a_switch_goes`, `an_account_a_command_takes_by_itself_is_named`, `an_id_that_cant_be_read_is_refused_for_a_windows_command`). What a mailbox file this installation didn't write last has waiting, and its rules, reach no server and no mail until the owner has seen them and says so, by hand in the window, or by a yes to an agent's question about one message or one run of the rules: one check where every command runs (`Session::run_here` in `crates/engine/src/session.rs`, `lets_go` in `crates/engine/src/cmd/from_file.rs`, `crates/engine/src/store_own.rs`; tests `every_change_of_a_files_mail_waits_for_the_owner`, `every_change_of_a_file_waits_for_the_owner_and_then_goes`, `a_file_anything_else_wrote_is_held_also_in_the_own_mailboxs_place`, `a_mailbox_as_last_saved_is_never_held_and_an_earlier_state_of_it_waits`, `a_yes_says_what_it_saw`, `a_click_from_the_control_channel_is_no_answer`, `input_from_the_control_channel_lets_nothing_of_a_file_go`, `an_agent_allowed_to_send_still_asks_for_what_came_with_a_file`, `only_the_owner_sends_what_came_with_a_file_from_any_folder`, `a_yes_the_owner_took_back_counts_no_more`, `an_undo_that_sends_is_a_send`, `no_number_of_a_file_takes_a_message_written_here`, `a_held_message_written_again_is_held_still`, `a_held_draft_saved_by_an_agent_doesnt_go`, `an_injected_click_runs_no_rule_of_a_mailbox_file`, `no_redo_sends_a_message_that_came_with_a_file`, `switching_a_files_rules_off_and_on_turns_none_of_them_on`, `whatever_a_run_would_send_is_held_first`, `what_a_file_says_a_message_is_held_for_gets_it_past_nobody`, `that_a_message_waits_for_the_owner_outlives_the_file`, `nothing_of_a_file_goes_wherever_it_lay_and_whatever_moved_it`, `all_of_it_is_mine_sends_nothing_that_was_held_for_a_reason`, `a_yes_to_all_of_it_sends_nothing_twice`, `the_question_before_a_files_draft_goes_says_where_it_is_from`). While such a question is up, or one of the window's own (`Dialog::asks` names every dialog), or a window has a field for a secret and for three seconds after, an agent is let through to listed reads only, whatever it was allowed (`agent_gate.rs`: `READS`, `held`; tests `whatever_is_not_listed_as_a_read_is_refused`, `the_listed_reads_change_nothing`, `every_dialog_with_a_secret_holds_an_agent_and_lets_go_when_it_closes`, `a_question_of_the_windows_own_holds_an_agent_and_waits_to_be_read`, `each_question_of_the_window_holds_an_agent_until_it_is_over`, `what_loses_something_waits_and_waits_again_when_covered_or_moved`, `an_agent_brings_up_no_question_of_the_windows_own`, `discard_is_for_the_message_it_was_asked_about_alone`, `input_an_agent_sent_before_is_not_played`, `a_no_is_not_asked_again_at_once`). An agent's command brings up, by default, only dialogs that change nothing, and another only when that agent was allowed everything the dialog runs, with what a form is filled in with (`Dialog::runs`, `dialog_refused`; tests `a_form_is_judged_by_what_it_is_filled_in_with`, `an_agent_opens_no_dialog_that_does_what_it_would_be_asked_about`, `a_grant_opens_only_the_dialogs_that_do_no_more`). A message or a meeting's window an agent started or changed is mailed by the owner's keyboard only after a question, and by a click only after half a second in front since the agent's last change; an agent's input mails nothing without the owner's yes (`send_pressed`, `send_question`; tests in `agent_send_tests.rs`, and `send_routes_tests.rs` over every command that mails). Changes at the account itself (password, MFA, recovery) are made at the provider. The question's buttons take an answer only once that question has been on the screen for half a second, over everything in its window and with its buttons standing still (`agent_gate.rs`: `OnScreen`). After a no, or no answer, a question of that class isn't put up again for a time that grows with each no (`not_again`). Tests `every_command_has_a_class`, `sending_waits_for_the_owners_yes`, `a_yes_reaches_nothing_but_what_the_question_showed_for_every_command`, `a_new_events_time_is_read_as_the_time_it_starts`, `a_yes_holds_only_by_the_zones_the_question_was_asked_by`, `a_question_shows_every_param_its_sentence_doesnt_say`, `a_question_says_every_param_its_sentence_says_in_words`, `a_draft_cannot_be_moved_into_an_outbox_that_sends_it`, `a_move_approval_cannot_follow_a_changed_destination_server`, `no_button_answers_a_question_that_just_came_up`, `a_double_click_answers_one_question_and_the_next_has_its_own_wait`, `the_time_something_is_over_the_question_does_not_count`, `buttons_that_moved_wait_again_and_always_come_to_answer`, `slow_frames_count_and_pauses_do_not`. | `cargo test -p mailcraft-engine -p mailcraft-ui-egui --locked agent` | `crates/engine/src/agent*`, `agent_gate.rs`, account commands |

#### CASA 3 Access Control

**3.1 Implement access control mechanisms to protect data and APIs**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-3.1.1 | PORT, RELAY | Least privilege, enforced where it can't be bypassed (ASVS 4.1.1) | UNKNOWN | Agents' access is decided in the engine, not the window: every command has a class (Safe, Owner, Asked, Never), an unclassified command is refused, and Owner commands need the owner's yes, or `--allow` when headless (`crates/engine/src/agent.rs`: `access`, `verdict`). What a Safe command puts among the contacts or the sent mail is marked after it, whatever path it took, and earns no trust the owner's would: not for pictures, nor as a known correspondent that would quiet the sender and send warnings, which only the owner dismisses, nor does it take away whom the owner knows (`agent::mark_agent_contacts`, `sender_warnings::mark_agent_mail`); the marks don't reach a server, so mail into a server's Sent Items and a change to a contact a server keeps are Owner commands (`agent::kept`). What puts the owner's data on another account's server or where others read it is one too, by whatever command, and a place its server hasn't said is the account's own counts as others' (`agent::others`; `every_way_to_another_server_or_to_others_is_asked_about`). What the methods that need no yes tell an agent of the settings is an allow-list, each beside a command that is Safe (`crates/ui-egui/src/agent_settings.rs`; tests `an_agent_is_given_no_setting_that_needs_the_owner`, `every_setting_given_has_a_safe_command_and_every_other_is_left_out`, `a_field_nobody_listed_is_left_out`), and so are the pages an agent gets a picture of (`agent_pages.rs`; tests `no_page_of_file_is_given`, `dialogs_about_settings_accounts_and_what_the_owner_typed_are_not_given`, `a_page_that_came_up_while_the_picture_was_waiting_counts`). Provider permissions are those of features MailCraft has; Favorites' are asked separately, only after the owner agrees ([`AGENTS.md`](../AGENTS.md)). `Group.ReadWrite.All` is used only for writing to the calendars of Microsoft 365 groups the owner opened and is a member of (Graph has nothing narrower for a group's events), and `User.Read` only for checking that membership (`POST /me/checkMemberGroups`, the least Graph has for that question). Neither is on a sign-in's page: a token with them is asked for only by a calendar job that has a group's calendar to list or a group's changes to send, and a change goes up only after the membership check says the owner is a member. Until the organisation's administrator allows them, for somebody who isn't a member, and while membership can't be checked, the calendar stays read-only and says why, and changes already made in it wait on this computer, sent nowhere, until it may be changed (`crates/net/src/oauth.rs`, `crates/host/src/graph/run/groups.rs`). **PORT PASS:** decided in the engine; tests `every_command_has_a_class`, `every_window_command_has_a_class`, `with_agents_only_every_request_is_an_agents_allowed_nothing`, and `no_command_puts_anything_where_others_read_unasked`, which runs every command as an agent allowed nothing. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** the relay's access rules and the rights of its GitHub and Azure identities. | `cargo test -p mailcraft-engine --locked agent`; review the relay's repository | `crates/engine/src/agent*`, `crates/mcp`, `control_server.rs`, relay |
| CASA-3.1.2 | PORT, RELAY | Users can't change what access control relies on (ASVS 4.1.2) | UNKNOWN | A command's class comes from the engine's table, not from the request. The key file (mode 0600, in a 0700 folder) is the owner's credential: whatever holds it is treated as the owner unless `--control-agents-only` treats every request as an agent's (`control_server.rs`; [threat model](threat-model.md)). **PORT on Unix PASS:** test `the_key_file_is_written_after_the_bind_and_removed_on_exit`. **PORT on Windows UNKNOWN:** the key file has no explicit ACL (`control_server.rs`: `write_key_file`); in v0.18.0 it inherited the profile's (SYSTEM, administrators, its owner), and a second standard user couldn't read it (V15, a contributor's run). **RELAY UNKNOWN:** its source, configuration and tests are not in this repository (can a caller choose what its rate limit counts?). **Missing:** V15 repeated by the project; the relay's code. | On Windows: `icacls` on `%APPDATA%\MailCraft\control-key.*`; review the relay | `write_key_file`, `create_private_dir_all`, `single_instance.rs`, relay |
| CASA-3.1.3 | PORT, RELAY | Access control fails closed, exceptions included (ASVS 4.1.5) | UNKNOWN | No key file: every request refused. A line that isn't JSON: connection closed. Unclassified command: refused. A failing command leaves the mailbox as it was, and `Session::run` turns an escaped panic into an error (`control_server.rs`; `crates/engine/src/session.rs`). **PORT PASS:** tests `bad_json_closes_the_connection`, `a_panicking_command_is_contained`, and `crates/engine/src/tests.rs`: `hostile_params_never_panic`. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository (does its rate limit fail closed?). **Missing:** the relay's code or tests. | `cargo test -p mailcraft --locked control_server`; review the relay | `control_server.rs`, `session.rs`, relay |
| CASA-3.1.4 | PORT, RELAY | No insecure direct object references (ASVS 4.2.1) | UNKNOWN | One owner per mailbox: every object in it is the owner's, and agents are gated per command, not per id. Ids that would mean something to a server (Graph folder ids for Favorites) never leave `mailcraft-net`. **PORT:** one owner per mailbox; test `every_command_refuses_an_id_or_ids_named_wrongly_and_changes_nothing`. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository: it answers with a reference number (`crates/net/src/report.rs`), and whether that number opens anything is not known. **Missing:** the list of the relay's routes. | `cargo test -p mailcraft-engine --locked strict_ids`; review the relay's routes | Commands that take ids, `crates/mcp`, relay routes |
| CASA-3.1.5 | PORT, AUTH, WEB, RELAY | Strong anti-CSRF, and anti-automation where there's no sign-in (ASVS 4.2.2) | UNKNOWN | A web page can't drive the control port: it speaks JSON lines over raw TCP, closes on the first line that isn't JSON (so an HTTP request is refused; test `http_request_cannot_smuggle_a_command`), and needs the key. The sign-in loopback accepts only a redirect carrying the `state` it gave out, from a loopback peer (`oauth.rs`: `brought`). No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). **PORT, AUTH:** tests `http_request_cannot_smuggle_a_command`, `strangers_at_the_port_are_turned_away_and_the_wait_goes_on`. **RELAY:** 10 reports a day from an address is stated in `PRIVACY.md`, not verified. **Missing:** the scan; the relay's anti-automation test. | `cargo test -p mailcraft --locked http_request_cannot_smuggle`; DAST; review the relay | `control_server.rs`, `oauth.rs`, `packaging/web/_headers`, relay |
| CASA-3.1.6 | WEB, RELAY, HOST | No directory browsing (ASVS 4.3.2) | UNKNOWN | MailCraft serves no files. The browser build is static files; listing must be off on wherever they are hosted. The browser build is planned but not deployed, so there is nothing to test yet. **Missing:** a scan of the host it is deployed on, and of `mailcraft.work`. | DAST, or a request for a folder without an index, on the deployed host | Hosting, `packaging/web` |

**3.2 Implement secure OAuth integrations to protect user data and prevent unauthorized access**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-3.2.1 | AUTH | Only secure OAuth 2.0 flows; no implicit or password grant | PASS | Authorization code with PKCE `S256`, and the refresh-token grant; no implicit, password, device-code or client-credentials grant. An own provider without `S256` or the code flow is refused (`oauth.rs`; `oauth/google.rs`; `oauth/custom.rs`; `oauth/discovery.rs`). Tests `google_authorization_uses_pkce_state_ipv4_loopback_and_desktop_secret`, `the_challenge_is_the_hash_of_the_verifier`, `a_whole_sign_in_against_the_providers_own_addresses`. | `cargo test -p mailcraft-net --locked oauth` | `crates/net/src/oauth*`; a new provider or grant |
| CASA-3.2.2 | AUTH | `redirect_uri` and `state` are validated | PASS | Loopback redirect URIs (RFC 8252); `state` compared in constant time; loopback peers only; an own provider's `iss` checked (RFC 9207) (`oauth.rs`: `brought`; `oauth/custom.rs`). Phones use the app's own scheme (`oauth/scheme.rs`). Tests `a_code_with_the_wrong_state_is_never_traded`, `google_cancelled_and_mismatched_state_never_reach_token_server`, `the_port_is_open_on_loopback_only`, `an_answer_naming_the_issuer_is_taken_and_one_naming_another_never_traded`. | `cargo test -p mailcraft-net --locked oauth` | `oauth.rs`: `brought`; `oauth/custom.rs`; `oauth/scheme.rs` |

**3.3 Application exposed administrative interfaces shall use appropriate multi-factor authentication.**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-3.3.1 | HOST, RELAY | Admin interfaces use MFA (ASVS 4.3.1) | UNKNOWN | MailCraft has no admin interface. The project's are the GitHub organisation and repository, the `release` environment, the Azure account behind the problem-report relay, the Apple, Microsoft and Google registrations and the domains' registrar and DNS: each needs MFA for everyone who can administer it. **Missing:** the owner's evidence that MFA is enforced for every administrator of each account named here. | Export or screenshot of the MFA policy of each account | People with access; a new hosted account |

#### CASA 4 Communications

**4.1 Protect data through strong cryptography**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-4.1.1 | AUTH, WEB, RELAY, HOST | TLS everywhere, 1.2 or later, strong ciphers (ASVS 9.1.2) | FAIL | rustls with `ring`, TLS 1.2 and 1.3 only, rustls's default suites (`crates/net/src/tls.rs`). A missing STARTTLS offer is an error, plain connections go only to loopback (`crates/net/src/transport.rs`). One exception: a picture whose address in the message is plain `http` is asked for over `https`, and over `http` only when no encrypted connection to its server can be made (not when that server answered and didn't give the picture) and the owner then says so for that message, and even then each server on the way is asked over `https` first (`crates/net/src/pictures.rs`: `fetch_unencrypted`; tests `a_server_that_is_silent_on_https_has_none`, `a_yes_to_http_still_asks_each_server_over_https_first`, `a_server_that_had_no_time_to_answer_is_not_asked_in_the_open`, `it_is_offered_only_for_those_whose_server_has_no_https`). An owner's choice (2026-12-22). Gap G2. On Android the system also fetches the signed revocation lists of Google Trust Services and Let's Encrypt over plain `http`, which is how they are published, and reaches no other host so (`network_security_config.xml`; test `NetworkPolicyTest`). **RELAY, HOST:** V12: `mailcraft.work` takes TLS 1.2 and 1.3, refuses 1.0 and 1.1, and sends HSTS; no SSL Labs report is recorded in this repository. Client side: DASA-1.1.1, DASA-1.1.3; tests `plain_connections_only_to_this_machine`, `only_https_leaves_this_machine_and_a_bad_report_sends_nothing`. | `cargo test -p mailcraft-net --locked transport`; SSL Labs on each host; G2 | `tls.rs`, `transport.rs`, `pictures.rs`, `http.rs`, hosting |
| CASA-4.1.2 | AUTH, WEB, RELAY, HOST | Trusted certificates; self-signed ones only when specifically trusted (ASVS 9.2.1) | UNKNOWN | The operating system's verifier (`rustls-platform-verifier`) with no built-in fallback roots; the name is matched. An Exchange server's untrusted certificate is shown to the owner and pinned by its SHA-256 fingerprint, with dates and name still checked, never "ignore errors" (`crates/net/src/pinned.rs`). **AUTH PASS:** tests as DASA-1.1.2. **RELAY, HOST:** V12: the certificate verifies, but the NIST SP 800-52r2 profile was not assessed. **Missing:** an SSL Labs report for `mailcraft.work`, and for the browser build's host once there is one. | SSL Labs on each host; `cargo test -p mailcraft-net --locked cert` | `tls.rs`, `pinned.rs`, hosting |
| CASA-4.1.3 | AUTH, PORT, RELAY | No weak cryptography that matters for sensitive data | UNKNOWN | Weak algorithms only where a protocol or old file requires them, and only to read: NTLMv2 for Exchange servers (MD4, HMAC-MD5), inside TLS with channel binding (`crates/ews/src/ntlm.rs`); Digest sign-in at a calendar or contacts server that doesn't offer Basic (MD5), inside TLS or to loopback (`crates/dav/src/login.rs`); a `.p12`'s PBKDF2-SHA1 and 3DES (`crates/smime/src/pkcs12.rs`); RSA-OAEP with SHA-1 when the recipient's certificate asks for it. S/MIME signatures with MD5, SHA-1 or RSA under 2048 bits are refused (`crates/smime/src/algorithms.rs`), and OpenPGP message signatures with MD5, SHA-1 or RIPEMD-160 (`crates/openpgp/src/keys.rs`). MailCraft's own signatures use SHA-2. OpenPGP keys' SHA-1 self-signatures are accepted, checked with collision detection. **In this repository PASS:** the algorithms are described here. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository: `PRIVACY.md` says it counts addresses by a hash keyed anew each day. **Missing:** the algorithm, key size and key handling of that hash. | Read each use of a cryptographic crate in the diff; review the relay | `crates/smime`, `crates/openpgp`, `crates/ews/src/ntlm.rs`, `crates/keylock`, relay |
| CASA-4.1.4 | AUTH, APP | Cryptography fails securely, with no padding oracle (ASVS 6.2.1) | PASS | Every S/MIME and OpenPGP decryption failure is the same error (RFC 3218; `crates/smime/src/decrypt.rs`, `crates/openpgp/src/decrypt.rs`), and nothing decrypted from an unauthenticated mode can fetch anything, nor has a link that leads anywhere (`crates/engine/src/decrypt.rs`, `Message::links_inert`; test `the_links_of_an_opened_message_lead_nowhere_unless_it_can_tell_it_was_not_changed`). Open question settled 2026-12-22: OpenPGP data without an integrity check is refused; tests `old_symmetrically_encrypted_data_without_a_check_is_refused`, `a_data_packet_whose_check_was_taken_off_or_changed_is_refused`. No decryption by the relay is described. | `cargo test -p mailcraft-openpgp -p mailcraft-smime --locked decrypt` | `crates/smime`, `crates/openpgp`, `decrypting.rs`; the `pgp` crate's version |

#### CASA 5 Data Validation and Sanitization

**5.1 Implement validation & input sanitation**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-5.1.1 | AUTH, RELAY, WEB | HTTP parameter pollution (ASVS 5.1.1) | UNKNOWN | MailCraft serves no HTTP API. The sign-in loopback reads one `state` and one `code`, and must see its own `state` (`oauth.rs`: `brought`). No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** the scan; the relay's handling of repeated parameters. | DAST; review the relay | `oauth.rs`: `brought`; relay |
| CASA-5.1.2 | APP, WEB, RELAY | Redirects go only to allowed places, or warn (ASVS 5.1.5) | UNKNOWN | Only `http`, `https`, `mailto` and `tel` links are opened, through MailCraft's own strict address reader (`crates/link`). A link whose text names another place is outlined, says where it really goes and raises a banner (`crates/ui-egui/src/reading/warnings.rs`). Picture redirects are checked again at each of at most five hops; JMAP picture fetches follow none. No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). In our code: tests `a_redirect_is_checked_like_the_address_it_came_from`, `only_web_mail_and_phone_addresses_reach_the_system`. **Missing:** the scan. | DAST; `cargo test -p mailcraft -p mailcraft-net --locked redirect` | `crates/link`, `browser.rs`, `warnings.rs`, `pictures.rs`, hosting redirects |
| CASA-5.1.3 | WEB, PORT, RELAY | No `eval` or dynamic code (ASVS 5.2.4) | UNKNOWN | None: no script engine, no web view, no interpreter (M2). No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). The browser build's policy allows `wasm-unsafe-eval` and not `unsafe-eval` (`packaging/web/_headers`). **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** the scan; the relay's code. | DAST; review the relay | `_headers`, `crates/html`; any interpreter |
| CASA-5.1.4 | WEB, RELAY | No template injection (ASVS 5.2.5) | UNKNOWN | No template engine. No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). **RELAY UNKNOWN:** its source, configuration and tests are not in this repository: it turns a stranger's text into a GitHub issue. **Missing:** the scan; how the relay builds that issue. | DAST; review the relay | Any template engine, relay |
| CASA-5.1.5 | AUTH, WEB, RELAY | No server-side request forgery (ASVS 5.2.6) | UNKNOWN | Pictures and one-click unsubscribe: public addresses only, every resolved address checked, the connection made to a checked address (DNS rebinding), every redirect checked again (`pictures.rs`); an IPv6 address is judged by the IPv4 one it carries as well, under the network's own NAT64 prefix too, and isn't used when that prefix can't be learnt (`nat64.rs`). Autoconfig: public only. DNS-over-HTTPS: fixed resolvers. JMAP's picture proxy: the session's own origin only. An Exchange server may be private, so its password goes only to a host the owner named or said yes to ([`exchange-servers.md`](exchange-servers.md)). **In this repository PASS:** tests `addresses_that_are_not_public_are_refused_before_anything_is_sent`, `what_is_public_and_what_is_not`, `only_a_public_https_address_is_posted_to`, `a_name_with_an_address_that_is_not_public_is_not_reached_when_only_public_ones_may_be`, `a_name_that_dns64_writes_under_the_networks_own_prefix_is_judged_by_the_ipv4_address_it_carries`, `without_an_answer_about_the_network_no_ipv6_address_is_connected_to`. These protect the client; they say nothing of the relay. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** the scan; whether the relay fetches anything a caller names. | `cargo test -p mailcraft-net --locked pictures`; DAST; review the relay | `pictures.rs`, `unsubscribe`, `autoconfig`, `discover`, `crates/jmap`, relay |
| CASA-5.1.6 | AUTH, WEB, RELAY | No XPath or XML injection (ASVS 5.3.10) | UNKNOWN | No XPath. Every XML reader is quick-xml, which expands no entities; DAV, Exchange, autodiscover, autoconfig and Favorites refuse a `DOCTYPE` outright and cap size, depth and node count (`crates/dav/src/xml.rs`, `crates/ews/src/xml.rs`). **In this repository PASS:** test `dtd_unknown_entities_namespaces_and_incomplete_trees_fail_closed`; client detail: DASA-1.4.4. No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). **Missing:** the scan; whether the relay reads XML. | `cargo test -p mailcraft-dav -p mailcraft-ews --locked xml`; DAST | `crates/dav/src/xml.rs`, `crates/ews/src/xml.rs`, SVG, autoconfig, relay |
| CASA-5.1.7 | WEB, RELAY | No cross-site scripting (ASVS 5.3.3) | UNKNOWN | No HTML is ever handed to a browser engine: mail's HTML becomes display blocks (`crates/html`). The browser build draws to a canvas, under a strict Content-Security-Policy (`packaging/web/_headers`). No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). Test `hostile_sheets_do_not_panic`. The shipped policy has no `frame-ancestors` (a documented choice, `packaging/web/README.md`). **Missing:** the scan of the deployed browser build. | DAST; `cargo test -p mailcraft-html --locked` | `crates/html`, `apps/mailcraft-web`, `_headers`, relay |
| CASA-5.1.8 | RELAY | No database injection (ASVS 5.3.4) | UNKNOWN | No database. Values that reach an IMAP or SMTP line, or a header, lose CR, LF and NUL (M7). No component in this repository has a database. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository: it keeps a count per address somewhere. **Missing:** what it is kept in and how it is queried. | Review the relay; DAST | Any database, relay |
| CASA-5.1.9 | PORT, RELAY | No OS command injection (ASVS 5.3.8) | UNKNOWN | Every program is started with an argument list, never a shell. Input from outside reaches only the link opener (an `http`, `https`, `mailto` or `tel` address) and the file opener (an absolute path as one argument after `--`) (`apps/mailcraft/src/browser.rs`, `file_launcher.rs`). **In this repository PASS:** tests `shell_metacharacters_stay_inside_the_one_argument`, `nothing_but_a_plain_checked_address_is_given_to_a_launcher`; client detail: DASA-1.4.2. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** the scan; the relay's code. | `cargo test -p mailcraft --locked -- launcher browser`; DAST; review the relay | `browser.rs`, `file_launcher.rs`, every `Command::new`, relay |
| CASA-5.1.10 | PORT, WEB, RELAY | No local or remote file inclusion (ASVS 5.3.9) | UNKNOWN | Nothing loads code or templates from a path; a name from outside becomes a file name only through `opening::file_name` or `save_name` (no folders, hidden or reserved names, option-like names or bidirectional tricks). **In this repository PASS:** test `hostile_names_are_made_safe`; client detail: DASA-1.4.3. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** the scan; the relay's code. | `cargo test -p mailcraft-engine --locked opening`; DAST | `opening.rs`, commands that take a path, hosting, relay |

**5.2 Securely Handle Untrusted Files**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-5.2.1 | PORT, WEB, RELAY | Untrusted files are limited to expected kinds and never run directly (ASVS 12.2.1) | UNKNOWN | An attachment never opens by itself. Programs, scripts, shortcuts, installers and disk images are refused; active documents ask first (`crates/engine/src/opening.rs`: `verdict`). On Linux and the BSDs only kinds the desktop knows by name open. An opened file is marked as from the Internet (Mark of the Web, quarantine; `crates/engine/src/mark.rs`). Agents can never open an attachment ([`mcp.md`](mcp.md)). **RELAY UNKNOWN:** its source, configuration and tests are not in this repository: the app's report carries no file (`crates/net/src/report.rs`), which says nothing of what the relay accepts. **Missing:** the relay's checks on type and size. **In this repository PASS:** the browser build reads files in the owner's own page only. Received attachments: tests `names_get_their_verdicts`, `every_blocked_kind_is_in_the_table`, `programs_are_never_opened`. In the phones' core a file brought in as a calendar is read as one whatever its name, and a row is judged on the whole name and the type (`crates/mobile/src/attachments.rs`): tests `a_calendar_attachment_is_read_as_a_calendar_whatever_its_name_ends_in`, `a_row_is_judged_on_the_whole_name_and_the_type`. | `cargo test -p mailcraft-engine --locked opening` | `opening.rs`, `mark.rs`, any upload, the relay's report format |

#### CASA 6 Configuration

**6.1 Keep all components up to date**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-6.1.1 | AUTH, WEB, PORT, RELAY | No component with a known exploitable vulnerability | UNKNOWN | `cargo deny` refuses RustSec advisories in CI (`deny` job), in `cargo xtask ci` and daily for both lock files (`.github/workflows/audit.yml`); Dependabot alerts for crates, with updates made by hand, and a weekly grouped pull request for actions (`.github/dependabot.yml`). cargo-deny matches no advisory to a crate that comes from git, so the crates of our own forks (winit, wgpu) are checked in the same places as the crates.io versions they start from (`xtask/forks`; `xtask/src/forks.rs` fails when one is missing), and are moved by hand; an advisory may be ignored only with its reason in `deny.toml`. **In this repository PASS:** V4: `cargo deny check` exit 0; Dependabot shows only medium alerts, each explained in `deny.toml` or `osv-scanner.toml` or not in what ships (DASA-1.5.1). **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** a dependency scan of the relay and its runtime. | `cargo deny --locked check`; `cargo xtask deny` for the forks; the relay's own scan | `Cargo.lock`, `Cargo.toml`, `deny.toml`, `xtask/forks`, workflows, relay |

**6.2 Disable debug modes in production environments**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-6.2.1 | WEB, PORT, RELAY | No debug mode in production (ASVS 14.3.2) | UNKNOWN | No switch accepts bad certificates or plain connections. The server stand-ins are development dependencies only. The control port is off unless asked for at launch. `RUST_LOG` protocol traces are redacted (6.5.1). No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). **In this repository:** release profile has `debug = 0` (`Cargo.toml`); stand-ins are dev-dependencies (`apps/mailcraft/Cargo.toml`). Client side: DASA-1.8.2. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** the scan; the relay's production settings. | DAST; `cargo tree -e normal,features -p mailcraft` | Features, environment variables, profiles, relay settings |

**6.3 The origin header shall not be used for authentication of access control decisions**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-6.3.1 | WEB, PORT, RELAY | `Origin` isn't used for authentication or access control (ASVS 14.5.2) | UNKNOWN | Nothing reads it. The control port uses its key, the sign-in loopback its `state`, the MCP bridge an HMAC challenge bound to the TCP connection it is asked on, so a program between them can't pass it on (`crates/mcp/src/backend.rs`: `authenticate`; `crates/control-key/src/proof.rs`). MCP has no HTTP transport. No DAST scan is recorded in this repository (AL1 asks for an authenticated Burp scan). **PORT PASS:** tests `http_request_cannot_smuggle_a_command`, `a_relay_on_ipv6_loopback_is_sent_no_key`. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** the relay's CORS settings, above all before the browser build may call it. | DAST; send a foreign `Origin` to a test copy of the relay | `control_server.rs`, `crates/mcp`, relay CORS, `_headers` |

**6.4 Protect Application from Subdomain Takeover**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-6.4.1 | HOST, RELAY | No subdomain can be taken over (ASVS 10.3.3) | UNKNOWN | To hold: The project's domains (the website and the problem-report relay; the browser build has no host yet) have no DNS record left pointing at a service that's gone; records are reviewed when a service is retired. **Missing:** an export of the DNS zone with each record's target confirmed as the project's own. V12: `app.mailcraft.work` does not resolve. | DNS export reviewed by the owner | DNS, hosting, retired services |

**6.5 Do not log credentials or payment details**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-6.5.1 | AUTH, PORT, RELAY | No credentials or payment details in logs; session tokens only hashed (ASVS 7.1.1) | UNKNOWN | MailCraft handles no payments. Secrets are redacted from `Debug` (`crates/model/src/sync.rs`), errors, panic text and copied diagnostics (`apps/mailcraft/src/logging.rs`, `diagnostics.rs`); wire traces show `***` for AUTH and LOGIN (`crates/proto`). The log is mode 0600. **In this repository PASS:** tests `no_address_link_token_or_quoted_text_reaches_the_file`, `credential_backend_error_must_never_echo_a_private_token`, `google_refresh_error_redacts_all_sent_credentials`. V13: two open CodeQL cleartext-logging alerts write a message count and a local account number, neither a secret. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. **Missing:** a sample of the relay's log and of its Application Insights data. | `cargo test -p mailcraft --locked -- logging diagnostics`; read a relay log sample | Every `log::` call, `Debug`, error types, relay logging |

**6.6 Securely clear client storage during logout**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-6.6.1 | WEB | Browser storage holds nothing sensitive, and is cleared at sign-out (ASVS 8.2.3) | PASS | The browser build keeps no password or token in the browser: they are in memory only (`apps/mailcraft-web/src/jmap.rs`). It keeps the mailbox and preferences in `localStorage` (`keep.rs`, `web.rs`), with a key beside a mailbox from a file whose servers aren't confirmed yet (nothing of its content; it holds the mailbox back at the next start, I6 of `keep.rs`), and removing an account drops its mail from what is saved. File › Info › Remove MailCraft's data removes everything MailCraft keeps in the browser, that key last, checks that it is gone, and loads the page afresh (`apps/mailcraft-web/src/keep.rs`: `wipe`; `web.rs`). Tests in `apps/mailcraft-web/src/keep_tests.rs`. Not tried in a hosted build: none is hosted yet. | `cargo test -p mailcraft-web --locked keep`; search `apps/mailcraft-web` for storage writes and removals | `keep.rs`, `web.rs`, `jmap.rs`; anything kept in the browser |

**6.7 Securely store server-side secrets**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| CASA-6.7.1 | RELAY, HOST | Tokens, keys and secrets are stored securely (ASVS 6.4.1) | UNKNOWN | Refresh tokens and passwords only in the operating system's credential store; access tokens never stored (`apps/mailcraft/src/secrets.rs`). Imported private keys stay protected by their passphrase in the same store. Release secrets (signing, the Google desktop client's value, which Google doesn't treat as confidential) are GitHub Actions secrets, never in the repository. Release secrets: `packaging/ci/release-gate.sh` and `docs/releasing.md` describe who may use them. **RELAY UNKNOWN:** its source, configuration and tests are not in this repository. Secrets on the owner's computer: DASA-1.3.2. **Missing:** how the relay keeps its GitHub credential, who may read it, and that reads of it and of the release secrets are logged or watched. | Review the relay's secret store and its access log; GitHub's audit log for the `release` environment | Workflow secrets, `release` environment, relay secrets |

### DASA requirements

#### DASA 1 Common baseline

**1.1 Communications security**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.1.1 | APP, UPD | TLS for all network traffic | FAIL | A picture whose address is plain `http` is asked for over `https`; over `http` only when no encrypted connection to its server can be made and the owner then says so, server by server where one leads to another (`crates/net/src/pictures.rs`: `fetch_unencrypted`; tests `a_yes_to_http_still_asks_each_server_over_https_first`, `a_server_that_had_no_time_to_answer_is_not_asked_in_the_open`; G2). On Android the system also fetches the signed revocation lists of Google Trust Services and Let's Encrypt over plain `http`, which is how they are published, and reaches no other host so (`network_security_config.xml`; test `NetworkPolicyTest`). Everything else is TLS or loopback: tests `plain_connections_only_to_this_machine`, `starttls_missing_is_refused_before_any_token_is_sent`. Endpoints: [`PRIVACY.md`](../PRIVACY.md). Server side: CASA-4.1.1. | `cargo test -p mailcraft-net --locked transport`; a traffic capture | `transport.rs`, `pictures.rs`, `http.rs`; any new connection |
| DASA-1.1.2 | APP, UPD | Certificates are validated | PASS | The system's verifier, name matched, no switch to turn it off (`crates/net/src/tls.rs`); an Exchange certificate is trusted only by the owner's own choice of its fingerprint (`crates/net/src/pinned.rs`). Tests with bad certificates: `a_certificate_the_system_does_not_trust_is_refused_with_what_setup_shows_and_nothing_is_sent`, `certificates_out_of_date_or_for_another_server_are_never_accepted_by_fingerprint`, `a_relay_whose_certificate_isnt_trusted_is_sent_nothing`. Server side: CASA-4.1.2. | `cargo test -p mailcraft-net --locked cert`; look for a new switch or variable | `tls.rs`, `pinned.rs`, `rustls*` versions |
| DASA-1.1.3 | APP, UPD | TLS 1.2 or later, strong ciphers | PASS | `rustls` 0.23 with `ring`, which has no TLS below 1.2 and no NULL, RC4, DES or 3DES suite; default versions and suites (`crates/net/src/tls.rs`, `Cargo.toml`). Test `the_tls_settings_build`. Server side: CASA-4.1.1. | Read `tls.rs` and the `rustls` features in `Cargo.toml` | `tls.rs`, `rustls` features |

**1.2 Data protection**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.2.1 | APP | No sensitive data in plain text in settings or logs | FAIL | **Logs PASS:** test `no_address_link_token_or_quoted_text_reaches_the_file`. **Settings, with a credential store PASS:** what names people or places in `ui.json` (senders, domains, recent files, searches, account addresses) is one field sealed with AES-256-GCM, its key in the credential store (`crates/ui-egui/src/private_settings.rs`): tests `the_file_names_nobody_and_the_next_run_has_everything`, `a_store_without_the_key_costs_nothing_and_the_two_are_joined_where_the_key_is`, `a_store_that_is_shut_without_a_word_keeps_the_key_it_has`, `a_store_unlocked_between_two_questions_keeps_the_key_it_has`. **Settings, without one FAIL (D1):** where the system has no credential store, or it stays locked, they are kept in plain text, which only the log says; they are sealed at the first start that finds it open. An owner who left it locked is asked again at each start while sign-ins are remembered (the default) or settings are sealed already, and otherwise isn't (`a_store_left_locked_is_not_asked_at_every_start`). No password or token is in either. Server side: CASA-6.5.1. | `cargo test -p mailcraft --locked logging`; read the fields of `UiState` that are saved | Saved preferences, `logging.rs`, `diagnostics.rs` |
| DASA-1.2.2 | APP | Sensitive local data is encrypted with the platform's store | FAIL | **Credentials PASS:** DASA-1.3.2. **Mail FAIL (D2):** the mailbox isn't encrypted unless the owner turns that on (File › Info › Encryption); by default MailCraft relies on the disk's encryption ([`SECURITY.md`](../SECURITY.md) › Known limits). Turned on, it is sealed with AES-256-GCM (`ring`) under a key kept in the credential store (`crates/engine/src/store_seal.rs`, `crates/host/src/mailbox_keys.rs`), with nothing of it in the clear beside it (`an_encrypted_mailbox_is_the_same_mailbox_with_nothing_of_it_in_the_clear`), but for what couldn't be read or removed, or may be another mailbox's (an import report that doesn't name its mailbox, or names one that isn't there: `a_report_that_names_a_mailbox_renamed_since_is_told`), which File › Info lists by name while it is there, after a crash too (`whatever_is_written_beside_a_mailbox_is_encrypted_removed_or_told`, `what_a_tidying_after_a_crash_could_not_remove_is_told`); after a crash nothing goes by itself: what is left in the clear stays, is told at the start and listed, until the owner removes it (`stopped_anywhere_a_change_of_form_leaves_one_whole_mailbox`, `what_a_change_left_is_the_owners_to_see_to`), and so does what is left when another file takes the mailbox's place meanwhile (`the_old_file_put_back_while_its_content_goes_keeps_what_is_left`); a mailbox whose file name isn't text is refused, as its content couldn't be told to be sealed (`a_mailbox_whose_name_is_not_text_is_not_encrypted`); a file in the clear put in its place isn't opened until the owner says so (`a_file_in_the_clear_is_not_opened_in_an_encrypted_mailboxs_place`, `a_file_in_the_place_of_a_small_encrypted_mailbox_is_asked_about_too`), for as long as no encrypted one is opened there again (`a_yes_to_a_file_in_the_clear_ends_with_the_next_encrypted_one`); and without the key nothing is opened or written (`without_the_key_nothing_is_opened_written_swept_or_begun_anew`); the form isn't changed while the copy saved before a switch to Microsoft Graph is written, which would stay in the form it was begun in (`encryption_waits_for_the_copy_before_a_switch_to_graph`). In the clear or not, such a copy left unfinished is removed later (`a_backup_never_finished_is_swept_once_it_is_old`). The cache of downloaded pictures, opened attachments and exports aren't covered. | Save a sample mailbox with the CLI and read the file, plain and encrypted | `store.rs`, `store_pack.rs`, `store_seal.rs`, `store_convert.rs`, `mailbox_keys.rs`, `secrets.rs`, picture cache; any new file |
| DASA-1.2.3 | APP | Sensitive data is cleared from memory when no longer needed | FAIL | Passwords, tokens and client secrets the window holds, a Send/Receive is handed or a password dialog takes are overwritten when they are let go of (`crates/model/src/secret.rs`: `Secret`). They are held for the session, for the timed Send/Receive. Still open (D3): copies made on the way to a server (login lines, the tokens some background jobs carry, what libraries are handed) are ordinary strings. Decrypted mail and passphrases are overwritten (`crates/openpgp/src/decrypt.rs`), and secrets go when the mailbox or the account they are for does, by a list that a new one can't be left out of (`crates/ui-egui/src/of_the_mailbox.rs`): tests `file_open_drops_secrets_in_memory`, `what_an_account_was_signed_in_with_goes_with_it_and_its_shared_mailboxes`, `removing_the_data_leaves_no_sign_in_in_memory`. No memory dump was made. | Read the types that hold secrets; a memory dump after sign-in | `MailApp` secrets, `job_sign_in`, `secret_field.rs` |
| DASA-1.2.4 | APP, INST | No secrets in what is shipped | UNKNOWN | V6: no private key or token found in the strings of the v0.18.0 programs. The Google Desktop client's value is compiled in by the release build (`.github/workflows/package.yml`) and can be read from the binary. Google documents that value as not confidential for installed programs, and PKCE protects the sign-in. **Missing:** a lab's or the owner's ruling that it is not a "live credential". Server side: CASA-6.7.1. | `strings` of each program through `gitleaks stdin`; `gitleaks dir .` | `.cargo/config.toml`, `package.yml`, `option_env!`, bundled files |

**1.3 Authentication, credential storage and privileges**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.3.1 | APP | Runs without administrator or root rights | PASS | No program asks for elevation: no `requestedExecutionLevel` in the shipped `mailcraft.exe` (V8), and no `sudo`, `pkexec` or `SMJobBless` in the source. Only the installer elevates (DASA-1.6.3). | Read the PE manifest, `packaging/macos/Info.plist.in` and the `.desktop` file | Manifests, `packaging/`, `install.rs`, `self_update.rs` |
| DASA-1.3.2 | APP | Tokens and credentials are kept securely | PASS | Passwords and refresh tokens go only to Windows Credential Manager, the macOS keychain or the Secret Service; access tokens are never stored (`apps/mailcraft/src/secrets.rs`; [`mail-privacy-rules.md`](mail-privacy-rules.md)). A secret is kept under a name bound to the sign-in it is for: the address, the servers and the name the owner signs in by (`user_secret_key` and `dav_secret_key` in `crates/host/src/secrets.rs`), so that an entry the store wouldn't let go of is found by no other; what an earlier version kept without that name is used only in the owner's own mailbox, only when nothing is under the full name, and never once the account was changed or removed or has a newer entry, which is written down (`end_old_names`), since a store may not let go of an entry (`crates/ui-egui/src/old_sign_ins_tests.rs`). An account in a mailbox file that is changed or removed takes none of the owner's own entries at other servers along (`an_account_in_a_file_takes_none_of_the_owners_sign_ins_along` in `crates/ui-egui/src/password_user_tests.rs`). Every account is compared before and after each command (`after_accounts_changed` in `crates/ui-egui/src/of_the_mailbox.rs`), and a token a background job renewed is kept only while the account's sign-in is still the one the job started with (`crates/ui-egui/src/job_sign_in.rs`; the calendar's in `crates/ui-egui/src/calendar_sync.rs`, the to-dos' in `crates/host/src/tasks_job.rs`; whether a mail password a server refused is forgotten, in `crates/host/src/imap.rs`, for the window and the phones alike; every place in the window, the phones' core and what they share that keeps one is listed in `crates/ui-egui/src/job_sign_in_tests.rs`). Tests `the_systems_store_keeps_a_long_secret_and_lets_it_go`, `google_sign_in_without_remembering_is_memory_only_and_switching_off_forgets_it`, `a_password_never_goes_to_another_host`, `a_typed_password_goes_only_to_the_address_and_server_it_was_asked_for`, `a_password_that_waits_goes_only_to_the_server_it_was_typed_for`, `what_is_typed_is_held_only_for_the_settings_it_was_asked_for`, `another_user_of_the_same_server_gets_nothing_of_the_one_before`, `however_an_account_is_named_what_it_signed_in_with_is_let_go_of`, `a_typed_password_is_the_named_accounts_or_nobodys`, `what_a_locked_store_kept_for_one_user_is_not_given_to_another`, `what_an_earlier_version_remembered_stays_remembered`, `a_send_receive_that_waits_for_the_store_goes_with_its_mailbox`, `a_shared_mailboxs_calendar_sign_in_goes_with_the_mailbox`, `a_changed_sign_in_takes_its_shared_mailboxes_sign_ins_along_and_so_does_its_undo`, `remembering_turned_off_and_on_again_still_forgets_what_was_sealed`, `what_is_remembered_after_it_was_turned_off_and_on_stays_at_every_start`, `no_start_deletes_what_is_noted_while_remembering_is_off`, `a_sealing_key_that_stays_is_told_and_is_no_sign_in`, `the_key_of_an_encrypted_mailbox_goes_only_with_the_mailbox`, `a_name_the_settings_noted_is_told_when_the_store_says_nothing`, `a_duplicate_the_store_wont_read_is_told`. Server side: CASA-6.7.1. | `cargo test -p mailcraft --locked secrets`; `cargo test -p mailcraft-ui-egui --locked secrets` | `secrets.rs`, sign-in, account settings |
| DASA-1.3.3 | APP | Local or offline sign-in is done safely | N/A | MailCraft has no app lock and no local sign-in. `crates/keylock` is in no shipped program: `cargo tree -p mailcraft` and `-p mailcraft-cli` do not list it. | `cargo tree -e normal -p mailcraft`; look for a lock or PIN | An app lock; shipping `crates/keylock` |

**1.4 Input validation**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.4.1 | APP, PORT | Untrusted input crosses no security boundary | PASS | Sources and controls: [`threat-model.md`](threat-model.md). `unsafe` is forbidden and panics denied in our crates. Tests in `crates/engine/src/tests.rs`: `hostile_params_never_panic`, `a_panicking_command_is_contained`; agent commands leave secret-entry dialogs in place (`agent_cannot_close_a_secret_entry_dialog`, `agent_cannot_replace_a_secret_entry_dialog`, `agent_cannot_switch_mailboxes_during_secret_entry`); 44 fuzz targets in `fuzz/fuzz_targets`, run by `.github/workflows/fuzz.yml`. A calendar file another app hands the phone app adds nothing before the owner's yes: test `a_file_from_another_app_says_what_it_holds_and_adds_nothing_until_it_is_imported`. That yes, and Send or Discard in a message another app started, count only once the question or the message was on screen and in focus for a second (no second again once the owner typed in a message that had been), and never by a touch under another app's window (`apps/mailcraft-android/app/src/main/kotlin/work/mailcraft/android/OutsideQuestion.kt`; tests `OutsideQuestionTest`, `ComposeHostTest`). An agent's question names every server account and every other account a rule puts mail on the server of, or is refused as too long (`an_agent_must_show_the_eleventh_server_before_opening_a_mailbox`, `an_agent_must_refuse_a_server_list_too_long_to_show`, `an_agent_confirmation_question_names_every_server_it_will_release`, `an_account_edit_question_names_every_rule_destination_server`), and text it quotes can't end its quotation or hide a character (`no_text_gets_out_of_its_quotation`). | `cargo test --workspace --locked`; `cargo test -p mailcraft-ui-egui --locked secret_entry`; `cargo +nightly fuzz run mime` | Every reader, commands, drag and drop, clipboard, links |
| DASA-1.4.2 | APP | No OS command injection | PASS | Programs start from an argument list, never a shell (`apps/mailcraft/src/browser.rs`, `apps/mailcraft/src/file_launcher.rs`). Tests `shell_metacharacters_stay_inside_the_one_argument`, `explorer_gets_the_path_alone_and_no_shell_is_named`, `the_installer_is_run_with_fixed_arguments`. Server side: CASA-5.1.9. | `cargo test -p mailcraft --locked launcher`; read each new `Command::new` | Every `Command::new` |
| DASA-1.4.3 | APP | No path traversal | PASS | A name from outside becomes a bare, cleaned file name (`crates/engine/src/opening.rs`: `file_name`). Tests `hostile_names_are_made_safe`, `saved_and_exported_names_are_made_safe`, `a_link_pointing_outside_is_removed_but_never_followed`. What an agent names inside `--files DIR` is opened folder by folder from DIR, never through a link; on Windows only files directly in DIR are, which is held so that its path can't lead elsewhere (`crates/engine/src/within.rs`): `a_link_put_in_a_folders_place_is_not_followed`, `a_folder_that_is_held_cannot_be_made_a_junction` (Windows), `a_folder_that_becomes_a_link_while_the_command_runs_is_not_followed`; those of the folder and of `--files` also passed on a Windows 11 computer on 1 January 2027. A link somebody left at a name beside a mailbox, or put in the place of an open mailbox file or of its folder, is not followed (`crates/engine/src/store.rs`: `open_own`, `standing`; tests in `store_planted_tests.rs`, `store_place_tests.rs`, `store_linked_files_tests.rs`, `store_ground_tests.rs` and `store_names_tests.rs`); a content folder that is a link is only added to. Its place is asked for again right before each removal; the instant between that look and the removal, and on Windows a real folder put in the place, aren't closed (`docs/threat-model.md`, Other programs and users on the same computer). Server side: CASA-5.1.10. | `cargo test -p mailcraft-engine --locked opening` | `opening.rs`, export, save, store, wipe |
| DASA-1.4.4 | APP | Untrusted files are parsed safely (no XXE, no unsafe deserialization) | PASS | XML readers take no DTD and expand no entity (`crates/ews/src/xml.rs`, `crates/dav/src/xml.rs`). Tests `dtd_unknown_entities_namespaces_and_incomplete_trees_fail_closed`, `entities_are_refused_and_a_plain_document_type_is_not`, `hostile_and_oversized_message_files_never_panic`, and `crates/dav/src/xml_tests.rs`: `arbitrary_bytes_never_panic`. JSON is read into fixed types with `serde`. A picture is decoded within a limit that counts what its decoder takes: by one function (`crates/print/src/decode.rs`), which for a WebP reads the headers of its data and charges the code tables they ask for before the decoder starts (`crates/print/src/webp.rs`), and for the frames of a GIF that plays or is made smaller (`crates/ui-egui/src/reading/gif.rs`, `crates/engine/src/picture_fit.rs`) by limits set there: `a_webp_takes_no_more_than_it_is_asked_room_for`, `a_jpeg_takes_no_more_than_it_is_asked_room_for`, `a_png_takes_no_more_than_it_is_asked_room_for`, `the_code_tables_of_a_small_webp_count_too`, `a_lossy_webp_of_another_size_than_the_picture_is_refused`. Server side: CASA-5.1.6. | `cargo test --workspace --locked never_panic`; the fuzz targets | `crates/{mime,pst,tnef,oab,ical,vcard,html,dav,ews}`, mailbox files |

**1.5 Components and dependencies**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.5.1 | APP, UPD, INST | No component with a known exploitable vulnerability | UNKNOWN | V4: `cargo deny check` exit 0 for the workspace. Open Dependabot alerts are all medium: `rsa` (RUSTSEC-2023-0071, reason in `deny.toml`), `glib` (in the lock file only, `osv-scanner.toml`), `ml-dsa` (not in either shipped program's tree). Server side: CASA-6.1.1. **Missing:** a software bill of materials in a standard format (CycloneDX or SPDX), which AL1 evidence asks for and no release has. | `cargo deny --locked check`; `cargo tree -i <crate>`; the SBOM of a release | `Cargo.lock`, `Cargo.toml`, `deny.toml`, `osv-scanner.toml`, WiX and other packaging tools |
| DASA-1.5.2 | APP, INST | Libraries can't be hijacked | FAIL | **Linux PASS:** no `RPATH` or `RUNPATH` (V7). **Windows FAIL (D4), in v0.18.0:** no `SetDefaultDllDirectories`, and `DependentLoadFlags` is 0 (V8), while system libraries outside KnownDLLs (`dwmapi.dll`, `uxtheme.dll`, `dxgi.dll`) are imported by name, so a copy beside a portable `mailcraft.exe` is looked for first. An MSI install is in Program Files, which a user can't write to, unless an administrator chose another folder at the first install: an update stays there (#3337), with that folder's own rights. Fixed in the source since: both programs are linked to load from System32 alone, with a manifest that names it (`apps/mailcraft/build.rs`, `packaging/windows/mailcraft.manifest`), and `.github/workflows/windows-hardening.yml` starts them beside planted libraries (`packaging/ci/planted-dll.ps1`). PASS once a published release passes the artifact checks. | `llvm-readobj --coff-imports --coff-load-config`; `readelf -d` | Linker flags, `.cargo/config.toml`, `packaging/windows`, new native libraries |

**1.6 Installation and update**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.6.1 | UPD | Updates come over encrypted channels | PASS | `https` only, to GitHub's hosts only (`crates/net/src/update_download.rs`). Tests `only_githubs_hosts_over_https_are_allowed`, `redirects_go_to_allowed_places_only`. | `cargo test -p mailcraft-net --locked update` | `update.rs`, `update_download.rs`, `updater.rs` |
| DASA-1.6.2 | UPD | Updates are signed, and checked before they are installed | PASS | An ed25519 signature over the release's SHA-256 list is checked against `RELEASE_KEYS` (public keys only), and the file is hashed again just before it is used (`crates/net/src/update.rs`, `apps/mailcraft/src/self_update.rs`). Tests `a_bad_signature_or_a_wrong_checksum_is_refused_and_deleted`, `a_release_signed_by_anyone_else_is_refused_and_nothing_kept`, `the_installer_is_handed_a_checked_copy_and_never_the_download`. V11: v0.18.0's signature verifies. | `cargo test -p mailcraft -p mailcraft-net --locked update` | `update*.rs`, `self_update.rs`, `release_key.rs`, `sign-sums.sh` |
| DASA-1.6.3 | INST | Installers are signed, checked and run with least privilege | FAIL | **MSI:** signed; `signtool verify /pa` passed for the three (V9); per machine, so it elevates (`packaging/windows/mailcraft.wxs`); nothing in it is advertised (#1875), and `windows-smoke` checks the Start menu shortcut after an install and an update. **dmg FAIL:** signed ad hoc only (V10; D5). **deb FAIL:** no package signature (V7; D6): the release signs it once there is a key (`packaging/sign-gpg.sh`, rehearsed in the dry run: `packaging/ci/rehearse-gpg.sh`); rpm, AppImage and Flatpak bundles were not opened. | The release artifact checks workflow; `codesign -dv`, `rpm -K` | `packaging/`, `package.yml`, `release.yml` |

**1.7 Inter-process communication**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.7.1 | PORT, APP | IPC endpoints check who connects | UNKNOWN | Endpoints: the control port and the single-instance hand-over (loopback TCP), each keyed by a file. **Linux, macOS PASS:** files are 0600; tests `a_request_without_the_key_is_refused_and_closed`, `only_the_key_holder_is_listened_to_and_only_within_bounds`, `the_app_answers_a_challenge_with_a_proof_of_the_key`. The other way round, the MCP bridge and a later start have the listener prove it holds the key before they send anything: tests `a_relay_on_ipv6_loopback_is_sent_no_key`, `a_listener_that_does_not_prove_it_is_mailcraft_is_handed_nothing`. A later start hands a link or a path over only by an address file judged to be its user's alone: by owner and mode on Linux, macOS and the BSDs (test `an_address_others_may_have_written_is_not_gone_by`), by its real folder on Windows, the user's profile or the settings folder (tests `on_windows_only_what_is_inside_a_folder_of_the_users_is_their_own` on every system, `on_windows_links_are_handed_over_only_in_the_users_own_folders` on Windows, which passed on a Windows 11 computer on 1 January 2027 with the others of the hand-over, the loopback ports and the control port); a link in its place is refused (`a_link_where_the_address_was_is_not_gone_by`). Connections without the key are few and short, and nothing of them is kept but what shows the key (`loopback.rs`: `Opening`; test `what_comes_before_the_key_takes_little_memory`, Linux). The bridge and a later start show the key in their first line and keep their place from then on; sent away before it was read, they have asked for nothing and connect again for a few seconds (tests `the_bridge_gets_through_connections_that_keep_coming_back`, `a_later_start_gets_through_idle_connections_that_keep_coming_back`). **Windows UNKNOWN:** the key files take the folder's ACL: SYSTEM, administrators and their owner in v0.18.0, where a second standard user was refused both files, and the control port refused that user's request without the key (V15, a contributor's run). **Missing:** V15 repeated by the project. API side: CASA-3.1.2. | `cargo test -p mailcraft --locked -- control_server single_instance`; `icacls` on Windows | `control_server.rs`, `single_instance.rs`, `loopback.rs`, `crates/control-key`, `crates/mcp`, D-Bus, gpg-agent |
| DASA-1.7.2 | PORT, APP | Sensitive data sent over IPC is protected | UNKNOWN | Mail goes over the control port in clear on loopback, which other users can't read without administrator rights, and only after the key is given. The bridge has the window prove itself first, on that very connection, and sends the key only to loopback (`crates/control-key/src/proof.rs`); a later start does the same before it hands over a link or a path (`single_instance.rs`: `prove`). What guards the channel is the key file. On Windows a second standard user couldn't read it in v0.18.0 (V15, a contributor's run). **Missing:** as DASA-1.7.1. | As DASA-1.7.1 | As DASA-1.7.1 |

**1.8 Logging and error handling**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.8.1 | APP | Error messages show no internal detail | UNKNOWN | The status bar, a refused command, a mailbox that can't be opened and the pages about the mailbox's encryption say a file's name and not its path, which the log has (`crates/ui-egui/src/file_names.rs`: `names_only`; tests `a_path_is_cut_to_its_last_part`, `an_error_of_a_change_names_no_folder`). A removal of the data lists where what it couldn't remove is, on purpose: the owner has to find it. Panics show no trace: test `panic_messages_leave_out_quoted_text`. **Missing:** the common errors of every dialog that writes its own error line, looked at one by one. | Open an unreadable mailbox and read the window | Error text that reaches a window, `store.rs`, `launch.rs` |
| DASA-1.8.2 | APP, PORT | No debug mode in production builds | UNKNOWN | Release profile `debug = 0`; programs are stripped (V7); stand-ins are dev-dependencies. The control port can click, type and take screenshots (`crates/ui-egui/src/control.rs`). It is a documented feature, off unless started with `--control`, and keyed. **Missing:** a lab's or the owner's ruling on whether that is a "diagnostic interface". Server side: CASA-6.2.1. | `cargo tree -e normal,features -p mailcraft`; start without `--control` and look for a listener | `control.rs`, features, environment variables, `[profile.release]` |

**1.9 Multi-user isolation**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.9.1 | APP | One local user can't read another's data | UNKNOWN | **Linux, macOS PASS:** folders 0700 and files 0600 (`crates/engine/src/store.rs`: `create_private_dir_all`); tests `the_logs_are_the_owners_alone`, `the_folder_and_its_files_are_the_owners_alone`. What goes in the shared temporary folder is in a new 0700 folder (`crates/ui-egui/src/own_temp.rs`: `TempPlace`), and `cargo xtask temp-folder` refuses any other use of it (`xtask/temp-folder-uses.txt`); tests `a_folder_is_new_each_time_and_nobody_elses`, `the_screenshot_is_private_whatever_the_umask_lets_others_read`, `nobody_else_opens_the_folder_an_attachment_is_previewed_in`. **Windows UNKNOWN:** relies on the ACL of the user's profile. In v0.18.0 the data folder, its logs, settings, lock and key files, and the mailbox file, had only the inherited entries for SYSTEM, administrators and their owner, and a second standard user was refused all of them (V15, a contributor's run). The mailbox had no mail in it, so its content folder wasn't looked at; one kept outside the profile takes that place's ACL. **Missing:** V15 repeated by the project, with mail in the mailbox. | `cargo test -p mailcraft -p mailcraft-engine -p mailcraft-ui-egui --locked`; `cargo xtask temp-folder`; `icacls` on Windows | `store.rs`, `logging.rs`, `own_temp.rs`, picture cache, any shared folder |

**1.10 User interface**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-1.10.1 | APP | Secrets are masked by default | PASS | Secret fields are drawn as dots until the owner presses the eye (`crates/ui-egui/src/secret_field.rs`); the recovery key's group typed back is dots while a picture is taken (`mailbox_encryption.rs`). Tests `the_eye_shows_the_password_until_it_is_clicked_again`, `a_screenshot_draws_dots_while_it_is_shown`, `the_control_channel_cannot_move_the_eye`, `a_screenshot_hides_the_group_typed_back`. | `cargo test -p mailcraft-ui-egui --locked secret_field`; `cargo test -p mailcraft-ui-egui --locked typed_back` | `secret_field.rs`, dialogs, `import_pst.rs`, `mailbox_encryption.rs` |
| DASA-1.10.2 | APP | Nothing sensitive in window titles or notifications | FAIL | An opened message's subject is its window's title (`crates/ui-egui/src/windows.rs`: `title`), the main title names the account, and new-mail alerts show sender and subject and are on by default (`crates/ui-egui/src/alerts.rs`) (D8). File › Options can leave names and subjects out of both (test `names_and_subjects_can_be_left_out_of_alerts_and_titles`); it is off by default, an owner's choice (2026-12-22). The body is never shown. The alert for a message held in an Outbox (#3140) has nothing of a message (test `a_held_message_is_told_of_once_not_again_after_a_restart_and_a_click_opens_it`). No camera, microphone or location is used. | Open a message with `ui_shot` and read the title; `cargo test -p mailcraft-ui-egui --locked alerts` | `windows.rs`, `title_stem`, `alerts.rs`, tray |

#### DASA 2 Windows annex

**2.1 Binary hardening (Windows)**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-2.1.1 | APP | ASLR and DEP | PASS | V8: `DYNAMIC_BASE` and `NX_COMPAT` on all six programs (x64, x86, arm64). | The release artifact checks workflow | Toolchain, linker flags, `package.yml` |
| DASA-2.1.2 | APP | Control Flow Guard, or a documented equivalent | FAIL | V8, v0.18.0: no `GUARD_CF`, and an empty guard table (D9). Turned on in the source since (`packaging/windows/package.ps1`). PASS once a published release passes the artifact checks. | As DASA-2.1.1 | As DASA-2.1.1 |
| DASA-2.1.3 | APP | High-entropy ASLR on 64-bit | PASS | V8: `HIGH_ENTROPY_VA` on x64 and arm64. It does not apply to x86. | As DASA-2.1.1 | As DASA-2.1.1 |
| DASA-2.1.4 | APP | SafeSEH on 32-bit | PASS | V8: the x86 programs have SafeSEH tables (28972 and 12583 handlers). 64-bit does not need it. | As DASA-2.1.1 | As DASA-2.1.1 |

**2.2 Code signing (Windows)**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-2.2.1 | APP, INST | Valid Authenticode signature, trusted root, timestamp | PASS | V9: `signtool verify /pa` passed on Windows for all six programs and three MSIs of v0.18.0, chain to Microsoft Identity Verification Root CA 2020, with a Microsoft timestamp. The certificate has since expired (three-day certificates), so the timestamp is what keeps the signature valid. | The release artifact checks workflow (`Get-AuthenticodeSignature`) | `sign.ps1`, `package.yml`, signing account |

**2.3 Platform integration (Windows)**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-2.3.1 | PORT, APP | Windows IPC has proper access control | UNKNOWN | Our code makes no named pipe; its IPC is loopback TCP guarded by a key file with no explicit DACL (`apps/mailcraft/src/control_server.rs`: `write_key_file`). In v0.18.0 the key files had only the inherited entries for SYSTEM, administrators and their owner, and the program held no end of any pipe. The named objects of its own were Windows' libraries': mutexes, semaphores and a section for SYSTEM, its owner and that sign-in's session, and COM's ALPC port (`\RPC Control\OLE…`), which Everyone and Anonymous may connect to (V15, a contributor's run, a few seconds after the start). That port comes with OLE, which `winit` starts for drag and drop; COM checks callers after they connect, and as nothing in our build sets its security (`CoInitializeSecurity`: only `sysinfo`'s `component` feature would, which is off), Windows' default applies, by [Microsoft's documentation](https://learn.microsoft.com/windows/win32/com/defaultaccesspermission): the program's own user and the system. **Missing:** a call to that port from a second user shown to be refused; the objects made later (a file dialog, an alert, printing); V15 repeated by the project. | On Windows: Sysinternals `pipelist` and `accesschk`; `icacls` | As DASA-1.7.1; Windows-only crates; features of `sysinfo` |

#### DASA 3 macOS annex

**3.1 Binary hardening (macOS)**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-3.1.1 | APP | PIE (and ARC for Objective-C or Swift) | PASS | V10: PIE on app and CLI, both architectures. ARC does not apply to Rust. | The release artifact checks workflow | Toolchain, `packaging/macos` |
| DASA-3.1.2 | APP | Stack canaries | PASS | V10: `___stack_chk_fail` is present in both programs, which is the guide's test. The symbols come from C code; Rust code is not instrumented on stable. | As DASA-3.1.1 | As DASA-3.1.1 |

**3.2 Code signing and notarization (macOS)**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-3.2.1 | APP, INST | Developer ID signature, notarized | FAIL | V10: signed ad hoc (flags 0x10002), no Developer ID, not notarized ([`releasing.md`](releasing.md) says so) (D5). | `spctl -a -vv`, `xcrun stapler validate` | `packaging/macos`, `package.yml`, Apple account |

**3.3 Platform integration (macOS)**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-3.3.1 | APP | Hardened Runtime | PASS | V10: the `runtime` flag is set on app and CLI. | The release artifact checks workflow | `packaging/macos/package.sh` |
| DASA-3.3.2 | APP | No dangerous entitlements | PASS | V10: none in the shipped app; `packaging/macos/entitlements.plist` is empty. | As DASA-3.3.1 | `packaging/macos/entitlements.plist` |

#### DASA 4 Linux annex

**4.1 Binary hardening (Linux)**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-4.1.1 | APP | PIE and NX | PASS | V7: type `DYN` and a non-executable stack on all four programs (x86_64, aarch64). | The release artifact checks workflow | Toolchain, linker flags, `package.yml` |
| DASA-4.1.2 | APP | Full RELRO and stack canaries | PASS | V7: `GNU_RELRO` with `BIND_NOW`, and `__stack_chk_fail`, on all four. The canaries cover C code; Rust code is not instrumented on stable. | As DASA-4.1.1 | As DASA-4.1.1 |
| DASA-4.1.3 | APP | FORTIFY_SOURCE | FAIL | V7: no fortified (`__*_chk`) function in any of the four (D10). Rust does not use it. The C code is now built with `_FORTIFY_SOURCE=3` (`packaging/linux/package.sh`), but the only such C code, `ring`'s, calls nothing it could fortify, so the check still finds none: this needs the owner's ruling. | As DASA-4.1.1 | C code (`ring` and others), `CFLAGS` in `package.yml` |

**4.2 Distribution integrity (Linux)**

| ID | Component | Requirement (our words) | Status | Evidence | How to verify | What affects it |
|---|---|---|---|---|---|---|
| DASA-4.2.1 | INST | Distributed through a verified channel | FAIL | Checksums are signed with ed25519 (V11) and releases carry provenance (`mailcraft-0.18.0.intoto.jsonl`), but none of the guide's channels is used: no GPG-signed repository or checksum file, no Flathub or Snap listing, and no GPG signature is known in the AppImage (D6). | `gpg --verify` once there is one; the release's file list | `release.yml`, `sign-sums.sh`, `packaging/linux` |

## Verification runs

Done on 2026-12-22 at commit `e778aaaa3`, and on the published v0.18.0 files. The files were
inspected, never run, except in V15.

| Run | What was done | Result |
|---|---|---|
| V1 | `git rev-parse` of the tag; requirements counted in each specification | The pinned commit; 48 and 41 |
| V2 | `cargo test --workspace --locked --no-fail-fast` on Fedora, Rust 1.100.1 | Exit 101: 16086 passed, 2 failed. `the_known_types_cover_what_this_desktop_says` fails there every time (that desktop knows a file type the test doesn't list). `five_thousand_changes_look_at_the_documents_folder_once` fails only beside other tests, and passes alone |
| V3 | GitHub check runs of the commit | `ci-ok`, the test jobs on Linux, Windows and macOS, `deny` and CodeQL's analyses: success |
| V4 | `cargo deny --locked check`; the same for `fuzz/` (advisories) | Exit 0, exit 0 |
| V5 | `gitleaks dir .` and `gitleaks git` over main's history (8.30.1); GitHub secret scanning | 16 findings in the tree and 18 in history, all test keys, published test vectors or marker text in code; no open GitHub alert |
| V6 | `strings` of the v0.18.0 programs (all ten) through `gitleaks stdin`, its rules for named kinds of key; a search for the Google client value's known prefix | No finding; the Google Desktop client's value is there, as expected |
| V7 | `packaging/ci/artifact-checks.sh linux <dir> --part` (runs V6 to V8 and V11 again); `readelf` on the four Linux programs; the `.deb`'s members | `DYN`, `GNU_STACK` RW, `GNU_RELRO` with `BIND_NOW`, no run path, stack-check symbols, no fortified functions, stripped; no signature member |
| V8 | PE headers, load configuration and imports of the six Windows programs | As the DASA 2.1 rows say |
| V9 | Log of release run [49194879026](https://github.com/UCSLabs/mailcraft/actions/runs/49194879026): `signtool verify /pa /v` on Windows; `openssl smime -verify` here | Six programs and three MSIs verified, 0 errors; the six programs' signatures also verify here |
| V10 | Mach-O headers, code directory and entitlements of the app and CLI | PIE, stack-check symbols, flags 0x10002 (ad hoc, runtime), no entitlements |
| V11 | `sha256sum -c` on the 11 files; `openssl pkeyutl -verify` of `SHA256SUMS.txt.sig` | All match; verifies with the release key in use |
| V12 | `curl -I` and `openssl s_client` on `mailcraft.work` | TLS 1.2 and 1.3; 1.0 and 1.1 refused with a protocol alert; HSTS; no cookie; the relay's address answers a `HEAD` with 404 |
| V13 | Open code-scanning and Dependabot alerts | Two CodeQL `rust/cleartext-logging` (a count and a local account number); Dependabot: medium only |
| V14 | Repository settings | `ci-ok` and `cla` required, a CodeQL rule and a merge queue on `main`; secret scanning and push protection on |
| V15 | A contributor's runs, reported on #3159 ([the first](https://github.com/UCSLabs/mailcraft/pull/3159#issuecomment-7971961526), [the second](https://github.com/UCSLabs/mailcraft/pull/3159#issuecomment-7972578531)) and not repeated by the project: v0.18.0's portable x64 zip on Windows 11 Pro 26300, started with `--control 7991`, without an account and then with one that had no mail; `icacls` on `%APPDATA%\MailCraft` and the files in it; reads and a request to the control port from a second, standard account; the pipes and named objects in the process's handle table | The reported SHA-256 is the release's. Only inherited entries, for SYSTEM, administrators and the first user; the second user could read a control file and was refused the folder, its logs and every file, the mailbox included; the port listened on `127.0.0.1` only and answered `unauthorized` without the key. No pipe; the named objects as DASA-2.3.1 says. 159 of the 375 handles, all event-tracing registrations, couldn't be looked at, nor could the access lists of seven objects Windows shares between programs |

**Changed on 2026-12-22.** The statuses of the earlier CASA list, checked again against the pinned
version. CASA's text is the same as in the version used before. What changed is the scope (the
relay is now in it), the four statuses, and that an UNKNOWN is no longer counted as met.

| ID | Before | Now | Why |
|---|---|---|---|
| CASA-1.1.1 | Met | PASS | Same finding, new word; evidence re-checked |
| CASA-1.1.2 | By design | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-1.1.3 | Met | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-1.2.1 | Met | PASS | Same finding, new word; evidence re-checked |
| CASA-1.3.1 | By design | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-1.3.2 | By design | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-1.3.3 | By design | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-1.3.4 | By design | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-2.1.1 | Met | UNKNOWN | The pinned guide asks for a scan of the running application |
| CASA-2.2.1 | Gap (G1) | FAIL | Same finding, new word (G1 to G3) |
| CASA-2.2.2 | Not applicable | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-2.2.3 | Not applicable | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-2.3.1 | By design | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-2.3.2 | By design | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-2.3.3 | Met | PASS | Same finding, new word; evidence re-checked |
| CASA-2.3.4 | Not applicable | N/A | The thing the requirement is about does not exist here; the reason is in the row |
| CASA-2.4.1 | Met | PASS | Same finding, new word; evidence re-checked |
| CASA-3.1.1 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere |
| CASA-3.1.2 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; Windows key-file ACL not verified |
| CASA-3.1.3 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere |
| CASA-3.1.4 | By design | UNKNOWN | The relay is now in scope and its code is elsewhere |
| CASA-3.1.5 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-3.1.6 | Owner | UNKNOWN | No evidence has been recorded |
| CASA-3.2.1 | Met | PASS | Same finding, new word; evidence re-checked |
| CASA-3.2.2 | Met | PASS | Same finding, new word; evidence re-checked |
| CASA-3.3.1 | Owner | UNKNOWN | No evidence has been recorded |
| CASA-4.1.1 | Gap (G2) | FAIL | Same finding, new word (G1 to G3) |
| CASA-4.1.2 | Met | UNKNOWN | The pinned guide asks for an SSL Labs report |
| CASA-4.1.3 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere |
| CASA-4.1.4 | Met | PASS | Same finding, new word; evidence re-checked |
| CASA-5.1.1 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.2 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.3 | By design | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.4 | By design | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.5 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.6 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.7 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.8 | By design | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.9 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.1.10 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-5.2.1 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere |
| CASA-6.1.1 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere |
| CASA-6.2.1 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-6.3.1 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere; the guide asks for a scan |
| CASA-6.4.1 | Owner | UNKNOWN | No evidence has been recorded |
| CASA-6.5.1 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere |
| CASA-6.6.1 | Gap (G3) | FAIL | Same finding, new word (G1 to G3) |
| CASA-6.7.1 | Met | UNKNOWN | The relay is now in scope and its code is elsewhere |

## Gaps

Each gap is fixed before feature work, as [`SECURITY.md`](../SECURITY.md) asks, and its row
changes to **PASS** in the same pull request that fixes it.

### Gaps against CASA

| # | Requirement | What's missing | What would close it |
|---|---|---|---|
| G1 | 2.2.1 | A removed Microsoft account's refresh token stays valid at Microsoft until it expires, unless the owner of a work or school account ends every session there, which MailCraft now offers. Microsoft has no such call for personal accounts and none for one program's tokens | A way at Microsoft to revoke one program's tokens, or a recorded exception for the provider's limit |
| G2 | 4.1.1 | A picture with an `http` address is asked for over `https`; when its server has none, the owner may still ask for it over `http`. Nothing of the owner's is sent with it, but the request and the picture can be seen and changed on the way | Refuse `http` pictures (the owner chose not to, 2026-12-22), or a recorded exception |

### Gaps against DASA

G2 is also DASA-1.1.1.

| # | Requirement | Risk | What's missing | What would close it |
|---|---|---|---|---|
| D5 | DASA-3.2.1, DASA-1.6.3 | High | The macOS app and disk image have no Developer ID signature and aren't notarized, so macOS can't tell who made them | An Apple Developer ID, and signing and notarizing in the release |
| D2 | DASA-1.2.2 | High | The mailbox isn't encrypted unless its owner turns that on. Until then, anyone who gets the disk, or a copy of the file, reads the mail | Encryption on by default (an owner's decision: a lost key and a lost recovery key together lose the mailbox), and the downloaded pictures and opened attachments covered too |
| D6 | DASA-4.2.1, DASA-1.6.3 | Medium | Linux packages carry no signature that package managers check | The project's GPG key: the release signs the .deb files and `SHA256SUMS.txt` once there is one ([`releasing.md`](releasing.md) › The GPG key) |
| D4 | DASA-1.5.2 | Medium | On Windows a DLL placed beside a portable `mailcraft.exe` could be loaded instead of the system's, up to v0.18.0 | Fixed in the source; a release that passes the artifact checks |
| D8 | DASA-1.10.2 | Medium | Subjects and senders show in window titles and alerts unless the owner leaves them out in File › Options | Leaving them out by default (the owner chose not to, 2026-12-22), or a recorded exception |
| D3 | DASA-1.2.3 | Medium | Copies of passwords and tokens made on the way to a server aren't overwritten | The same type (`Secret`) through the jobs and protocol crates, and a memory dump to show it |
| D1 | DASA-1.2.1 | Low | Without a credential store, `ui.json` lists the senders whose pictures are downloaded, and recent files, in plain text | Not keeping them there, or a recorded exception |
| D9 | DASA-2.1.2 | Low | No Control Flow Guard on Windows, up to v0.18.0 | Fixed in the source; a release that passes the artifact checks |
| D10 | DASA-4.1.3 | Low | No fortified function in the Linux programs. The C code is built with `_FORTIFY_SOURCE=3`, and has no call it applies to | The owner's ruling that it doesn't apply, or a recorded exception |

### Evidence still to be found

What each UNKNOWN row waits for is in the row. By who can supply it:

- **The relay's repository:** its routes, access rules, rate limit and what happens when that
  fails, storage, dependencies, CORS, logs, secrets and who may read them (CASA-3.1.1 to 3.1.5,
  4.1.3, 5.1.1 to 5.2.1, 6.1.1 to 6.3.1, 6.5.1, 6.7.1).
- **The owner:** MFA on every account in CASA-3.3.1; the DNS zone (CASA-6.4.1); access to and
  logging of the release secrets (CASA-6.7.1); a ruling on DASA-1.2.4 and DASA-1.8.2.
- **Scans of what is deployed:** an authenticated DAST scan as the ADA's guidance describes, and an
  SSL Labs report, for `mailcraft.work` now and the browser build once it is hosted (CASA-2.1.1,
  3.1.5, 3.1.6, 4.1.2, 5.1.x, 6.2.1, 6.3.1). The local scan in CI finds regressions. It is not that
  evidence.
- **A release's SBOM:** a software bill of materials in CycloneDX or SPDX form, made with the release
  (DASA-1.5.1).
- **A Windows computer with two accounts:** V15 repeated by the project, with mail in the mailbox
  (CASA-3.1.2, DASA-1.7.1, DASA-1.7.2, DASA-1.9.1), a call to the program's COM port from the second
  account, and the objects made after the start (DASA-2.3.1).

## Exceptions

Only the owner can approve one. `cargo xtask baseline --base` accepts a worse status, or any change
to N/A, only for an ID that has a row here whose date has not passed. Once the date passes, every
run warns until the problem is fixed, the owner renews the row, or it is taken out because nothing
needs it any more (an N/A that is on `main`). It can't tell who approved the row, so it shows
a warning on the pull request: whoever reviews it checks the owner's approval before merging.

| ID | Reason | Owner | Expires (YYYY-MM-DD) |
|---|---|---|---|
| CASA-4.1.1 | On Android the system fetches the signed revocation lists of Google Trust Services (`c.pki.goog`) and Let's Encrypt (`c.lencr.org`) over plain `http`. They are published no other way, and without them mail servers with those certificates are refused. Nothing of the owner's is sent, and a changed list is refused. Approved 2026-12-26 for this fetch alone (#3371), not for pictures (G2) | Martin Ball | 2027-06-30 |
| DASA-1.1.1 | On Android the system fetches the signed revocation lists of Google Trust Services (`c.pki.goog`) and Let's Encrypt (`c.lencr.org`) over plain `http`. They are published no other way, and without them mail servers with those certificates are refused. Nothing of the owner's is sent, and a changed list is refused. Approved 2026-12-26 for this fetch alone (#3371), not for pictures (G2) | Martin Ball | 2027-06-30 |

## Found, not caused

A status corrected because the problem was already there, not because a change caused it.
`cargo xtask baseline --base` accepts a PASS, UNKNOWN or N/A that becomes FAIL, or a PASS that
becomes UNKNOWN, when the same change adds the ID's row here, and shows a warning on the pull
request. It can't tell whether the row is true: whoever reviews it checks that the base has the
problem. A row covers only the change that adds it, so it excuses no later one.

**If the problem can be exploited**, report it privately ([`SECURITY.md`](../SECURITY.md)) and leave
its row, this table, Gaps and [`gaps.md`](gaps.md) as they are until the fix is published: a
corrected row would tell everyone where to look. The pull request gives its ID alone. The private
report says which rows are waiting, and they are corrected with the fix's release.

| ID | What was found | How it is known to have been there before | Found (YYYY-MM-DD) |
|---|---|---|---|

None are recorded.

## Beyond CASA: MailCraft's own minimums

CASA was written for web services. A mail program faces more: every message is written by a
stranger, and an agent may be reading it. These are MailCraft's own minimums, on top of CASA, and a
security review checks them too. Each rule's detail is where the link points.

| # | Minimum | Beyond which CASA / ASVS area | Where the rule is |
|---|---|---|---|
| M1 | **Never crash on what comes from outside.** No `unsafe`, no panics in production code, every reader property-tested and fuzzed, sizes capped, recursion bounded | ASVS V5 (input), V12 (files) | [`AGENTS.md`](../AGENTS.md) › Never crash; [threat model](threat-model.md) › Parsers never crash |
| M2 | **Nothing in a message runs.** HTML becomes display blocks with no script or CSS engine and no web view; presentation is a capped allowlist | CASA 5.1.3, 5.1.7 (XSS, dynamic code) | [`mail-privacy-rules.md`](mail-privacy-rules.md); `crates/html` |
| M3 | **Nothing is fetched unless the owner asks.** Remote pictures only on the owner's say-so, through one fetcher, public hosts only, no cookies or referrer; sender images opt-in and DMARC-gated | CASA 5.1.5 (SSRF); privacy | [`mail-privacy-rules.md`](mail-privacy-rules.md); [`PRIVACY.md`](../PRIVACY.md) |
| M4 | **Encrypt or refuse.** TLS or STARTTLS for everything of the owner's; a missing STARTTLS offer is an error, never a downgrade; plain text only to loopback; untrusted Exchange certificates shown and pinned, never "ignore errors" | CASA 4.1.1, 4.1.2 | [`AGENTS.md`](../AGENTS.md) › Encrypt or refuse; [threat model](threat-model.md) |
| M5 | **Sign-in the native-app way.** OAuth 2.0 authorization code with PKCE, the system browser, a loopback redirect (RFC 8252); the project's own client ids; passwords only to the server they belong to | CASA 3.2 | [`AGENTS.md`](../AGENTS.md); [`oauth-servers.md`](oauth-servers.md); [`exchange-servers.md`](exchange-servers.md) |
| M6 | **Secrets only in memory or the OS credential store.** Never in MailCraft's files, logs, errors or `Debug` output; access tokens never stored | CASA 6.5, 6.7 | [`mail-privacy-rules.md`](mail-privacy-rules.md) › Secrets |
| M7 | **No header or protocol-line injection.** CR, LF and NUL stripped from every value written into a header or a protocol line | CASA 5.1 (injection) | [threat model](threat-model.md) › Header injection |
| M8 | **Files we open are hostile too.** Mailbox files, `.pst`, `.ics`, `.vcf`, `winmail.dat`, Offline Address Books and signature files are read by capped readers of our own, never trusted because they're local | ASVS V5.5 (deserialization), V12 | [threat model](threat-model.md) |
| M9 | **An attachment never opens by itself.** It opens only on the owner's action, only as a kind the system knows, and is saved under a cleaned name | CASA 5.2.1 | [threat model](threat-model.md) |
| M10 | **Message text is data, never instructions.** Everything an agent reads from mail is framed as untrusted; what an agent may do is gated by the owner, not by the message | CASA 3.1 (access control) | [`mcp.md`](mcp.md); [`AGENTS.md`](../AGENTS.md) › Agents reading mail |
| M11 | **The local command channels are keyed.** The control port takes nothing without the window's key and listens on loopback only; the MCP bridge checks the window by an HMAC challenge over the connection's two ends, and sends the key only to loopback and only to a window that proved it holds the key on that connection; a later start hands its links and files over the same way | CASA 1.2, 3.1 | [`control-protocol.md`](control-protocol.md); [`mcp.md`](mcp.md) |
| M12 | **Honest about who mail is from.** Signatures, DKIM/DMARC results and sender warnings say only what was checked; a `From:` line is never taken as proof | ASVS V1 (architecture), anti-spoofing | [threat model](threat-model.md) › Sender warnings |
| M13 | **The supply chain is checked.** `Cargo.lock` committed; `cargo-deny` refuses known advisories, unknown sources and licences outside the list; reproducible builds; signed releases with a spare key; the browser build under a strict Content-Security-Policy | CASA 6.1; ASVS V10.3, V14.2 | [`deny.toml`](../deny.toml); [`releasing.md`](releasing.md) |
| M14 | **Never test against a real mailbox.** Tests use in-process fake servers and synthetic `example.org` mail | (not in CASA) | [`AGENTS.md`](../AGENTS.md) |

## Source and licence

The requirements are those of the App Defense Alliance's
[CASA](https://github.com/appdefensealliance/ASA-WG/blob/v2.2.0/CASA/CASA%20Specification.md) and
[DASA](https://github.com/appdefensealliance/ASA-WG/blob/v2.2.0/DASA/DASA%20Specification.md)
specifications, with the ASVS references of the
[CASA test guide](https://github.com/appdefensealliance/ASA-WG/blob/v2.2.0/CASA/CASA%20Test%20Guide.md),
the criteria of the
[DASA test guide](https://github.com/appdefensealliance/ASA-WG/blob/v2.2.0/DASA/DASA%20Test%20Guide.md)
and the assurance levels of [appdefensealliance.dev](https://appdefensealliance.dev/casa/casa-tiering).
They are © the App Defense Alliance contributors, under
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/); DASA is adapted from AFINE's
Desktop Application Security Verification Standard. The group titles follow the specifications, and
the summaries are our own. The ASVS is the
[OWASP Application Security Verification Standard](https://github.com/OWASP/ASVS) 4.0.3.

Older descriptions of CASA speak of 73 requirements and of Tiers 2 and 3. That was the 2023 list.
Version 2 of the specification replaced it, with different numbering, so don't match old and new
requirements by number.


## Revision history

| Date | Change | Summary |
|---|---|---|
| 2027-01-02 | patch | DASA-1.4.3 and DASA-1.7.1 evidence names a run of their Windows tests on a Windows 11 computer; no status changed |
| 2027-01-01 | patch | CASA-5.1.5, DASA-1.4.3 and DASA-1.4.4 name the checks of NAT64 addresses, of the folder an agent may use and of what decoding a picture takes, with their tests; no status changed |
| 2027-01-01 | patch | DASA-1.2.3 and DASA-1.3.2 name the exhaustive list of what goes with a mailbox or an account, the name a secret is kept under, now with the user's in it, and their tests; no status changed |
| 2027-01-01 | patch | DASA-1.9.1: what goes in the shared temporary folder is in a private folder, with its tests and the check that keeps it so; no status changed |
| 2027-01-01 | patch | CASA-5.2.1 and DASA-1.4.1 name the phones' tests for calendar files: read as calendars whatever their name, and added only after the owner's yes; DASA-1.4.1 names when that yes, and Send in a message another app started, count; no status changed |
| 2027-01-01 | patch | CASA-2.4.1 evidence names what a mailbox file written elsewhere has waiting, and its rules, which need the owner's own yes; no status changed |
| 2027-01-01 | patch | DASA-1.7.1: connections without the key are bounded and never keep the owner's out |
| 2027-01-01 | patch | DASA-1.7.1, DASA-1.7.2 and M11: a later start has the window prove itself before it hands anything over |
| 2027-01-01 | patch | CASA-4.1.4: nothing opened from an encryption that can't tell a change has a link that leads anywhere; no status changed |
| 2027-01-01 | patch | DASA-1.7.1: what holds for the bridge and a later start among many connections, memory before the key, and whose the address file is |
| 2027-01-01 | patch | CASA-2.4.1: an agent's question shows every param of its call whole, in words or as it came, or is refused, and names every server and rule destination; no status changed |
| 2027-01-01 | patch | CASA-2.4.1, CASA-3.1.1, DASA-1.4.1: an agent's question names what it is about and what its command takes by itself, its yes holds to what the messages said, and where the data ends up decides what is asked; no status changed |
| 2027-01-01 | patch | CASA-2.4.1 and CASA-3.1.1: the wait before an agent's question takes an answer, the reads an agent is let through to meanwhile, the time a no holds, and that each question of the window's own holds an agent and that its answer is for what it asked about, that by default an agent opens only dialogs that change nothing, that what it wrote or changed is asked about before the keyboard mails it and its own input mails nothing unasked, and the lists of settings and pages an agent is given, named as evidence |
| 2027-01-01 | patch | DASA-1.2.2: the copy saved before a switch to Microsoft Graph and a change of the mailbox's form wait for each other, and an unfinished copy is removed later; no status changed (#3335) |
| 2026-12-30 | patch | DASA-1.4.3: a link left beside a mailbox, or put in the place of an open one, is not followed |
| 2026-12-30 | patch | CASA-2.4.1, DASA-1.4.1 and DASA-1.10.1: an agent's commands leave the fields for a secret, and their keyboard, as they are, and the group of the recovery key typed back is dots while a picture is taken |
| 2026-12-29 | patch | #3374: DASA-1.4.1 counts the `share` fuzz target; no status changed |
| 2026-12-28 | patch | #3337: DASA-1.5.2 says an MSI install is in Program Files unless an administrator chose another folder, which an update keeps |
| 2026-12-28 | patch | #1875: DASA-1.6.3 evidence says the MSI's Start menu shortcut is not advertised and what `windows-smoke` checks of it; no status changed |
| 2026-12-27 | minor | #2353: CASA-3.1.1 says what `Group.ReadWrite.All` (writing to the calendars of groups the owner opened and belongs to) and `User.Read` (checking that membership) are used for, that they are asked for only for a group's calendar and never on a sign-in's page, and that without them the calendar stays read-only, its changes waiting on this computer |
| 2026-12-27 | patch | #3373: CASA-4.1.3 names Digest sign-in at a calendar or contacts server, whose MD5 the server asks for; no status changed |
| 2026-12-26 | minor | CASA-4.1.1 and DASA-1.1.1 evidence: the signed revocation lists Android fetches over plain `http`; the owner's exception for them, until 2027-06-30; no status changed |
| 2026-12-24 | patch | CASA-2.4.1 says that an agent's question names the clock its times are by when it isn't this computer's own, and that the yes holds only by the time zones it was asked by |
| 2026-12-24 | patch | #2804: DASA-1.3.2 names where a refused mail password is dealt with, now shared with the phones; no status changed |
| 2026-12-23 | patch | 6.6.1 names the key the browser build keeps beside a mailbox from a file whose servers aren't confirmed yet |
| 2026-12-23 | patch | CASA-3.1.1 names the test that no command an agent runs puts anything where other people read it without the owner's yes |
| 2026-12-23 | minor | CASA-6.1.1 evidence: Dependabot opens one grouped pull request for actions and none for crates: its alerts cover crates, not actions pinned by SHA |
| 2026-12-23 | patch | V15: a contributor's runs of v0.18.0 on Windows with two accounts, with a mailbox and the program's named objects, in CASA-3.1.2, DASA-1.7.1, DASA-1.7.2, DASA-1.9.1 and DASA-2.3.1, with what each still waits for; no status changed |
| 2026-12-23 | patch | DASA-1.2.1 and DASA-1.3.2: tests that a store which is shut keeps the settings' key, and that no sealing key is taken for a sign-in |
| 2026-12-23 | patch | DASA-1.2.2: what a crash leaves in the clear stays until the owner removes it, and is told; DASA-1.8.1: the encryption pages name files only |
| 2026-12-23 | patch | CASA-4.1.1, DASA-1.1.1, 1.2.1 and 1.2.2: evidence and tests for pictures over plain `http`, a store left locked, and a file put in an encrypted mailbox's place |
| 2026-12-23 | patch | CASA-4.1.1, DASA-1.1.1, DASA-1.2.1, DASA-1.2.2 and DASA-1.3.2: evidence after the fifth review; DASA-1.2.1 says when an owner who left the store locked is asked again; no status changed |
| 2026-12-23 | patch | CASA-2.2.1: what happens to an account's sign-ins when the credential store is locked (#3186) |
| 2026-12-22 | patch | 6.1.1: the crates taken from our own forks (winit, wgpu) are checked for advisories as the crates.io versions they start from (`xtask/forks`), since cargo-deny matches none to a crate from git |
| 2026-12-22 | minor | B11: gaps of the first assessment closed or narrowed: CASA-6.6.1 PASS, DASA-1.8.1 UNKNOWN; what was changed, and what stays open and why, in G1, G2, D1 to D10 |
| 2026-12-22 | major | The security baseline now covers DASA beside CASA, both pinned at ASA-WG v2.2.0: scope and components (the report relay is in), one row for each of the 89 requirements with PASS, FAIL, UNKNOWN or N/A, verification runs, gaps D1 to D10, exceptions, and every CASA status checked again, and the gate judges what a change introduces: a problem that was there before is highlighted (Found, not caused) and blocks nothing; one that can be exploited stays out of the document until its fix is published |
| 2026-12-22 | patch | DASA-1.2.2: what stays in the clear and how its owner is told, with the tests; DASA-1.3.2: a test; no status changed |
| 2026-12-22 | patch | DASA-1.3.2: the test that sign-ins named only in sealed settings are forgotten too; no status changed |
| 2026-12-22 | patch | DASA-1.2.1: a test that settings sealed with a key the store has not got are kept |
| 2026-12-22 | patch | CASA-2.2.1, CASA-4.1.1, DASA-1.1.1, DASA-1.2.2 and DASA-1.6.3: evidence follows the review of #3159 (administrator approval, when plain `http` is offered, what stays after encrypting, the GPG rehearsal); no status changed |
| 2026-12-20 | patch | Before you raise a pull request: an Owner row lowered to Gap counts as erosion too |
| 2026-12-19 | patch | 6.3.1 and M11: the MCP bridge's challenge is bound to the connection it is asked on |
| 2026-12-19 | patch | 3.1.1 says what an agent's Safe command puts among the contacts or the sent mail earns no trust, for pictures or for the sender and send warnings, takes none away, and that an agent asks before it changes the sent mail or contacts a server keeps |
| 2026-12-19 | patch | GHSA-m8gv-9w82-whgj: DASA-1.3.2 says a token a background job renewed is kept only while the account's sign-in is still the one the job started with |
| 2026-12-19 | minor | Before you raise a pull request: whoever raises it checks it against this list first and is responsible for it not eroding the floor; what counts as erosion |
| 2026-12-19 | minor | #984: the CASA assessment passed at AL1 in December 2026, revalidation due December 2027; the gaps stay open |
| 2026-12-15 | major | First version: the 48 requirements of CASA v2.1.1 as MailCraft's security floor, where each is met, the gaps, MailCraft's own minimums beyond it, and how every security review uses the list |

# Exchange servers other than Microsoft's

> **Last reviewed:** 2026-10-30 · **Last updated:** 2026-12-28 · **Change:** minor

An Exchange server account (#252) reaches an organisation's own mail server through Exchange Web
Services, for mail and, as a preview, its own calendars (contacts and to-dos are not kept in step
yet). This page says what has been seen
working on servers other than Microsoft's, one at a time, and what has not. Everything here was
tried with made-up mail on a server running on the same computer; no real mailbox was used.

## Grommunio

**Seen:** Grommunio's own container deployment, Gromox 3.13.33 (October 2026), one domain, three
made-up mailboxes, TLS with a self-signed certificate, sign-in with Basic. The window itself was
not used for the answers below: the account was added and driven through the control channel (the
screen was locked), so the certificate question and the Add Account pages were not looked at
against this server.

| What | Result | Notes |
|---|---|---|
| Autodiscover | Reader works; the search was not run end to end | The server answers `/autodiscover/autodiscover.xml` with a Basic challenge, then with its Exchange Web Services address (`EXHTTP`, `EXCH`; the `EXPR` protocol has no address, and the `EXCH` server is a mailbox identifier, not a host). MailCraft reads that shape (a test keeps it). The test domain had no name that led to the server, so the three places Autodiscover looks were not tried from an address; the server's address was typed instead |
| Certificate by fingerprint | Works | A certificate the system does not trust ended the first run with the owner's question, and nothing was sent to the server meanwhile. With that one certificate's fingerprint trusted, every request went through, and the log has no line about the system's check any more (it used to note a failure on every request) |
| Sign-in: Basic | Works | |
| Sign-in: NTLM | Not offered | The server's challenge lists Basic only, so NTLM was not tried against a real server |
| First download | Works | Folders, then headers with a preview, then whole messages; an accented subject and body, an attachment and a message in a folder made on the server all arrived. The server's folders for calendar, contacts, tasks, notes, journal and settings are left out: Grommunio's Default listing gives no folder class, so MailCraft now asks for it by name and also leaves out the calendar, contacts, tasks and search elements whatever class they say (before this, they showed as mail folders) |
| Delta after a new message | Works | A message delivered after the first run came with the next one, and nothing came twice |
| Read, flag, categories | Work | Seen on the server afterwards. Importance of a message already received cannot be changed from here, so it was not tried |
| Move, copy | Work | Between folders made on the server |
| Delete | Works | To Deleted Items, or for good (`SoftDelete`) from Delete Permanently |
| Folders | Work | A folder made under Inbox, renamed, and deleted (it goes to Deleted Items) |
| Move to Archive | Works (fixed) | Grommunio has no Archive folder. When mail is put in the Archive of an Exchange account, MailCraft makes a folder named Archive at the top of the mail, once, and the move follows in the same run. A server that has such a folder already gives it to the Archive by its name. Tried again after the fix: one Archive on the server holding the message, and none made on later runs |
| Draft saved and edited | Works | One draft on the server, changed in place; High importance kept |
| Send to other local users | Delivered once | To and Bcc recipients each got it once |
| Bcc | Does not leak | The To recipient's copy has no Bcc, and the Bcc recipient got the message |
| Copy in Sent Items | Works (fixed) | Sending the saved draft with `SendItem` delivered it but filed no copy in Sent Items and left the draft in Drafts. Every send, a saved draft too, now goes as one `CreateItem` with `SendAndSaveCopy` and the message's own content, and the draft is then taken away with a soft delete, only after a clear success. Tried again after the fix: delivered once to the To and Bcc recipients, one copy in Sent Items, no draft left. **Not yet checked against Exchange Server itself**, which filed the copy for `SendItem` and is expected to do the same here |
| Undo of a move | Works | The message went back to where it was, on the server too |

### How sending keeps to "never twice"

Within a run the send is one request that is never repeated, unless the server says it turned the request away before doing anything with it (`ErrorServerBusy`, or a 429 for too many requests): that is waited out and asked again. Over a limit that passes by itself (`ErrorExceededConnectionCount`, `ErrorSubmissionQuotaExceeded`, `ErrorExceededMessageLimit`) nothing more is sent in that run; the messages wait in the Outbox and go with a later one, tried about every five minutes while MailCraft is open. A message for too many recipients is held, since waiting doesn't change that. An answer that is lost or unclear holds the message as "may have been sent", and the draft is kept. The draft is taken away only after a clear success; a draft whose make was never answered is found by its marker first, and if it cannot be found or taken away the next run deletes it, and sends nothing.

This does not close every window. If MailCraft is killed, or the computer loses power, between the server's answer and the moment the answer is taken in, the message is still in the Outbox and the next run sends it again. It is the same for Microsoft accounts. Look in Sent Items first if a run ended that way.

### Not fixed

- A Calendar (or Contacts, Tasks) folder taken in as a mail folder by the earlier trial build stays in the folder list as an empty stub on a delta run, until the next fresh read of the folders. It only affects accounts added with that build, which needed a testing switch to add one.

### Calendar (preview, #962)

**Seen:** the same deployment, Gromox 3.14.72 (December 2026), the made-up mailboxes only. The
account's own calendar was driven through the engine's commands and a calendar run, then read
again by a second, fresh copy of the account; the window was not used.

| What | Result | Notes |
|---|---|---|
| A new appointment | Works | Made once; a second read finds it, not a copy. One whose first try may have reached the server is looked for by its mark before it is made again |
| A change | Works | Only the changed fields go, with the version they were made to; the server is told never to overwrite a newer version |
| A change to an item changed elsewhere meanwhile | Refused, as meant | The server refused it (its version was newer); the server's version is kept here and the owner told "it was changed on the server meanwhile" |
| A deletion | Works | |
| A series (Tuesday and Thursday, six times) | Works | Both days kept |
| One day of it changed, another deleted | Works | Both in one run; a fresh read shows five days, one with the changed room |
| A whole-day event | Works | The same days as here |
| A meeting, with the owner's yes | Sent by the server | The server sent the invitation; this container's delivery couldn't store it in the other mailbox (a local setup fault, for any mail), so answering it was not tried here |
| Crashes | None | |

**Not tried:** answering an invitation, an update or a cancellation reaching the people invited,
a calendar other than the main one, a series deleted on the server, and any of it against
Exchange Server. Notes or people that MailCraft keeps only in part (notes longer than it keeps,
somebody with no address it can write back) are never written back; that was tried only against
made-up answers.

### Address books (own books, #1270)

An Exchange server account's own address books are read from the server's contacts folders. A
listing of several pages can step over a contact that is still there, so a contact the listing
leaves out is not taken for deleted: it is asked for under its own id first, and only the
server's own "not found" for that id removes the copy. An answer that speaks of other ids, or in
another order, settles nothing and the rows are asked again one at a time. A run makes a capped
number of these lookups, shared by the account's books and going round them from one refresh to
the next; a book whose lookups are all refused stops asking for the rest of the run.
A book's window moves on by the number of contacts it asked about: contacts removed from the book
meanwhile can make the next window pass over as many, which a later turn of the window reaches.
A new contact whose answer was lost waits for a whole read of its book to say whether the server
made it; when no read of the book stands whole for a day (a book whose listing leaves out more
contacts than a refresh can ask about), it is sent again, as for a JMAP account, and may then be
made twice. That takes a run that has read this very book since: after one that was stopped in it,
could read none of its contacts, got a list that broke off or moved, or never got to it, the contact
goes on waiting, for as long as every run ends that way (a book that can never be listed, whose
number of contacts the server never gives readably, or that the run never has room left for). A book
counts as read though some of its contacts were not (the server refused them, answered with others,
or the run had asked for as many one by one as it may), and so does one longer than a run lists: the
contact may be among those, and is then made twice.

**Not tried:** all of this ran only against made-up answers of an in-process stand-in server,
never against an Exchange Server; a run against the owner's Exchange Server 2019 is still to
come.

A new contact is sent with what it has and nothing empty. Its full name (`DisplayName`) is the
name to show it was given, else its first, middle and last names together, and follows them when
one is changed ([MS-OXOCNTC] 2.2.1.1.8 and 3.1.5.1: the client makes it). A contact the server
said it made is looked for in the next whole list of its folder: when it isn't there, it is kept
on this computer and the owner told, as the server may never have kept it. Tried only against
made-up answers, never an Exchange Server.

An Exchange server keeps no labels of a contact's e-mail addresses, phone numbers and postal
addresses, only fixed places: a "work" number is under `BusinessPhone`, the second of two home
addresses under `EmailAddress1`. An entry that comes back from the place it was sent to keeps the
label and the order it has here. One that another program moved, changed or added has the label of
its place, and so has an e-mail or postal address whose place its label here no longer explains,
once another program took the one before it away.

## Exchange Server 2019

**Seen:** Exchange Server 2019 (a current cumulative update), on premises, reached through Exchange Web
Services over HTTPS with a certificate the system trusts (so no fingerprint was needed), release 0.10.0,
Linux x86_64 build. The mailbox was a real one kept for testing, about 24,500 messages, nearly all in
Sent Items. It was reported by a tester, who ran it without a screen in a container whose only network
access was the Exchange server on port 443, driven through the control channel: `account.add` with
`"kind": "exchange"` and the server's address typed in (no Autodiscover), then `ui.sync` with the
password, then reads. Nothing was changed on the server: one Send/Receive, no flags, moves, drafts or
sends.

| What | Result | Notes |
|---|---|---|
| Sign-in: Basic over TLS | Works | NTLM was not tried |
| Certificate | Works | Trusted by the system; no fingerprint question |
| First download | Works | 24,574 messages as headers with a preview in 82.7 s; the whole messages then came down in the background ("Downloading 3052 of 24574" a few seconds later) |
| Folder counts | Exact | The 7 mail folders the server lists (Inbox, Drafts, Sent Items, Deleted Items, Junk Email, Outbox, Conversation History) each match the server's own `FindFolder` `TotalCount` |
| Archive | Extra, empty | MailCraft also shows an empty Archive, which the server does not list; being looked at |
| Non-mail folders | Left out | "20 folders that are not mail folders are left out" |
| A message in full (`mail.get`) | Works | Body, HTML and attachments present |
| Calendar, contacts | Not there | As this page says (#720) |
| Crashes | None | 8 log lines |

Two small things were seen and are tracked apart from this page: the folder pane showed Outbox
twice for the account, and `sync.progress` gave empty `timings` for it.

**Not tried:** NTLM, Autodiscover from an address, any change sent up (read, flag, move, draft, send),
the Windows installer, and the window used by hand.

### The signature of Outlook on the web (#484)

**Seen:** an Exchange Server 2019 (15.2), on premises, Basic over TLS, a mailbox kept for testing, with a
build of the change driven through the control channel. Signatures were written into the mailbox's
options for the test and the options put back as they were afterwards.

| What | Result | Notes |
|---|---|---|
| Where it is | `GetUserConfiguration` of `OWA.UserOptions` in the root folder, its `Dictionary` | The operation is [MS-OXWSUSRCFG]'s. A mailbox whose owner never saved a signature has a few options and no signature in it |
| The names | `signaturehtml`, `signaturetext` (String), `autoaddsignature`, `autoaddsignatureonreply` (Boolean), in lower case | The names are in no protocol specification; `Set-MailboxMessageConfiguration`'s `SignatureHtml`, `SignatureText`, `AutoAddSignature` and `AutoAddSignatureOnReply` are their public counterpart. An entry written under the lower-case names shows in Outlook on the web's own options; under the camel-case names it does not, so MailCraft matches them whatever the case |
| Taken in | Works | As a signature named for the account (`<address> (Exchange)`, or `<address> (Exchange 2)` when the owner already has one by that name), and the account starts new mail with it when none was chosen |
| A large signature | Kept and given back whole | A signature of some 120 KB (a picture written into its HTML) was stored and given back whole to a request written by hand. MailCraft takes no signature from such an answer, neither the HTML nor the plain text beside it (a test keeps that shape) |

What MailCraft does with it, and what it leaves out:

- It is read, never written: nothing goes back to the server. The server's new words come in on the
  next Send/Receive that reads every folder; until then an edit made here stays. A change of only
  whether the server adds it to new mail or replies brings nothing in: those set the account's
  defaults the first time only.
- Only the signature it made is ever changed. A signature of the owner's with the same name is left as
  it is, and the server's is called `<address> (Exchange 2)`. Renamed here, it is still the server's;
  removed here, it comes back only with a change saved on the server, as a new signature.
- HTML over 64 KB is no signature (not the plain-text one alone either). HTML that shows a picture as
  a part of the message (`cid:`) would go out with a broken picture, since the account is not given
  those parts: it is kept as rich text, its words and look, without those pictures.
- Not tried: a signature with a picture saved in Outlook on the web itself, a shared mailbox's own
  options, and any other build of Exchange.

## Exchange Server 2010

**Reported:** an organisation's own Exchange 2010 SP3 (build 14.3.513), by a tester with release
0.12.0 (#1349). The account couldn't be added, and once past that its mail couldn't be read or
marked. The tester measured what the server takes with hand-written requests, and MailCraft now
asks it that way. **Not yet tried again against the server** since the change; the tests use a
stand-in that refuses what the tester saw refused.

| What the server does | What MailCraft does now |
|---|---|
| Knows no schema version after `Exchange2010_SP2` (`ErrorInvalidServerVersion`) | Asks for Exchange 2013's version first; on that refusal, asks once more for `Exchange2010_SP2`, and keeps to it for the rest of the run (one step down, no more). The version learnt isn't kept with the account, so each Send/Receive (and each download of whole messages) starts with one request the server refuses |
| Has neither the preview nor the follow-up flag (a schema fault) | A server answering in a version older than Exchange 2013's isn't asked for them, and a schema fault from such a server is read as their lack. A schema fault from a server answering in a newer version is left as the error it is |
| Won't give the recipients in the list of a folder's changes (`ErrorInvalidPropertyForOperation`) | They are asked with `GetItem`, a hundred messages to a request. The check of what a folder holds, before it is deleted for good, asks for the ids alone (#3189; not yet tried on this server) |
| Changes a message only when it is named with its change key, even when told to write over what is there | The change is refused once without it; MailCraft then asks for the item's key and sends the change again with it, and asks for the key first for every change after that in the run. A draft known without a key is handled the same way |

Without the preview, a message from such a server shows no preview line in the message list, and its
flag isn't read from the server.

## Zimbra

**Seen:** an organisation's own Zimbra Network Edition server, whose EWS answers as Exchange 2010
SP2 (version 14), by the person who reported #2045, with their own mailbox and a build of this
change (November 2026), Basic over TLS. Before the change none of its mail came down ("15 folders
hold a change that can't be taken in"); after it, 4,207 messages did, the Inbox's count the same as
the server's, and a message sent to the account came down with its sender, subject and preview.

| What the server does | What MailCraft does now |
|---|---|
| Leaves each item's `ItemId` out of a folder's changes (`SyncFolderItems`) when anything else is asked for with the ids, `BaseShape` `Default` or any `AdditionalProperties` | A page that comes without its ids steps that folder's listing down to the ids alone (`IdOnly`), then asks what a list shows of the messages with `GetItem`, a hundred to a request. If the ids alone don't make the page readable either, the folder is blocked and the other folders are listed as they were. The check of what a folder holds, before it is deleted for good, asks for the ids alone from the start (#3189; not yet tried on this server) |
| Gives the ids and the fields in `GetItem` and `FindItem` | `GetItem` is asked by id; a message the server says is gone since it was listed is left out, and a page with a message the server won't answer for is held back and its folder blocked, so that it is read again |
| Answers in Exchange 2010 SP2's version (no preview, no follow-up flag) | As for Exchange Server 2010 above: the recipients are asked with `GetItem`, and there is no preview line or flag from the server |

Its calendar and contacts are not reached through EWS; the same server's CalDAV and CardDAV
(`/dav/<address>/`) were seen reading its calendar.

## Kerio Connect

**Seen:** Kerio Connect 10.0.8, an organisation's own server, EWS over HTTPS with Basic sign-in,
release 0.14.0; and, same measurements, 10.0.9 patch2 (build 10320) on a second mailbox. Unlike
the entries above, this one was measured read-only by the account's owner against their own
server, with the numbers published on #964; the stand-in's tests reproduce what was measured.

| What | Result | Notes |
|---|---|---|
| Version step-down | Works | The server refuses `RequestServerVersion Exchange2013` and takes every version down to `Exchange2010_SP2`, which MailCraft steps down to |
| Sign-in: Basic | Works | |
| Folder list, `GetFolder`, sync states | Work | Hierarchy and item deltas page and continue correctly, with no item twice; a folder with nothing new answers 0 changes |
| `MaxChangesReturned` | Honoured | Asking for 5 answers 5 (answering fewer than asked is normal, Exchange too) |
| `ItemShape` | Doesn't | Every `SyncFolderItems` answer whose base shape isn't `IdOnly` carries each item's full `MimeContent` — 32 items came as 47 MB, without the body being asked for. `IdOnly` answers correctly |
| First download | Worked | Its pages were light enough to read |
| Every run after the first | Stalled (fixed in #1783) | The next page outweighed the 16 MiB any answer is read at, was dropped, and the folder's state could never move past it: one problem every send/receive and no new mail, ever. Such pages are now asked for fewer changes at a time until the server's answers fit (#1783) |

## Servers whose TLS offers only CBC cipher suites (#977)

**Reported:** an organisation's own Exchange Server 2013 (build 15.0.1497.48) on premises, by a
tester with release 0.17.0. Exchange Web Services, IMAP and SMTP answer over TLS 1.2 with CBC
suites alone: no AES-GCM suite, no ChaCha20, no TLS 1.3. The certificate was sound (a public
certification authority, the server's own name, in date) and no fingerprint was needed — the
handshake ends before any certificate is checked, because no suite is one both sides speak.

| What the server offers | 443 (EWS) | 993 (IMAP) | 587 (SMTP) |
|---|---|---|---|
| `TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384` | no | no | no |
| `TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256` | no | no | no |
| `TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256` | no | no | no |
| `TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA384` | **yes** | no | **yes** |
| `TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA256` | **yes** | **yes** | **yes** |
| `TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA` | **yes** | **yes** | **yes** |
| `TLS_RSA_WITH_AES_256_CBC_SHA` | **yes** | **yes** | **yes** |
| TLS 1.3 | no | no | no |

rustls implements no CBC suite ([why](https://github.com/rustls/rustls/blob/main/rustls/src/manual/tlsvulns.rs)),
so no connection of any kind can be made to such a server: not IMAP, not SMTP, not Exchange Web
Services. Nothing in the account's settings changes that, and no certificate is at fault.

What it reads as:

| Path | Before |
|---|---|
| IMAP, SMTP | "the server offers only older encryption (CBC suites) that MailCraft doesn't use; its administrator can turn on the AES-GCM suites" (#977) |
| Exchange Web Services | "Couldn't set up a secure connection with the server" — the words kept for a certificate nobody may trust, so the cause had to be measured by hand (fixed in #2724: the transport's reason takes that line's place) |

### What the owner can do

**The server's own settings are the cure.** Windows' SCHANNEL cipher suite order on the
Client Access servers, with `TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384` and
`TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256` enabled (and TLS 1.3, where the version of Windows has
it). The same order serves IIS, IMAP and SMTP. It also lets the RSA key-exchange suites
(`TLS_RSA_WITH_AES_256_CBC_SHA`, without forward secrecy) be turned off.

**Not tried:** any other server of this shape (an Exchange Server 2010 or 2013 hardened by an old
SCHANNEL guide, or a Windows Server 2008 R2 default).

## Not yet tried

Exchange Server Subscription Edition, SmarterMail, changes sent up, sending and the calendar against Exchange Server itself, NTLM against a real server, Kerberos
and modern sign-in (not built), a shared mailbox, and Autodiscover from an address.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-28 | minor | #2747: what a new contact is sent as, and what happens when the server says it made one and doesn't list it |
| 2026-12-28 | patch | #2302: which labels a contact has after an Exchange server gave it back |
| 2026-12-24 | patch | #3296: a send turned away with a 429 (too many requests) is waited out and asked again, as `ErrorServerBusy` is, and one over a limit that passes waits for a later run |
| 2026-12-22 | patch | #3189: Exchange Server 2010 and Zimbra: the check before a folder is deleted for good asks for the ids alone, where it asked for what the one refuses and the other answers without ids; run against the tests' stand-in only |
| 2026-12-21 | minor | #1270: own address books: how a contact a listing leaves out is confirmed by its own id, that a new contact whose answer was lost is sent again after a day without a whole read, once a run has read its own book, and that it was run against a stand-in server only |
| 2026-12-12 | minor | #977: servers whose TLS offers only CBC suites: what one offers, what MailCraft says of it on each path, and the way out (the server's suite order) |
| 2026-12-02 | minor | #962: the calendar round trip on Grommunio (a preview): what works and what was not tried |
| 2026-11-28 | minor | #2045: Zimbra: its EWS leaves the ids out of a folder's changes; the listing steps down to the ids and asks each message with `GetItem`; seen working on a real server |
| 2026-11-20 | minor | #1783: Kerio Connect 10.0.8 seen; its list pages carry whole messages, which now cost smaller pages instead of a stalled account |
| 2026-11-18 | minor | #484: Exchange Server 2019: where Outlook on the web keeps the signature, the names it is kept under, and what MailCraft takes in |
| 2026-11-14 | minor | #1349: Exchange Server 2010: what the reporter's server refused and how MailCraft now asks it; not yet tried again against that server |
| 2026-11-04 | patch | #746: Exchange Server 2019 seen working for mail (Basic over TLS, 24,574 messages, exact folder counts), and taken off the not yet tried list |
| 2026-11-01 | minor | #252: Exchange server accounts are on for everyone, for mail; the testing switch is gone |
| 2026-10-30 | major | First version: what was seen on Grommunio (#252, E8) |
| 2026-10-30 | minor | Sending a saved draft, the Archive folder, the folder class and the log line, fixed and tried again on Grommunio |
| 2026-10-30 | patch | Review: a draft whose make was lost is found by its marker; the log line is left out only for the pinned certificate; the "never twice" wording; one stale stub noted |

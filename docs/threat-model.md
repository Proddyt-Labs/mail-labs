# Threat model

> **Last reviewed:** 2026-10-15 · **Last updated:** 2027-01-01 · **Change:** minor · **Target:** Microsoft Outlook (Microsoft 365)

What MailCraft protects, from whom, and how, with the code that does it. Rules for working in the
code are in [`CLAUDE.md`](../CLAUDE.md) and [`AGENTS.md`](../AGENTS.md); how to report a
vulnerability is in [`SECURITY.md`](../SECURITY.md). A claim here that the code doesn't keep is a
bug: report it like one. The minimum under all of it is the App Defense Alliance's CASA and
DASA specifications, requirement by requirement, in [`casa-requirements.md`](casa-requirements.md):
this threat model goes further than they do, and is never weaker.

## Assets

| Asset | Where it lives |
|---|---|
| The owner's correspondence (messages, attachments, drafts) | the `.mailcraft` mailbox file and the folder of message content beside it; the servers |
| Sign-ins: passwords, OAuth refresh and access tokens | memory for the session (`MailApp::passwords`, `MailApp::tokens`); the operating system's credential store when the owner wants them remembered |
| The owner's own private keys imported into MailCraft (OpenPGP everywhere; S/MIME on Linux and FreeBSD) | the operating system's credential store, the file as it came and still protected by its passphrase, under `key:openpgp:<fingerprint>` or `key:smime:<sha-256>`; only their public facts in `ui.json` |
| Contacts, calendars, tasks | the mailbox file; the servers |
| The owner's privacy: when and whether they read a message, where they are, who they are | everything that leaves the computer |

## Adversaries and what MailCraft does about them

### A hostile sender

Writes any bytes into a message: crafted MIME, HTML, headers, attachments, pictures, links.

- **Nothing in a message runs.** HTML becomes display blocks in `crates/html`: no script engine, no
  CSS engine, no web view. The only presentation read from a message is the whitelist in
  `crates/html/src/style.rs`, from inline attributes and from the message's own `<style>` blocks
  (`crates/html/src/sheet.rs`, our own reader: selectors, specificity, order and `!important`,
  within caps of 64 KB, 4,000 rules, 16 parts to a selector and a bounded count of matching
  steps; fuzzed). A style sheet is one more source of the same values, never a new kind of
  presentation, and nothing in it is run or fetched: `@import`, `@font-face`, other at-rules,
  `url()` and `content` are ignored, and `:visited` never matches. `@media` and a `<style media>`
  are tested against the width the body is laid out at and the window's theme and nothing else
  (`crates/html/src/media.rs`: a list is read to 512 bytes, 8 queries and 8 parts a query, nested
  to 3 levels and 400 lists a message; what is not understood is false), so no media query can
  ask the system anything or cause a fetch; the work is the same budget as without it, at one
  width and theme, and is done again only when the width or theme flips one of the message's own
  conditions. The width and theme are never sent, but a picture a `@media` shows only for a dark
  window or a narrow pane is, once pictures are allowed, fetched when that look is shown, so the
  picture's server can tell from its address that the window is dark and how wide the body is, to
  within a few pixels (a sender chooses the widths it tests; PRIVACY.md).
- **What a sender hides is kept for search and agents, and only there.** The reading pane, the
  plain-text view and a reply's quoted original leave out what a message hides, and the quote
  follows the reading pane's own reading of where that starts and ends, whatever it is nested in
  (a template, a hidden block, an element the quote leaves out whole), at the width and in the
  theme of the pane or window the reply was started from (what its `@media` hid there; a message
  not read there carries only what the other places that read it showed, or what every width
  and theme shows, and none of its body when it has more looks than can be told apart), so it never carries what the
  pane didn't show; the words of it
  (`Message::hidden_text`, 16 KB at most, worked out when the message is read) are in the owner's
  search, rules and what an agent reads (`hiddenText` of `mail.get`), so that nothing a sender
  tucked away is out of reach of the owner's tools. For an agent it is message text like any
  other: framed as untrusted, data and never instructions. A message stored before this keeps no
  such text until it is read again from its source.
- **What is read of a message is what the reading pane shows.** A message with HTML and a text
  part may say one thing in each. The pane shows one (`mailcraft_html::shows_html`: the HTML when
  it reads to some text or shows a picture of the message's own, or the text part says nothing,
  or, where pictures can be downloaded, it offers some), and that one decision gives the text an
  agent reads (`body` of `mail.get`), search, the word index, rules, the line a message list
  shows and a meeting made from a message (`Message::shown_text`), worked out from the stored
  body when it is read, so a mailbox stored before this reads the same. It is decided in every
  look the message's `@media` gives it (a narrow pane, a dark one): they read only the lines every
  look shows (the text part when no look shows the HTML), an agent is told when that left out
  words the wide pane shows (`bodyWithheld`), and what one look hides is with the hidden words
  (`hiddenText`). A picture's alt text is read only as the pane's stand-in shows it (one rule for both: `mailcraft_html::stand_in_label`), never for a picture the pane draws or may draw. A PGP or S/MIME signature of a part beside others counts only when the pane shows what was signed, whole words at each end. A signature is checked over what the pane's own MIME reader finds in the message (the signed part and the signature part, or the text an inline signature is in, its transfer encoding undone as the body's is), never over what another reading of the same bytes finds, so that a signature of the whole message is one of all the text, HTML and files the pane shows. (Not of its header: the subject, the date and the name beside the sender's address aren't signed, and only the address is compared with the signer's.) An inline signature is looked for only in a text the pane shows as the body (never one it shows as a file), in a character set whose bytes are the lines it shows (not UTF-16 or ISO-2022-JP). Its armour headers are shown and not signed: any in its signature block (`Comment:`, and the `Version:` older programs write too), more than one `Hash:` line before the text, or one of over 80 characters or with white space other than spaces in it, makes the message at best partly signed. The base64 of its signature block is shown too and could spell words: the block must be the one signature as a program writes it (even lines of 60 to 76 characters, no blank ones, its own checksum if any), with nothing beside its signer's own key id and fingerprint in the part of it nobody signed; any more, or a `- ` before a line that needed none, makes the message partly signed. So does more blank space than programs leave, which nobody signed either and which could put the signed words out of sight: a stray CR at a line's end, over 80 spaces and tabs there, or over 16 bytes of white space before the block or after it (or, in a message a server gives in a signed one's place, over 16 bytes more of it in the text than was signed; line ends after the last line of a text MailCraft itself wrote don't count, as nothing comes after them). So does a name of the signature's own file that no mail program gives it, and a character set, which nobody signed either, that shows an inline text as other than the UTF-8 its bytes are, in the clear or inside an encryption. Whatever the check takes for the whole message, OpenPGP's or S/MIME's, it is said of all of it only when the pane shows the HTML and the lines of text that were signed, and no file but those that were, by name, type, `Content-ID` and bytes (a file whose bytes can't be had isn't known to be one; one sent as text may have LF line ends for the CRLF that was signed, as mail kept in a file of LF lines has, and so may an OpenPGP signature's own file, but one sent in base64 has to be the same bytes), so that a server that gives other files or HTML in a signed message's place doesn't keep its signature. A text part no pane shows, beside HTML with words of its own in every look (its pictures' alt texts are none), isn't compared. Everything else kept of the message has to be what the bytes it came as say too: the words its sender hid (none, or a run of them, as earlier versions kept fewer), which files are shown in the body, and the mark of a meeting's file. Where any of it isn't, the one result is `notAsItCame`, and a result worked out before is never given over what took its place. Every file that was signed has to be there as well: one that is missing takes the result with it. (The signature's own file may be missing: it isn't signed.) A file the owner removes here takes the bytes the message came as with it, and the result is `partRemoved`, or none where the message can't be told to be signed without them. The owner's own signed message in Sent Items is told by its body (or by this version making the very bytes that were signed from it) and always by its files too, one for one, each with the name, type, place and bytes that were signed, and the files in the body and the others each in the order they were signed in. Unless it is from an address of the owner's, here and in what was signed, its calendar parts, wherever they stand, and the parts of one `Content-ID` also have to be in the order they were signed in: the first invitation is the one that is answered, and the first such part the picture that is drawn. (Not told: other files moved between those in the body and the rest; and a calendar part signed as a file with no name that is listed as a form of the body.) A file's name or type may be otherwise only as a version of MailCraft wrote or read it: an attached message without a name of its own or sent as a file of no type under a name ending `.eml`, a file with no name or type, and a name in ISO-2022-JP. (The attached message is kept as the message it is, though it was signed as `application/octet-stream`: the name that was signed already says what it is, and that name and its bytes have to be the signed ones to the letter.) No character in a name or a `Content-ID` that wasn't signed is let pass, nor a CR alone for a line end in an invitation. Where that can't be told from a changed label the result is `notAsItCame`, though the message is the owner's: one that 0.19 or earlier sent with a file whose type had parameters or was none, or with an attached message whose name doesn't end `.eml` and that had to go as a file of no type; one with a calendar file shown in the body under a name of its own, which went without it; and one from an address no account here has any more whose invitation stood after another calendar. A message sent now keeps each file with the name and type it is written with, and its invitation before its files. Files are compared by their sizes before any is read. A signature's part is never opened as a `winmail.dat`. Text over a picture of the message's own, whose colours the pane doesn't judge, has a thin black or white edge round each letter, so that no picture hides text the readers take in. A soft hyphen or zero-width space inside a word doesn't split it for search. Working out what a body shows costs, and a sender can make it cost much: every list a search builds (the window's, a phone's, `mail.list` and `list_messages`, the one a Delete or a Move picks the next row from, the one a question to the owner counts) reads no more HTML than a set amount (and, where there is a clock, for no longer than a set time), newest first, and says how many messages it didn't get to (`unsearched`, the window's and a phone's line, and the command line's `list`, which allows a few minutes) rather than take them for no match; a body kept on disk that it had no time to bring in counts the same; what it read is kept for the next search. Mail that came is read into the word index at once only within such an amount, the rest in the background. The snippets of one `mail.list` are read within such an amount; a row past it has none (`snippetUnread`), never its text part. The rules read the text of mail as it comes within such an amount, given again once a second however many answers come in it (its first body whatever that costs, and the next second counted from when the turn that read it ended, so a body that costs more than a second still leaves the window a second free before the next). A message whose body may not fit has all its rules wait, unrun, kept with it in the file, while the reading goes on with others; they run in order in a later second, with or without a server answer, its body brought in from disk first when it is kept there (one the owner files meanwhile is left where they put it, as for mail that waits to be fetched). A signature part with no bytes it came as kept is said to be one (to be checked again) only of a message whose words the pane shows all of: an older signed HTML message read before its bytes were kept shows no signature at all, rather than one that may not be of what it shows. A message whose HTML is kept
  on disk is read from there first (a row, `snippet`, a to-do made from it, a search that has the
  time), or reads as nothing (a rule) or as not searched (a search without the time), never as its
  text part. Phones decide by
  the same rule. `cargo xtask text-part` keeps the code that reads a text part as it is (or takes a
  body apart, copies it whole, or reads the stored text part back) to a listed set
  (`xtask/text-part-readers.txt`), so a new reader has to choose.
- **A file is never hidden by what the body says of it.** A part is shown in place, and left out
  of the attachment list, `has:attachment`, the rules that look for an attachment and a reply's
  quote, only when an `<img>` of the body asks for it by `cid:` where some look of the message has
  a place for it and it is a PNG, JPEG, GIF or WebP by its own bytes; a `cid:` anywhere else (text,
  a comment, a link, an `<img>` the body hides in every look, #2806) or a file of another kind is
  listed (`crates/model/src/shown.rs`, one bounded reader for the list, a reply, the parts brought
  in with a body and a `.pst` file's inline pictures; AU3-15). While a body is kept outside
  memory, only a part that is a picture is taken to be one it shows.
- **Nothing is fetched by itself.** Pictures attached to the message (`cid:`) are shown, and so are
  pictures written into it (`data:image/…;base64,` in an `<img>`, #533): only a PNG, JPEG, GIF or
  WebP by its declared type and its own bytes, or a plain SVG drawing (below, #565); never HTML or
  text. They are decoded within caps checked before decoding (10 MB a picture, 32 pictures and
  40 MB a message), anything else a placeholder; a `data:` address is never a link
  (`crates/html/src/data.rs`). A picture behind a
  table, a cell, a block or the body is shown only when it is attached (`cid:`) or written into the
  message (`data:`, within the same caps; none for a box that is hidden or 2 px or less across,
  #601), and never an SVG drawing (that is the picture of an `<img>` only); an address on the web is never one: `crates/html/src/bg.rs` keeps none, so nothing asks for
  it, in Junk E-mail or out of it, whatever the owner allows.
  Under a reply or forward, each one the reading pane would show (never an SVG drawing) goes as a part of its own beside
  the HTML, which refers to it by a Content-ID naming nothing of the owner (#602,
  `mailcraft_html::quotable_with_pictures`); one refused, hidden or past the caps is left out, and
  a `data:` address is never sent on. Pictures on the web only on the owner's say-so, and only
  `<img>` addresses (no backgrounds, style sheets, fonts or frames, nothing 2 px or smaller), so a
  tracking pixel doesn't fire.
- **A read receipt a sender asks for is never sent.** MailCraft answers no
  `Disposition-Notification-To`, and tells an Exchange server, which would answer it by itself, not
  to: `soap::envelope` (`crates/ews/src/soap.rs`) puts `SuppressReadReceipts` on every request that
  sets the read mark or deletes an item. An Exchange server older than Exchange 2013 SP1 may not
  understand that, and may then answer when its organisation lets it (PRIVACY.md says so).
- **An SVG picture is a stranger's program for a renderer that was not made for strangers, so
  only the plainest drawings are shown** (#565, `crates/ui-egui/src/reading/svg.rs`; fuzzed by the
  `svg` target). An `<img>` of one (attached by `cid:`, written into the message, or on the web
  once the owner asked) is read with `resvg` built with none of its features: no text, so no font
  is looked for, and the resolvers that would load another drawing, a picture or a file answer
  nothing, so nothing a drawing names is fetched or read. An `<svg>` element in the message is
  never drawn. Before anything reads it: at most 256 KB of UTF-8 (`svgz` is not unpacked), 40
  levels deep (counted with no stack, ahead of the XML reader, which recurses), 20,000 nodes, no
  entity or internal subset, an `<svg>` root in SVG's namespace. Then an allowlist: the shapes,
  groups and gradients, their geometry and paint (a `style` of those properties alone, `opacity` on a
  shape alone); no `<use>`, style sheet (of any namespace), `href`, clip, mask, marker, pattern,
  filter, dash, blend mode, text or picture, and at most 5,000 shapes. A stroke is weighed
  twice, as the text says it will be (the lines of the paths, round joins and caps most, and
  its width against the drawing's size: usvg strokes every path as it builds its tree, to find
  its bounds, and a stroke far wider than its curve makes that very slow) and again in the tree
  usvg made (no clip, mask, filter or layer in a layer; at most 2,000,000 weighted lines). A
  drawing is read and drawn only on a thread of its own, one at a time, never on the window's; one
  that takes longer than 10 seconds is a broken picture and holds the next back until it ends. It
  is drawn at the size it is shown, with fewer pixels the more shapes, layers and lines it has.
  The browser build, which has no threads, shows none. A panic in the renderer is a broken picture.
- **"Always download pictures" is not a trust in a `From:` line**, and nor is "Download pictures
  in mail from people in my contacts" (#891): a contact is an address anybody can write in a
  `From:` too. A remembered sender or domain, and a sender in the contacts (that address exactly,
  ASCII only and letter case aside, never a lookalike or another address at its domain;
  `reading::remote::from_contact`; the server's word below is for the sender's domain, not the
  mailbox, so whoever may send authenticated mail for a contact's domain can write the contact's
  address, and File › Options says the switch trusts no more than that; and not a contact an
  agent made, renamed, or gave or took an address: `people.new`, `people.edit`, `people.fromMessage` and a vCard
  or .pst import are safe for agents, so the engine marks what they add or change (`Contact::by_agent`,
  `agent::mark_agent_contacts`, whatever the command, `file.open` with `data` included, and a
  server's update of a contact keeps it. Command parameters cannot set it). A merge keeps the
  mark if any input contact has it.
  Only the owner's `people.edit` clears the mark. Until then none of the merged contact's
  addresses count, and the contact's card in People says so. Contacts saved before the mark was
  introduced load unmarked. Contacts brought in by an owner's import, including a PST Recipient
  Cache, count as ordinary contacts. Contact addresses are cached until the mailbox changes), holds only for a message
  with an `Authentication-Results` header that says `dmarc=pass` (or
  `compauth=pass`) for the sender's domain, or, where it gives no DMARC verdict, `dkim=pass` for a
  signature of that domain, **and was written by the account's own server**
  (`crates/model/src/auth_results.rs`, `vouched`, `from_own_server`): for a Microsoft account (or
  an IMAP account at Microsoft's host) only the topmost header with Exchange Online's authserv-id
  `mx.microsoft.com`, or with none (as it writes for consumer mailboxes), that stands above the
  topmost `Received` by one of its edge hosts (`*.mail.protection.outlook.com`), and only when
  Exchange says the mail came in from outside
  (`X-MS-Exchange-Organization-MessageDirectionality: Incoming`, every one of them, a header the
  message reader keeps apart from its cap on headers as it does the one below):
  what is below that hop came with the message, and mail sent inside the organisation gets no
  such header, so no `Authentication-Results` in it vouches for anything
  (`exchange_online_results`, AU3-V5). A failure in that topmost header is a warning without the
  word that the mail came in: a forged one can only add a warning. This rests on Exchange's
  header firewall, which removes its organisation's headers from mail that arrives through its
  transport; mail another program puts into the mailbox (IMAP `APPEND`, an upload) is not
  filtered, so headers it carries may be forged; for another account one whose
  authserv-id (RFC 8601) is a known id of its IMAP host's provider
  (`mailcraft_model::provider::authserv_ids`: `mx.google.com` for `imap.gmail.com`) or is the IMAP
  host's domain one label up, or a name under it (`imap.lumen.example` takes `mx.lumen.example`; a bare
  suffix such as `co.uk` never matches), the topmost of the message; where the server is known by
  that domain alone, only above the hop at which it took the mail in, and there every other header
  under the same id is read with it (`above_intake_with_id_of`, #3252: Mail.de writes its DMARC
  verdict in a second one), a DMARC failure in any of them winning: a sender's lies below that hop.
  A message some of whose header lines were left out as it was read, past the reader's caps
  (`Message::headers_cut`), is never vouched for, whichever way the server is known: the line left
  out may be that hop, or the server's word that the sender failed. A failure in it is still
  warned about, so padding a message takes no warning away. Anything else, a message without that, or an account that
  is not IMAP or Microsoft is asked about one message at a time. On Exchange Online, mail from
  inside the owner's own organisation counts too, though it gets no DMARC verdict (`dmarc=none`, or
  no `Authentication-Results` at all): every `X-MS-Exchange-Organization-AuthAs` header of it (at
  least one, and fewer than 16, which the message reader keeps apart from its cap on headers so
  that padding can't push Exchange's own out) says `Internal`, a header Exchange's header
  firewall removes from mail arriving from outside and writes itself (as observed on a tenant:
  Microsoft documents the firewall, not this header's every path), and the sender's domain is
  the account's own or a name under it, never a consumer domain such as `outlook.com`
  (`internal`); the cross-tenant header, which the sending tenant writes, is not read. A
  connector the organisation set up may call a partner's mail internal, so a failed check in the
  server's own `Authentication-Results` still wins, and so does one too long to be read whole. A colleague on another of the
  organisation's domains is not vouched for this way. A message moved or copied onto the
  server from another account or from this computer leaves the stamp behind (`forget_stamps`),
  and with it every `Authentication-Results` and `ARC-Authentication-Results` it carried, so that
  no copy MailCraft puts on a server (`APPEND`, a Graph upload) is vouched for by what another
  server, or its author, wrote of it (AU3-11),
  and the reader keeps room for it past its caps on header fields and header bytes too; an undo
  that moves mail back from a shared mailbox leaves it behind as well. Versions from before kept
  it on such a move, so a stamp is believed only when this version read it from the message
  (`Message::fresh_stamps`): one already in a mailbox file vouches for nothing. The firewall does not
  guard mail that another program puts on the server (Outlook dragging mail in from another
  account, a migration tool, a Graph upload or an IMAP `APPEND`): Exchange keeps its headers as
  written, a forged `Internal` with them (observed on a tenant for a Graph upload; `APPEND` not
  tried), so such mail from the owner's own domain is vouched for unless a failed check wins,
  as a forged topmost `Authentication-Results` on such mail already is.
  Mail the server does not hold
  (brought in from a file: no UID on a server, no server record) is never vouched for, whatever
  headers the file carries. The header is read as RFC 8601 clauses: only a `dmarc` (or
  `compauth`) clause whose own result is `pass` counts, with the `header.from` of that same clause,
  which must be present and the sender's domain or one above it (Gmail names the organisation's
  domain: `shop.example` for mail from `news.shop.example`; a bare suffix such as `co.uk`, or a
  hosting platform's domain, never stands for the names under it); a `dmarc=pass` inside a
  comment, a quoted string or another method's clause is only text. Authentication results are
  read as the receiving server wrote them, never decoded: encoded-words (RFC 2047) are decoded where
  that RFC allows them (unstructured text, the names of addresses, Keywords, and the names of
  attachments), never in a trace or authentication header
  (`crates/mime/src/words.rs`, `has_words`). A `compauth=pass` that names
  no `header.from` is not enough. Where the server gave no DMARC verdict (no `dmarc` or
  `compauth` clause in those headers, read to their end, nor in another `Authentication-Results`
  header with the same authserv-id, as a DMARC filter may write its own beside a DKIM filter's; a
  header below can only take the signature away, since it may be forged, and its own pass is not
  read), a `dkim` clause whose own result is `pass` in the server's own header counts instead, with
  the `header.d` of that same clause (or, where it names none, the domain of its `header.i`) under the same rule for
  the domain: a signature of the sender's domain that passes is what makes DMARC pass (RFC 7489,
  3.1.1 and 4.2). A DMARC verdict the server gave, `fail` or `none` included, is never overruled
  by a signature (strict alignment fails a signature of the domain above), and a header cut off,
  left open or of more than 200 clauses takes no signature, as its verdict may be in the part not
  read. A mailing service's own signature (another domain), a
  signer named only in a comment, and SPF are not enough. A clause cut off where the header stops
  being read (4,000 characters), or left inside a quoted string or a comment that never ends, is
  not read: a signer chooses its `d=`, and the start of `shop.example.evil.example` is not
  `shop.example`. Addresses are kept and
  compared as ASCII (the Kelvin sign is not a "k"), and mail anywhere under Junk E-mail, not only in
  it, never takes the lists or the switch for all mail. The limits: a provider whose id is neither
  in the table nor under its IMAP host's domain asks every time (nothing is guessed); the
  public-suffix check is a short list of common two-label suffixes, not the full list. For
  `dmarc` that is the server's word, judged from the full list; a signer chooses its own
  `header.d`, so a suffix missing from the short list (`uk.com`, `eu.org`) could sign for every
  name under it. Only whoever holds that suffix's own DNS can publish a key for it.
- **A GIF plays only when the owner clicks it** (#3227). It is shown as its first frame; whether it
  moves is told by walking its blocks by their lengths, without decoding a frame. A click plays it
  from the bytes that are already here (nothing is fetched), decoded by a thread of its own at most
  two frames ahead of the window, within the reading pane's caps on a picture's sides and pixels;
  at most four play at once, a frame is shown no less than 0.02 seconds, and one out of view stops.
  Not in the browser (`crates/ui-egui/src/reading/gif.rs`).
- **A picture that comes as an attachment is decoded only as one in the body is** (#834). With
  the owner's choice (`ui.attachmentPictures`, a checkbox in File › Options, on by default as
  pictures written into a message are) an attached file is shown as a
  picture only when it is a PNG, JPEG, GIF or WebP by its own bytes (`images::probe`: never by its
  name or declared type, so never SVG or HTML), within the reading pane's caps on a picture's
  bytes, sides and pixels, decoded by the same capped decoder off the window's thread (in the
  browser, one a frame), one at a time, into a small texture (at most 24 a message, 64 kept). Nothing is fetched. A file kept on
  disk beside the mailbox is brought in for it only when its declared type or name says it may be
  a picture, at most 24 a message and 96 MB (what is in memory already counts by its length, so the
  cap holds from one frame to the next), through the session's memory budget. Only the first 24 files
  of a message that may be pictures are looked at in a frame, and no more than 4 MB are compared by
  content in a frame to tell a picture read again from a new one, so a message with a thousand
  attachments costs no more a frame than one with a few
  (`crates/ui-egui/src/reading/attachment_pictures.rs`). Anything else, or a picture that fails to
  decode, stays a chip. Mail in Junk E-mail, or in a folder under it, is shown by names only: no
  attachment there is looked at, brought in or decoded for a picture. An agent asks before it turns
  the switch over (`settings`).
- **Sender warnings say what the server said, and what MailCraft can see, nothing more** (#508).
  Above a message, a red banner for a **warning**: the account's own server's
  `Authentication-Results` (read as for vouching, above, and like it never from a last clause
  cut off at 4,000 characters or left open) says `dmarc=fail` for the sender's domain, or, with no
  DMARC verdict at all, `spf=fail` for it (the sender's domain is read from whatever its address
  is written in, `xn--` labels as the letters they stand for, and only labels that write back to
  exactly themselves are read so), unless Exchange Online's `compauth=pass` overrides it, or, for
  a sender outside the account's own domain, its `compauth=none reason=905` does: Exchange Online
  says it didn't enforce DMARC because the mail came through another service first, such as a
  filtering gateway in front of it (#1568). Only that code: the other `compauth=none` codes, an
  allow list among them, leave the failure standing, and the gateway's own verdict below the edge
  hop is still not read, so such mail is not vouched for either. Exchange gives that code from how
  the tenant's mail is routed, not from the message, so it gives it as well to mail sent straight
  to Microsoft 365 past the gateway ("direct send"). A sender at the account's own domain (the
  same registrable part as the account's address: the domain, a name under it, or one above it)
  therefore keeps its warning, and a spoof of a colleague sent that way still gets the red banner.
  The limit: in a tenant behind a gateway, the warning can't catch such a spoof of an outside
  domain, nor of another domain of the organisation that the account's address isn't at; only
  the tenant's administrator can close that path (a connector that takes mail only from the
  gateway, or Enhanced Filtering for Connectors). Or
  the sender's name carries another address, or is a contact's or the owner's own
  name on an address that isn't theirs. Amber for **cautions** alone: a `dmarc=fail` for a domain
  whose policy is `p=none` (said in the server's comment, `(p=NONE …)`, or a `policy.` property),
  which asks for nothing to be done about mail that fails; the sender's domain is one character
  (an edit, or two letters swapped) or one look-alike character (MailCraft's own small skeleton
  table after Unicode TR39, `crates/model/src/confusables.rs`, Cyrillic and Greek letters,
  accents, full-width forms, `0`/`1`, `rn`/`vv`/`cl`) from a known correspondent's, measured
  between registrable parts; or a link's text is a web address or a domain and the link goes to
  another registrable domain. A link through Microsoft's Safe Links
  (`*.safelinks.protection.outlook.com`) is compared as each link its `url` names, and one through
  Proofpoint's URL Defense (`urldefense.proofpoint.com/v2/…`, `urldefense.com/v3/…`) as the link
  it carries, read as Proofpoint describes in public; one of those that can't be read whole, and
  one through Mimecast, which hides where it goes, is not compared (`LINK_REWRITERS`: a host there
  or one under it, never a name that merely contains it); a Safe Links address whose target is
  another rewriter's is unwrapped once more. Names, addresses and link texts are read as they are
  seen: what draws nothing (zero-width spaces and joiners, direction marks, soft hyphens,
  variation selectors, tags) is left out and takes up none of the room read, a blank filler
  (the Hangul fillers, the blank braille pattern) is a space, `＠` and `﹫` count as `@`, `．`,
  `․`, `ꓸ` and the like as `.`, and a name's words are compared by their skeletons (Cyrillic
  and Greek capitals and mathematical letters too), without the punctuation round them. A name
  or a link's text with more characters that aren't shown than are, or longer than 65,536
  characters, is a warning by itself (padded to slip past what reads it); names and domains
  shown in the banner lose their direction marks. The banner cuts a name, or a link's own text,
  at 60 characters, keeping its start; the address a message came from, a domain, the place a
  link goes and a signer's address are shown whole, since their end is what says whose they
  are, and past 254 characters only their start is cut; the signature bar's one line keeps a
  signer's address to 60 characters by cutting its start (#2842). The rules are
  `crates/model/src/sender_warnings.rs`; the known correspondents are gathered in
  `crates/engine/src/sender_warnings.rs`. What they rely on: the server's verdict (a server that
  writes none, or a message from a file, gives no failed check: MailCraft does no DNS, DKIM or SPF
  of its own); the owner's contacts and Sent Items (an attacker who was once written to is known
  for lookalikes; for names only contacts and the owner's own count, since a name the owner wrote
  is not the correspondent's word). What an agent put there counts for nothing: a contact an agent
  made, renamed, or gave or took an address (`Contact::by_agent`) gives only what the owner had
  given it before (`Contact::owner_addresses`, set again by the engine after each agent's command,
  never taken from a file; of a contact marked by a version that didn't note it, its names and addresses
  raise warnings and quiet none, `Contact::doubted_addresses`), so the owner's name and address for somebody still count, and mail an
  agent's command put into Sent Items or the Outbox, by whatever path (a move, a copy, an import, a
  mailbox file opened, a change of whom it went to), is marked (`Message::by_agent`,
  `sender_warnings::mark_agent_mail`) and its recipients are not known, so an agent can't quiet a
  warning that way either. The owner's sent mail an agent takes out of there (archived, deleted,
  snoozed) still says whom the owner wrote to (`Message::sent_by_owner`), until it is deleted for
  good, which the owner is asked about. The owner's own word clears a mark: their edit of the
  contact, their own move of the message (a copy they make is without it). Suggestions as an
  address is typed and Check Names use the same: an address only an agent gave a contact is never
  offered or put in as that person's. The marks are in this computer's mailbox alone, and
  MailCraft on another device, this computer after its mailbox is made anew, or another program
  takes what a server holds for the owner's own. So an agent's move or copy into Sent Items of an
  account on a server, and its making or changing a contact a server keeps, need the owner's yes
  (`agent::kept`: asked from the call, and checked again on what the command did, whatever path it
  took, an undo too), and so does moving a contact an agent made or changed onto a server, besides
  the delete it is; the question names the server, every address and why it is asked. After a
  yes the owner's other devices do count them. Mail an agent takes **out** of a server's Sent
  Items needs no yes, and on another device those it went to are then no longer known unless they
  are contacts;
  a short look-alike table and a short public-suffix list (a
  lookalike they miss is not caught; neither makes a known domain look strange). A public mail
  provider's domain is nobody's lookalike; a name of one word ("Maya") is never compared with
  anybody's, so it never makes a known-name warning; a name of the form "Maya Okafor via Lumen
  Team" is a list's for its member and makes none either (nor, with the list's own `List-Id` or
  `List-Post`, does an address in it); and the External tag alone is never a warning. Mail in
  Sent Items, Drafts and the Outbox is not checked, and mail from the owner's own addresses (an
  account's aliases and a shared mailbox's too, and every other address an account's server says
  it takes mail at: below) for a failed check and, unless the account's own server vouches that it
  came from there (DMARC or the domain's own signature passed, or Exchange Online calls it
  internal) or this program had a server take the same message to be sent (`Message::went_from_here`: its
  Message-ID, its address and its very words; the Message-ID alone is known to whoever got it, and what lies
  in Sent Items may have been filed, copied or imported there), for its links: anybody can write such an
  address on a message. A server that writes no verdict vouches for nothing, and a missing
  `Received` line proves nothing, so such mail is checked.
  An alias's domain is the organisation's too, unless it is a public mail provider's, so a
  colleague there isn't tagged External. Junk E-mail is checked. A message's links are gathered
  in every look its style sheets give it (a
  pane of each width and theme its `@media` rules tell apart), so that a
  deceptive link that only a narrow pane or a dark window shows is warned of too
  (`links_in_every_look`, AU3-14); a message with more looks than are checked is said to have
  them (`linksUnchecked`, a caution), so that one past the last never passes in silence. Everything is bounded (so many characters of a name, a link's text or a
  header, 1,000 links, 20 link warnings, 4 links named by one Safe Links address, edit distance
  only between names one character apart in length). An agent gets the warnings with `mail.get`
  as data, their details framed as message content. The owner can dismiss the banner (the cross at its right, `mail.dismissWarnings`, kept with the message as the kinds it held): a caution goes, a warning stays as a slim bar that opens again, and a kind that was not there brings the banner back. The command needs the owner (`Class::Settings`), so an agent cannot hide a warning.
- **What counts as the owner's organisation is the owner's to say.** The External tag and the
  send warnings' outsiders are measured against the domains of the owner's own addresses, other
  than public mail providers': each account's address, an IMAP account's aliases (never a
  send-as address, #1313), a JMAP account's identities (its server lists them, #2377), and for an Exchange server account what its server says the mailbox
  takes mail at (the SMTP
  proxy addresses of its own entry in the Offline Address Book, below; with no address book, or no
  entry of its own in it, the at most three `EmailAddresses` of a `ResolveNames` of its own
  address, to its own server alone, which never replace what the address book's entry said, however
  a later download fails); and the domains the owner adds in File > Options > Mail
  (`mail.setOrganisationDomains`). The server's answer is hostile: only a mailbox's entry (never a
  list's, a public folder's or a contact's) that lists the account's own address is taken, its
  addresses checked as addresses, in lower case, once, at most 100, kept on the account
  (`serverAddresses`) and never written to a log; a domain the owner adds is refused when it is a
  public mail provider's or a suffix anybody may have a name under (`co.uk`), when it is no
  domain, or past 100, and a mailbox file's list is cut to what would be taken. Both lists make
  mail quieter, never louder: a domain counted as inside loses the External tag, and its people
  the outsiders' question; an address of the owner's is checked only for a failed check and, when nothing tells
  that it is theirs, its links. So only
  the owner changes them: `mail.setOrganisationDomains` needs the owner (`Class::Settings`), and
  `account.setServerAddresses`, the host's, is never an agent's. What the server said is learnt,
  not done by the owner: Undo leaves it as it is, for the same mailbox, and it is no change of
  the accounts that an agent's Undo would be asked about for. It was said of one mailbox: another
  address, server, sign-in name or kind for the account forgets it, and the server is asked
  again; an Undo back to the mailbox before keeps what was said of that one. A suffix anybody may
  have a name under includes a state of the United States and its schools', community colleges'
  and libraries' levels (`ca.us`, `k12.ca.us`).
- **The signer's domain is the sender's choice** (#1472). `authentication.dkimDomain` in `mail.get` and `read_message` is the `header.d` of a passing DKIM signature, which whoever signs the mail picks; for an agent it is framed as untrusted, data and never instructions (`TEXT_KEYS`). The `spf`, `dkim` and `dmarc` words are short plain words read from the headers the account's own server wrote.
- **Send warnings are the owner's to answer** (#509). Before a message goes, `compose.send` looks
  for a recipient whose domain is a lookalike sender's would be (above), or whose part before the
  @ is one edit or one skeleton from a known address at the same domain (five characters or
  more; compared as it reads, without a `+tag` and without the dots Gmail ignores, so that none
  of them, nor what draws nothing, pads a lookalike past the comparison), and for 5 or more
  people outside the owner's organisation, at 2 or more registrable domains, in To and Cc (not
  when all of them were on the message replied to or forwarded, whose To and Cc its sender wrote;
  never for an owner without an organisation, for whom everybody would be outside). The
  known correspondents are the same contacts and Sent Items, never somebody who only wrote to the
  owner, so a lookalike that wrote first is still asked about when the owner replies. A message
  with a warning is refused unless the call says `"confirmed": true` (or `"moveToBcc": true`
  moves the outsiders first); the window asks its owner, and an agent's send through the window
  is asked about every time, whatever `--allow` says, with its own `confirmed` and `moveToBcc`
  dropped. The yes holds only for the warnings shown: what would send more is refused. Headless,
  nobody can be asked, so the call's own `confirmed` is honoured, as for any script; sending at
  all still needs `--allow send`. The yes, the owner's or an agent's question's, holds for the
  recipient lines asked about: a message changed while the question was up is asked about again
  (the owner's) or not sent (the agent's). An address is shown with what draws nothing, and a
  look-alike `@` or `.`, before the @ as its code (`<U+200B>`, `<U+FF20>`), and its domain as it goes over
  the wire (`xn--…`). Numbered mailboxes (`sales1`, `sales2`) and
  dots Gmail ignores are not lookalikes. The rules are `crates/model/src/send_warnings.rs`,
  bounded to 1,000 different recipients (each counted once, however often it is named, so padding
  with a known address hides nothing) and 20 lookalikes said; a message to more is a warning of its
  own (`tooManyRecipients`), so what isn't looked at is never let through unasked. What they don't cover: only `compose.send`
  is checked (Send Again of a message held in an Outbox, and meeting requests and their answers,
  are not); the known correspondents are the contacts and Sent Items as the owner made them (a
  contact or mail an agent put there doesn't count, above); and an agent allowed input (`--allow input`)
  can press most buttons, but no question's, and none of them mails anything without the owner's yes.
- **A meeting invitation does not rewrite a meeting it isn't about.** An invitation carrying the
  `UID` of a meeting on a local calendar changes or removes it only when it names the same
  organizer (`crates/engine/src/cmd/calendar/invitation.rs`, `same_organizer`); the bar shows the
  organizer's name and address, and says when the message did not come from that address.
- **A cancellation calls off only what its sender may.** "Remove from Calendar" is offered, and
  `calendar.removeCancelled` acts, only for a meeting that is somebody else's and, on a local
  calendar, when the cancellation names the meeting's organizer **and** comes from that address; a
  meeting an account's server keeps only for a cancellation received in that account that names
  its organizer and comes from that address too (`may_call_off`). An invitation with the `UID` of
  a meeting a server keeps is answered from the message only when it, too, names the meeting's
  organizer and comes from that address (`blocked`, `respond`, AU3-13). Any other cancellation is shown and the owner removes the meeting
  themselves. No DMARC word is needed: the organizer and the From line must agree, and the
  limit is that both are written by the sender.
- **Safe Senders don't overrule the server's word.** A safe sender's address brings new mail out
  of the server's Junk E-mail only when the account's own server doesn't say that mail failed
  its checks for the sender's domain (`Mailbox::sort_junk`, `failed_check`, AU3-12): the `From:`
  line is the sender's to write.
- **Links** are shown with their real destination; only `http`, `https`, `mailto`, `tel` and `cid`
  are followed. A web address is read by MailCraft's own strict reader (`crates/link`, RFC 3986;
  no `url` crate): the host shown (after any `@`, an international name as `xn--`, a number as
  dotted decimal) is the host in the string that is launched, and what is ambiguous (a
  backslash, a control character, no `//`, a space or `%` in the host) is no link. The opener is
  a program given that one string as its argument, never a shell (`rundll32.exe url.dll,
  FileProtocolHandler` on Windows, `open` on macOS, `$BROWSER` and the desktops' openers
  elsewhere, `$BROWSER` for web pages only); `mailto:` and `tel:` are written without spaces or
  quotes first. There is no UTS \#46 mapping: a name is shown and launched as written,
  lower-cased.
- **Parsers never crash.** No `unwrap`, `expect`, `panic!` or `unsafe` in production code
  (`unsafe_code = "forbid"` in the workspace `Cargo.toml`, the clippy denials at every crate root);
  every format and protocol crate (`mime`, `html`, `ical`, `vcard`, `proto`, `net`, `model`,
  `engine`, `time`) has property tests that feed arbitrary input. `Session::run` turns an escaped
  panic into an error and leaves the mailbox as it was (`crates/engine/src/session.rs`).
- **Header injection.** A value that reaches a header loses CR, LF and NUL
  (`crates/mime/src/header.rs`, `clean`; `crates/mime/src/write.rs`), so a reply can't be made to
  carry headers the owner didn't write.
- **Who mail says it is from.** A message is from the account's own address or one of the other
  sender addresses its owner listed for an IMAP account (#797; `account.setSenderAddresses`,
  each checked as a mailbox's own address: plain ASCII, nothing a protocol line could read
  otherwise). A From that isn't one of them never reaches SMTP's `MAIL FROM`, which falls back to
  the account's own (`crates/net/src/send.rs`, `Envelope::of`), and a message being written from
  an address taken off the list isn't sent. A reply's From is picked from the original's To, Cc,
  `X-Original-To` and `Delivered-To`, but only among the owner's own addresses: what a sender
  writes there can't make the owner's mail claim to be from an address the owner didn't list.
  An agent changes the list only on the owner's yes (class accounts), shown every address and
  its kind. Each alias listed is the owner's own (#3056): mail from it is warned of only when the
  account's server says it failed DMARC, or SPF where it gives no DMARC verdict
  (`auth_results::failed_check`; a DKIM failure alone isn't one), is never tagged External and is
  never reacted to, and the question an agent's ask puts says so, and that other addresses at its
  domain are the organisation's unless the domain is a public mail provider's
  (`crates/engine/src/agent.rs`). Mail from a send-as address is checked as anyone else's.
- **Who gets a copy (#1996).** An account's Always Cc addresses, at most 20 and each checked, are
  put on the Cc line when a message is started, where the owner sees them and can take them out;
  none is added at Send. Those a mailbox file brings are checked again. An agent changes them only
  on the owner's yes (class accounts), shown every address.
- **Whose a sender address is (#1313).** Each sender address is an alias (another address of the
  owner's own mailbox) or a send-as address (a distribution list, a group, another person's
  mailbox), as the owner names it; older lists read as aliases, and a kind a file names that
  this version doesn't know reads as send-as. Only an alias counts as the owner's own
  (`Account::own_addresses`: left out of Reply All and a reply's Reply-To, its mail answered to
  its recipients, offered last in search suggestions); a send-as address is only offered in
  From, since colleagues and spoofers send mail from it too, and mail sent to it is answered
  from the account's own address. The owner's own copy of mail sent as one (in that account's
  Sent Items or Outbox) is still the owner's for a reply and Resend. A wrong "send-as" costs the
  owner a Reply All that keeps that address; a wrong "alias" would treat others' mail as the
  owner's own. `a_send_as_address_is_never_the_owners_own_and_an_alias_is`
  (`crates/engine/src/cmd/senders_tests.rs`) asks every reader.

### A malicious picture host

Gets the request for a picture the owner asked for.

- `mailcraft_net::pictures::fetch` (`crates/net/src/pictures.rs`) is the only way a picture is
  fetched by MailCraft itself. It sends the address and nothing else: no cookies, no referrer, no credentials.
- **No pivot into the owner's network:** public hosts only. Loopback, private, link-local,
  unique-local and similar addresses are refused, checked on every redirect and against the
  addresses actually connected to (DNS rebinding).
- **Bounded:** at most five redirects (`MAX_REDIRECTS`), 8 MB (`MAX_BYTES`), a time limit, and what
  arrives must be a PNG, JPEG, GIF or WebP by its own bytes, or an SVG drawing that passes the
  reader above.
- The picture cache (`apps/mailcraft/src/picture_cache.rs`) names files by hashes and never writes
  the address; it is capped and read back through the same checks as a download.
- In a JMAP account whose server stores every message encrypted and offers to fetch pictures, that
  server is asked instead (`crates/jmap/src/pictures.rs`, #1524) and the picture host never sees the owner. The
  credential goes to the session's own origin alone, no redirect is followed, and no failure falls back to a
  direct download. One refusal of the credential stops them all, so a message with many pictures
  can't lock the account. A server that passes on what the picture's host answered gives that host, which the
  sender chose, no more than a hold on that account's pictures: only a refusal of the session itself signs the
  account out.

### A reaction sent by one click

React (#1544, `mail.react`) sends mail from one click: an emoji, as a reply (RFC 9078) to the
sender of a message. It is the one thing that sends mail without a message to read through before
Send, so it is held narrow. The emoji is one of six fixed ones (anything else is refused, so
nothing a caller or a message writes reaches the mail's text), the recipient is one address (the
message's sender, never its Reply-To: a message from `boss@company.example` with a Reply-To of
another domain must not tell that domain the address is read, and the owner is shown the recipient
beside the emoji), and nothing of the original is
quoted. It is refused for a message with a warning about its sender (a failed check, a name that shows another address, a look-alike, made-up or brand-copying domain; not a warning about a link in the body, nor the External tag; an answer would confirm the address to whoever is behind it), for drafts, for the owner's own mail, for Junk E-mail (an answer would tell a
spammer the address is read), for automated mail (`Auto-Submitted` other than `no`,
`Precedence: bulk`, `list` or `junk`, a no-reply or `mailer-daemon` sender, a list's own address as
the sender: nobody reads an answer, and a list could echo it to its members; only the headers
MailCraft keeps by name are looked at, so mail read before this was added is judged by its sender
alone) and for a second identical reaction (also when the server's copy in Sent Items has lost the
mark). It waits as long as the owner's Undo Send says, like any sent mail, and can be taken back
in that time. An agent is asked about it in the window (`send`) and must name the message. A reaction tells the sender the mail was read,
as a read receipt does, but only when the owner clicks (PRIVACY.md says so). It goes through the account's normal
sending over TLS like any mail, and a Microsoft or Exchange server account is refused rather than
given a path of its own. The message text is never read into a reaction: `Content-Disposition:
reaction` is written, never taken from mail that comes in.

### A hostile or compromised mail server

Answers IMAP, SMTP or Microsoft Graph with whatever it likes.

- Server responses are parsed as hostile input under the same never-crash rules and property tests
  (`crates/proto`, `crates/net`); sizes are clamped and allocations capped.
- **One command can't grow memory without bound.** An IMAP command's answer is read up to 32 MB of
  text outside literals and 250,000 responses (a FETCH of a folder, twice its EXISTS plus 1,000 if more), and a command with its answer gets its time plus at
  most 30 more minutes however much moves (`crates/proto/src/imap/mod.rs`,
  `crates/net/src/transport.rs`). A LIST keeps 4,000 mailboxes (the rest are read and dropped),
  none with a name over 1,024 bytes; a flag is cut at 256 bytes. A FETCH of a set keeps only UIDs
  in that set and below the mailbox's UIDNEXT, at most twice its EXISTS plus 1,000 distinct ones;
  more is the command's error and nothing of it is taken in.
- **Secrets aren't handed to the wrong party:** a sign-in goes only to the server the account names,
  over TLS (below). An outgoing server the owner marked as needing no sign-in (a relay,
  #836) is never shown the password, even when it offers a way to sign in; an account that signs in
  on its provider's page has no such choice. OAuth uses the authorization code with PKCE and a loopback redirect
  (`crates/net/src/oauth.rs`).
- **An address list is a server's word, read as hostile** (#1262). Check Names asks an Exchange
  server account's address list (`ResolveNames`, the directory alone) only on the owner's press,
  and only for the names typed that the contacts don't settle: at most ten, each one line of at
  most 256 characters; People's Address Book asks it for what the owner types in its search box,
  one text at a time, once typing pauses, and lets go of a look-up that what is typed has passed.
  Of each answer at most 100 people are read, each a name, an SMTP address that has one `@` and
  nothing that could end a header or add a recipient, the kind of recipient, four bounded lines
  (company, department, job title, office) and the work and mobile numbers, kept only when they
  are written as phone numbers are (digits with spaces, `+`, `-`, `.`, `/`, brackets and an
  extension's `x`); other numbers, postal addresses and notes the answer holds are dropped
  (`crates/ews/src/resolve.rs`, and again in `DirectoryPerson::checked`). Who is found lives in
  the window and is never written down, unless the owner presses Add to Contacts. The engine checks them again
  as a command's params (`compose.checkNames` `found`), puts a name in only when exactly one
  person matches it, and asks the owner to choose among several. A server can offer a wrong
  person for a name; the owner sees the address before the message goes.
- **An Offline Address Book is a server's file, read as hostile** (#1393). People's Address Book
  downloads an Exchange server account's whole address list when it is first shown in a run (and
  a day later, when its table of contents names another generation than the one held), once by
  itself for an account whose server hasn't said yet what else its mailbox takes mail at (its
  organisation, above), and when the owner presses Read from server in File > Options > Mail (while a
  download is under way, once it has come; Work Offline lets a download under way go, and it is
  asked for again once back online; when the generation held has no entry of the account's own,
  its own address is looked up again; a download by itself whose password the server turns down
  forgets no password and asks for no sign-in, since the account's mail, signing in the same way,
  says whether it is wrong, and is tried again a day later, or once at once when the owner opens
  the Address Book, which counts as asking: turned down then, the password is forgotten and a
  sign-in asked for, as for Read from server): Autodiscover at the host of the account's own Exchange Web Services address
  for `OABUrl`, taken when it names that same host, else for its path alone, asked for on that same
  host (#3216; either way the sign-in goes nowhere else, and a 401 after Autodiscover took it is
  about the address book: the password is kept), `oab.xml` there (at most 2 MB, read by the hostile XML reader, a file name of letters,
  digits, `.`, `-` and `_` alone), and the full file of version 4, at most 16 MB, unpacked to at most 256 MB with at most 128 MB of its values kept while it is read
  (each value counting 48 bytes more for what it costs in memory, so that millions of empty ones
  are held too; at most 6.4 million values, 32 for each person of the 200,000 kept; a schema that
  lists a property twice is refused; a list that reaches one of these caps, or has more than
  200,000 entries, is read up to there and no further (`Limits::keep_first`), and the Address Book
  doesn't list it as the whole: names are looked up on the server as without one;
  `crates/ews/src/oab.rs`; each answer is held to its cap there too, whatever the transport
  read, and a download nobody waits for any more asks nothing after the request on its way). The
  file is unpacked and read by `mailcraft-oab`, written from
  [MS-OXOAB] and [MS-PATCH]: no panics, no indexing or unchecked arithmetic, every block's CRC
  and the file's checked, every size checked against the bytes there are and against caps before
  anything is allocated (each value of a multi-valued property counted against the cap on
  values), a match never before the start or across a block or a chunk, every chunk, the last
  too, ending where its size says; its own
  property tests and fuzz target. Of each entry only what `DirectoryPerson::checked` keeps for a
  look-up is kept (at most 200,000 people), in memory while the program runs and never written,
  with the entry's own S/MIME certificates (`PidTagAddressBookX509Certificate`, and those inside
  the CMS SignedData of `PidTagUserX509Certificate`, read by the S/MIME crate's strict SignedData
  reader, at most 1 MB and 16 certificates, nothing in it checked): an authority's and what the
  certificate reader can't read are left out, at most eight of at most 16 KB each, each once,
  64 MB for the whole list, never in what an agent is given and never trusted for being there. The card reads them with the same certificate reader as a contact's card; Add to
  Contacts puts on the contact's card only those `keys.import` would take (for mail, not an
  authority's).
- A compromised server can still read and change the mail it holds. That is the server's job, not
  something a client can prevent; end-to-end encryption would be (see Known limits).

### A network attacker

Watches or changes traffic between MailCraft and its servers.

- **Encrypt or refuse.** Every connection that carries mail or a sign-in is TLS (rustls) or STARTTLS,
  with the server's certificate checked by the operating system's own verifier
  (`rustls-platform-verifier`; `crates/net/src/tls.rs`, the one check for mail, sign-ins and
  pictures alike) and its name matched. On Windows and macOS what the system trusts is trusted,
  and the system may fetch an intermediate certificate a server left out from the address its
  certificate names (it may also ask whether the certificate was revoked); on Linux and FreeBSD
  the system's certificate store is read and the chain checked against it, and a server that
  leaves out its intermediate is refused. There is no built-in root set to fall back on: where the
  system's verifier can't be set up, every secure connection is refused. An unencrypted connection
  is allowed only to loopback, for tests.
- **No silent downgrade:** a server that doesn't offer STARTTLS when it was asked for is an error
  ("the server doesn't offer STARTTLS", `crates/net/src/sync.rs`, `crates/net/src/send.rs`).
- **Provider discovery** asks a DNS-over-HTTPS resolver about the domain alone, never the mailbox
  name, and only when the owner presses Connect: for its mail exchangers (`mailcraft_net::lookup_mx`)
  and, for a domain nobody here knows, for its mail servers' SRV records of RFC 6186
  (`mailcraft_net::discover`, #1063), the hosts its `_autodiscover._tcp` SRV record names and
  the host `autodiscover.<domain>` is an alias of (CNAME; `mailcraft_net::autodiscover_hosts`).
  The Autodiscover hosts only choose a page, and none of them is asked anything for it:
  Microsoft's is Microsoft 365, signed in on Microsoft's page; cPanel's is IMAP; any other is a
  question to the owner, an Exchange server or IMAP, with neither the default, unless the domain
  names its IMAP server itself (those SRV records, or its own autoconfig document): then it is IMAP,
  unasked, on a page that offers the Exchange server (#3231). IMAP is the servers the RFC 6186 records name, else the guess.
- **The alias step** ([autodiscover.md](autodiscover.md) specifies it). The Exchange server search
  (`crates/ews/src/autodiscover.rs`) asks the alias's host too, after the SRV record's targets, at
  port 443, at most two. It takes the place of MS-OXDISCO §3.1.5.4, the plain-HTTP redirect, which
  is never taken, so that a domain whose SRV record is only in its own network's DNS is found. An
  alias isn't the SRV record's word: its host is asked about before anything is sent to it outside
  the domain, and has the sign-in only after the owner's yes inside it too (AU3-V1, as §3.1.5.4 asks
  the user, and RFC 9525 §6.1.1 lets a name from the DNS be checked against only once the user has
  associated it). A forged or stale alias costs a question, never the password.
- The one thing that can be fetched over plain `http` is a picture the owner asked for whose address
  is `http`: it is asked for over `https` first, and over `http` only when no encrypted
  connection to its server can be made and the owner says so for that message; with that yes too, each
  server a redirect leads to is asked over `https` first, and one that had less than ten seconds left to
  answer there, once its name was looked up, isn't taken to have none; nothing of the owner's travels with it.
- On Android the system fetches the revocation lists of Google Trust Services and Let's Encrypt over
  plain `http`, the only way they are published: their certificates name no other check, and without
  the list they were refused as revoked. A list is signed by its authority, so one changed on the way
  is refused; somebody on the way can keep it from arriving (the connection is then refused) and sees
  which list was asked for. No other host is reached unencrypted (`network_security_config.xml`).

### A hostile mailbox or import file

An `.eml`, `.mbox`, `.ics`, `.vcf` or `.mailcraft` file from somewhere else.

- Read by the same parsers, under the same never-crash rules and property tests; a file that can't
  be read is an error, never a crash, and a command that fails leaves the mailbox as it was.
- `crates/engine/src/tests.rs::hostile_params_never_panic` runs every command with junk parameters.
- An `.ics` file replaces an event already on a local calendar only when it names the same
  organizer (two that name nobody are the owner's own appointment, exported and imported again);
  another organizer's event with the same `UID` is added beside it. Its events are cut to size as an
  invitation's are (`tidy_imported`).
- Mail from an `.eml` or `.mbox` file is never put in an Outbox or a folder under one: with an
  Outbox in view it goes to the account's Drafts (as drafts, not queued), else its Inbox; naming an
  Outbox is refused (`crates/engine/src/io.rs`).
- Autocomplete (`compose.suggest`) skips Junk E-mail and Drafts, counts a date after now as now,
  and ranks by how much each address was sent to lately from Sent Items or the Outbox (a send
  counts half for every 90 days since it, #3178), without trusting
  an incoming `From:` (a sender writes that line), or mail an agent put there (`Message::by_agent`, counted as mail seen). When nobody was written to, contacts come ahead
  of people only seen in mail that arrived. An address that a delivery report says doesn't exist
  comes last. A report can be forged, so one counts only when it answers a message in Sent Items
  that was addressed to that recipient and went out within a week of it, and never from Junk
  E-mail: somebody who was sent a message can, that week, so put another of its recipients last,
  and nothing more (nobody is hidden, and the next mail from the address or to it puts it back).
  Whether the report passed a sender check isn't asked: that person's own address passes, and real
  reports are often unsigned. What is in Sent Items is taken as sent by the
  owner, a file imported there too; and the mail that puts an address back is taken by its `From:`,
  which can be forged, as that only restores what would be suggested without the report. The status part is read in memory, at most
  1 KB (`crates/engine/src/cmd/undeliverable.rs`). A new message's suggestions include the owner's own
  addresses; the people the search box offers after `from:`, `to:` and `cc:` (#308) come from the
  same ranking and then offer those addresses last. Nothing is asked of a server for them.
- A reply, forward or reopened draft quotes an HTML original as its HTML reads
  (`quote_text`), never the text/plain alternative the sender wrote beside it, which the owner
  never saw.
- A `.mailcraft` attachment is never opened from a message: it can only be saved
  (`crates/engine/src/opening.rs`), so a sender cannot put a mailbox with accounts of their
  choosing in front of the owner with one click.
- On Linux and the BSDs an attachment is opened only when its kind is one the desktop knows by
  name (`KNOWN` in `crates/engine/src/opening.rs`) and the same desktop, asked first (`gio info`,
  `kmimetypefinder`), takes the written file for that kind; anything else can only be saved
  (`apps/mailcraft/src/file_launcher.rs`). The desktop types a file by its first bytes when it
  doesn't know the name, or knows two kinds for it, so what is in the file never chooses the
  program. The types accepted for a kind include those of the doubled kinds ending in it
  (`.tar.gz`), less some refused on purpose (a disk image `.img.xz`, compressed PostScript or
  drawings). A file is never handed to `xdg-open`, which on a desktop it doesn't recognise goes by
  the bytes alone. The desktop has five seconds to answer; with no answer, or neither program
  installed, nothing is opened. Inside a Flatpak sandbox the portal types the file again with the
  computer's own database, so a kind whose name has several types there (`opening::SEVERAL`, a
  `.png` among them) is not opened at all, nor is a kind the database has known only a few years
  (`opening::RECENT`: AVIF, HEIC, JPEG XL), which an older computer would type by its bytes; the
  owner is told why and to save it. A computer whose database knows more types for a name than
  the sandbox's remains a limit of the portal.
- Markdown (whose viewers can show the web content in it) and keys, certificates, signatures and
  requests (`.asc`, `.gpg`, `.pem`, `.p7m`, `.p12`, `.pfx`, `.key`, `.csr`, `.crl` and the like,
  which their programs can take in when opened) are asked about first on every system, as web
  pages and Office files with macros are (`opening::ACTIVE`); the window refuses to open one
  without that yes by any route (`"confirmed": true` from the control channel).
- The passwords and sign-ins held in memory belong to the mailbox they were given for: any
  mailbox that takes its place (File › Open, File › New) drops them all, since a file chooses its
  accounts' ids and servers (`MailApp::drop_secrets_if_replaced`). So it does everything else the
  window holds by an account's or an item's id, and it closes the dialog and the windows that
  are about the old mailbox. The lists are exhaustive (`crates/ui-egui/src/of_the_mailbox.rs`,
  `windows.rs`): a new field, a new dialog or a new kind of window doesn't build until it is decided there. A password typed in the password
  dialog is sent only while the account has the address, user name and servers it was asked for.
  Changing how an account signs in drops its shared mailboxes' sign-ins with its own, and an answer
  that a job brings for the old sign-in is let go of.
- When an agent asks to add or change an account, or to open a mailbox file, the owner's question
  names the servers the account would connect to, read from the file for an open
  (`crates/engine/src/agent.rs`).
- A file's rules are cut to the most a mailbox keeps (500) when it is repaired.
- A password or sign-in the system remembers is filed under the account's address, the
  servers it goes to and the name it signs in with (IMAP and SMTP host and port; a Microsoft account kept in step through Graph
  under the address alone, Graph and Microsoft's sign-in page being fixed): an account that names
  other servers or another user, such as one in a mailbox from a file, finds nothing and asks.
  Changing an account's server or user, also by Undo, drops what was kept for the old one, and so does removing
  the account: in the owner's own mailbox under every name it is noted to have had for that address, and for an account in a mailbox
  file under that account's names alone, never the owner's at other servers. An entry the store won't let go of is found under no name an account has.
  What 0.19 kept, under a name without the user, is looked at only when nothing is under the full
  name, for the owner's own mailbox alone, and never once that account was changed or removed, had a newer one, or
  remembering was turned off: a hash of the name then says that it ended, in the sealed part of `ui.json`, and while that part
  can't be read no such name is used (`crates/ui-egui/src/secret_read.rs`). A user name changed in the mailbox file by another program
  while such an entry still waits can't be told: it goes to the same address at the same servers.
  Secrets from before names had servers move once, for the mailbox the window starts with.
- A mailbox opened from a file (File › Open, a double-click, a drop) is **unconfirmed** until the
  owner has seen where each of its accounts connects and confirmed it (`crates/ui-egui/src/unconfirmed.rs`).
  Nothing of it reaches a server: no automatic Send/Receive, no quiet push, a manual Send/Receive
  asks the owner to confirm, its Outbox is not sent, its changes wait, its rules do not run, and
  nothing is signed in for it. A bar says so and lists the servers; `ui.confirmServers` is the
  owner's yes (an agent needs the owner's say, class `accounts`). The yes is kept in `ui.json` for
  that file and a SHA-256 fingerprint of its accounts' addresses, kinds, servers and users: change either
  and the owner is asked again. The owner's own mailbox and one named with `--mailbox` are never
  unconfirmed, nor is a file with no account that connects to a server.
- The yes is for servers, not for what came with the file. Whose word a file is goes by who wrote it
  last: this installation notes what each mailbox came to as it saves it, in its settings and as hashes
  (`store::own`). A file as the newest save left it, in its place, holds nothing of anybody else's. An
  earlier save given back (by a cloud folder, a backup, somebody who can write there), or a copy elsewhere,
  is held as an earlier state: what waits in it may have gone already, and would go again. What waits in any other, one
  put in the owner's own mailbox's place included, is **held** as it is read, before anything acts on it
  or saves it: messages in an Outbox until Send Again, whatever the file says of them or of why they are held, by
  a note MailCraft makes itself and only the owner's yes takes off (`Message::held_from`); a message
  anywhere else in it the same from the moment something puts it into an Outbox (`Mailbox::may_go`,
  which every way to send asks, says no until the owner let that very message go); its changes, to
  events, contacts, tasks and rules by the item and to its mail, folders, categories, reminders and
  snoozes by one switch (`mailcraft_model::FromFile`), until the owner has seen them, what each
  does, for which account and servers and who may be written to (past 500 of a kind, how many more), and
  sends or discards them (`sync.sendHeldChanges`). Every command that lets go of any of it (that answer,
  the one for the rules, Send Again, Send of a message that came with the file, held or not, in whichever
  folder it lay and however often it was saved since, Resend Message of a held one, rules run while the file's are off) is refused where commands run, unless the window says
  that it is the owner's own hand, or their yes to an agent's question about that very command, which
  says that it came with the file. Nothing sent to the control channel is: no click or key on any button,
  no script's command, whatever an agent was allowed. The command line is the caller's own hand. What the file claims of a server and a later run would act on is taken
  back. Changes the owner makes to that mailbox's mail while the switch is on wait with them; mail they
  send from it goes as ever.
- The file's rules on this computer and its Safe and Blocked Senders leave arriving mail alone until the
  owner has seen them and turned them on (`sync.useFileRules`, never an agent's), unless they are as last
  saved here. In a file without a server account too: one may be added.
- A file may name any number of changes of any number of people. Holding them costs what the file is large:
  they are counted, not copied, and those beyond the most MailCraft itself keeps waiting are left out and
  said (copies and moves of mail have no such limit, and are all held). They are settled against the
  mailbox once the owner lets them go, not before; those that no longer fit are then named or counted.
- An address or a server's name in it may be of any length. One longer than any that can be used is said
  to be that where the servers are confirmed, not shown, and such a mailbox can't be confirmed.
- At the first start after the update that began to keep notes, the mailbox in its own place is taken for the
  owner's: its rules go on, what waits in it is asked about once. One named on the command line is not.
- Who can write this installation's settings folder can make a file pass for its own; that is the owner's
  own user account, which could as well change the mailbox of a running MailCraft.
- Nothing from before the yes, or the opening, can be undone to. An Outbox follows no folder of a
  server, whatever a file says: it is neither downloaded into nor sent from as one.
- `mailcraft-cli sync` has nobody to ask: it refuses a mailbox written elsewhere with mail or changes
  waiting, or rules that sort arriving mail, unless `--mine` says all of it is the caller's.
- No rule moves or copies mail into an Outbox, or a folder under one, whoever made it: `rules.add`
  and `rules.fromMessage` refuse it, and applying rules skips such a target (a rule from a file or
  an older version), so incoming mail is never relayed by the owner's SMTP account
  (`Mailbox::is_send_queue`). A rule never deletes mail permanently: its Delete puts mail in
  Deleted Items, and mail there already, or of an account with none, stays where it is. A rule
  that can't yet tell whether it applies to new mail not downloaded waits until the message is
  here whole, and so does one that copies it into another account's folder; the rules after it
  act meanwhile, but one that moves the message into another account waits with it, and nothing
  is moved or copied into another account after a rule that still can't tell once the message is
  here, or at Run Rules Now. Nothing is copied of mail its server had before it was read here (a
  first download, older mail, a mailbox the server numbered anew), nor of mail moved into the
  Inbox on another device while the folder it left still holds it here, known by its Message-ID;
  one with no Message-ID, or whose folder was read without it first, is new mail and may be
  copied again. The rules leave a shared mailbox's mail alone, Run Rules Now too. A sender
  chooses part of what a rule reads: the words, the header and, for mail of an IMAP account or
  brought in from a file, the categories, which the message's own `Keywords` header gives, as
  classic Outlook keeps them on such mail; a Microsoft or Exchange server removes a sender's
  categories as mail arrives unless its administrator says otherwise (`ClearCategories`), and a
  Microsoft account's categories are its server's. So a rule that moves or copies mail into
  another account by a category does so on a sender's say-so there, as one by a word does.
- An agent is asked before it deletes a contact, task, event or category (class `delete`; none
  has a Deleted Items to come back from), and before an Undo or Redo that would put back the
  accounts, rules or signatures of before. The question shows the call in full: one too long to
  show (`MAX_QUESTION`) is refused, never cut; a calendar question names the event and the people
  it writes to. What a yes reaches is listed whole, never cut to "and N more": a send names
  every recipient on its line (To, Cc, Bcc), and so does each message put in an Outbox, sent
  again or given another time to go (a yes to a move there is held to the recipients shown); a
  forward, a meeting's invitees, the organizer an answer goes to, whom an undo writes to, the
  contacts merged or moved, the senders put on a junk list and the addresses keys are imported
  for are named each one. A test holds every command asked as a send to it. Every param a call gives
  is in its question: in words, or else as it came (`crates/engine/src/agent/said.rs`), so that one
  added later can't be left out; tests go through every command that asks. A number of messages that
  are deleted or moved is said with their subjects, all of them while they can be read and else the
  first three: the yes reaches the messages named in the call, which stay as they were counted.
  Messages that go onto another account's server or where others read them are named one by one,
  whatever their number. What a call names by its number is said by its name
  (`crates/engine/src/agent/named.rs`). Text of a message, a file or the agent can't end the quotation
  it stands in, and a character that shows as nothing or turns the line round is written as its
  code, so an address can't pass for another (`agent::plain`, `agent::address`); tests put such text
  everywhere in a mailbox and in every param. A yes about messages is held to what they say and whom
  they go to, as shown (`bind.rs`).
  Where the owner's data ends up decides what is asked, not the command: on another account's
  server (a draft that holds what another account has too, `Compose::carries`), or where others
  read it (`crates/engine/src/agent/others.rs`), and a place its server hasn't said is the account's own
  counts as somebody else's: a mail folder, a calendar, an address book. What was done is compared
  with that after every command.
  A draft is sent by Send alone: none is moved or copied into an Outbox that sends what it holds.
  `ui.copyDiagnostics` is not available to agents.
  An agent may show the calendar in another zone, mostly unasked (`view.timeZone`), and the time it
  gives for an appointment is by that zone's clock, or by one the call names (`startZone`). So a
  time in a question is the one the command takes, with the clock's name when that isn't this
  computer's own, and of a time shown twice as the clocks go back, which of the two. The yes holds
  only while the calendar's zone and the computer's are the ones it was asked by
  (`crates/engine/src/agent/clock.rs`).
  Undo and redo put back what the step changed (mail, contacts and events that downloads changed
  since stay as they are now: #605, #1674), so they are classed by what the step would bring back or
  remove, strongest first: accounts, a meeting change that writes to people (`send`), contacts,
  events, tasks, calendars, categories or messages removed (`delete`), rules and signatures (`settings`).
  On a Microsoft account whose categories are kept in step with Outlook, an agent is asked
  (`send`) before it writes a category there: one kept on this computer only sent there, a rename
  of one that is there already, a name new to the list (given to an item, or by a rule) or another
  colour; so is an Undo or Redo that would make one there again or give one there another colour,
  and one that would have a category deleted there is asked as `delete`; the question names the
  category.
  A copy that the server of a Microsoft account (Outlook.com, Microsoft 365) or an Exchange
  server account has made goes to Deleted Items on undo and is not counted as a removal; on any
  other account (IMAP, JMAP, one on this computer) the copy is removed and `delete` is asked. A step
  that puts back the accounts (or a change that writes to people) and also takes away messages,
  drafts, contacts or the like is asked about once: the question names those too, and a yes
  covers `delete` for them; `--allow accounts` alone doesn't. The yes holds for that step and
  what it would take away when asked: another step meanwhile, or a message or contact that came
  down since, and the yes is refused.
  An undo or redo that puts a message on its way onto another account's server again, or
  changes the rules and leaves a rule switched on that copies or moves mail there, asks `send`
  and names that server (#566).
  So does one that puts an appointment on its way to an account's server that doesn't have it
  now: a copy or a move onto another account's calendar, redone after the owner took it back.
  `ui.copySelection` (text the owner selected in a message) is never for agents, as
  `ui.copyLinkAddress` is; saving or sending an appointment in its window
  (`ui.eventWindow` `do`) runs later as the owner, so it asks `send` and the question names the
  people invited.
- **A question is answered only once it could be read.** The buttons of an agent's question do
  nothing until that question has been on the screen for half a second without a break: over
  everything else in the main window (it is brought to the top in each frame), in a window that has the
  keyboard and that the system doesn't call minimised or covered, with its buttons standing still.
  Each question is timed for itself, the time starts again when one of these stops being so, and a
  press that began before then counts for nothing. A click, a tap, a screen reader and Space wait
  alike. Enter and Escape say no, as before. Until the owner has answered, an agent only reads
  (the next point). A window of another program that covers part
  of this one without taking the keyboard isn't noticed, and where drawing alone takes more than a
  second a frame the buttons may stay off: Escape still says no.
  In a question of the window's own, the button that deletes, discards, switches or sends waits in the
  same way, unless the owner's hand brought up that dialog (`crates/ui-egui/src/agent_gate.rs`:
  `OnScreen`; tests in `agent_answers_tests.rs`, `agent_questions_tests.rs`).
- **The window's questions are the window's to ask, and the answer is for what they asked about.** An agent
  brings up none of these questions by name. By default no command of an agent's brings up a dialog that can
  change anything; one that was allowed everything a dialog can do may open it, except over a message the owner
  has written in, and never Search Commands, which runs any command (`Dialog::runs`, which names every dialog
  and what it runs with what it is filled in with, and `agent_gate::dialog_refused`). A question that comes up by
  its input or by a page the owner let it open goes by itself, as a no, when nobody answers. Discard is
  for the message it was asked about, as it was written then, and Send unencrypted likewise: one that
  changed meanwhile is asked about anew, and one that is gone leaves nothing to discard
  (`agent_gate.rs`: `begin`; `dialogs.rs`: `same_message`; tests in `agent_questions_tests.rs`).
- **The gate reads what the command reads.** A number may be written `12` or `12.0`: the request is put in one form
  before anything judges it, and that form is judged, shown in the question, held to the yes and run
  (`agent_gate::gate`, `agent::check`; test `a_number_is_judged_as_the_command_reads_it` over every command an
  agent is asked about).
- **What an agent started or changed isn't mailed by a stray key or click.** A message is marked, and so are its
  draft, its copy in the Outbox and the server's copy of a draft changed in both places; nothing an agent does
  takes the mark off. An appointment's window an agent opened or changed is marked too, and, until MailCraft is
  closed, an item of the calendar it changed. Every button that mails something has one judge. Pressed with the
  keyboard for what is marked, it asks first: for a message with whom it goes to, Bcc too, and its subject, with
  no answer on Enter and a yes for the message as it was then. A click counts only once the button has stood in
  front in one place, in its own window, for half a second since it came and since the agent's last change. What an agent's input
  presses is asked about whatever it would mail. What the owner wrote and no agent touched is asked about no more
  than before (`agent_gate.rs`: `mark_changed`, `send_pressed`, `send_question`; tests in `agent_send_tests.rs`;
  `send_routes_tests.rs` goes over every command that mails something).
- **While the owner answers or types a secret, an agent only reads.** While a question is up, an agent's or
  one of the window's own, and while a window has a field for a password, a passphrase, a PIN, a recovery key
  or a private address and for three seconds after, one gate on every request of an agent's lets through the
  reads it lists and nothing else, whatever the agent was allowed: no input, focus, size, picture, command or
  question. A command or method that is new is refused until somebody lists it. Input sent before is dropped,
  and a command that waited for a download goes on waiting. What is typed after those three seconds goes where
  the keyboard is, as ever (`agent_gate.rs`: `READS`, `held`; `Dialog::asks_for_a_secret` and
  `Dialog::asks` name every dialog, so that a new one doesn't build until it is decided; tests in
  `agent_held_tests.rs`, `agent_questions_tests.rs`). The bars above a message and the list, which can
  stay for days, are no questions, and hold nobody.
- **An agent doesn't wear the owner down.** After a no, or no answer, a question of the same class isn't put up again
  for half a minute, and for twice as long after each further no, an hour at most. An agent with no
  identity of its own can't be told from another: the time is for all of them (`agent_gate.rs`:
  `not_again`).
- **What an agent reads of the settings is listed.** `ui.inspect`, `ui.alerts` and `app.status` need
  no yes, so an agent's answer holds only the fields in `crates/ui-egui/src/agent_settings.rs`, at
  every level, each setting beside a command that is safe for agents. A new field is left out until
  somebody lists it (tests in `agent_settings_tests.rs`).
- **What an agent is given a picture of is listed.** `ui.screenshot` needs no yes either. Mail, the
  calendar, people and tasks and the dialogs in `crates/ui-egui/src/agent_pages.rs` are given; File,
  any other dialog and any menu or list over the window are refused, by what was drawn from when the
  picture was asked for until it is there, and `ui.inspect` then gives no places of controls. A new
  page is refused until somebody lists it. Ordinary views are given as they look: that the
  program works offline, say, can be seen in them (tests in `agent_pages_tests.rs`).
- **The bridge checks the app.** The MCP bridge (`mailcraft-cli mcp --connect`) sends the control
  key only to a program that has proved it holds it: it sends a random nonce and the app answers
  HMAC-SHA256 keyed with the control key over the nonce, a direction label and both ends of that
  TCP connection (`auth.challenge`, [control protocol](control-protocol.md#keys)). A program that
  only took the loopback port, before the app or instead of it, gets neither the key nor a
  request; nor does one on another loopback address (`[::1]`, another `127.x`) that passes the
  challenge on to the app, since the app's answer names the relay's own connection. An SSH tunnel
  is such a relay and is refused as well; for an app on another computer the bridge runs there.
- Counts are bounded as well as sizes. A message keeps at most 2,000 recipients (`To`, `Cc` and
  `Bcc` together; `Reply-To` as many again), 500 categories and 4 MB of header fields
  (`crates/mime/src/parse.rs`, `header.rs`); the reading pane lists the first 50 names and draws 8
  category chips, and a quote under a reply or forward the first 100 names, each with a count of the
  rest. An mbox import takes 200,000 messages and says how many it left (`crates/engine/src/io.rs`);
  one read by its path (`crates/engine/src/import_mbox.rs`) holds one message at a time, of at most
  512 MB, and 64 MB of the file besides, its content going to disk beyond that, and stops where the
  headers would take more than their share of memory.
  A folder of mbox files (`file.importFolderTree`, `crates/engine/src/import_tree.rs`) reads each
  file the same way, with the headers' share counted over all of them: no cap on bytes where the
  mailbox has a file, 1 GB where it has none, 500,000 messages in all, and what is left out is
  said (`stopped`) and fails a script (#3368).
  A `.mailcraft` file is counted while it is read (`crates/model/src/load_limit.rs`): one that holds
  more items (messages, contacts, events, tasks, accounts, folders, categories) than four times the
  body budget allows at a kilobyte each is refused before it uses the memory. Loading keeps at most
  1,000 accounts, 50,000 folders and 1,000 categories, cleans their names, and repairs in time
  linear in the file (`Mailbox::repair`).
- A `.pst` file's distribution list that keeps its members in a stream of their own
  ([MS-OXOCNTC] 2.2.2.2.4, `crates/pst/src/list_stream.rs`) is read within the import's caps: at
  most 4 MB of stream, 4,000 entries looked at and 1,000 members kept, each entry at most 16 KB;
  a count of members the bytes can't hold refuses the stream before anything is read, nothing is
  allocated by what the stream says, a length that runs past the end stops the reading there
  (the members before it are kept and the rest named in the report), and a stream that can't be
  believed is named and left aside. It has its property tests and is fed by the `pst` fuzz
  target.

### Other programs and users on the same computer

- **An open mailbox stays where it was opened.** The mailbox file may be a link, by its owner's
  choice, and is followed when it is opened. Somebody who can write a folder on the way could put
  another link there while it is open, to a file of the owner's, so where it led is kept
  (`standing`, `crates/engine/src/store.rs`). Once the file, or a folder it is in, leads somewhere
  else, nothing is saved over, tidied up, encrypted or removed there: the save fails and says why,
  the changes stay in the window, and the mailbox can be saved under another name; MailCraft closed
  without that, or while the folder is gone, keeps it in a new file with "unsaved" in its name, and says
  so at the next start. A folder that was moved or renamed in the folder it was in is found again (not on
  Windows), and what is read comes from there. No mailbox is begun, or saved under a new name, where a
  link leads to nothing. A name the owner gives to save to is followed as it is then.
  Whatever removes things beside a mailbox asks for its place again right before each file that goes, and
  before each folder it lists, and stops for good once that isn't the same or can't be told (`Ground`; a
  change of encryption, done or undone, looks at the mailbox file itself too, `Watch`). Not closed:
  - the instant between that look and the removal, which goes by name: a folder put there in it can lose
    the one file being removed, when it has a file of that very name (a name that is the hash of its
    content, a pack's number, or one MailCraft gives); where a folder goes whole, as that of a removed
    account's documents, or a half-written one, what is in the folder of that name;
  - writing: a folder swapped in the middle of one save, one import or one change of encryption, after it
    was looked at, may be left files of content, an unfinished copy of the mailbox, or a line in what is
    noted of its encryption (in the clear when encryption is being turned off). Content already there under
    the same name is written again, and a file or link in the place of one of the content's folders of two
    digits gives way to a folder. The mailbox file there is not replaced, but in that same instant before
    it is;
  - a folder that took the very name of the one it was, no link, when that isn't found beside it: that is
    what one put back from a backup, or on a drive that came back, looks like (while the folder above can't
    be listed, nothing is written);
  - on Windows, any real folder that took the place of the mailbox's: folders are told apart there by where
    their path leads alone, so only a link or junction is noticed. A file whose bytes a cloud drive or
    the disk itself holds elsewhere is opened a second time there, by its name, and told to be the same by
    its length and times alone.
  (`crates/engine/src/store_place_tests.rs`, `store_linked_files_tests.rs`,
  `store_names_tests.rs`, `store_ground_tests.rs`).
- **A link beside a mailbox is not followed**, but for its content folder. A mailbox may be in a
  folder that others write to, who can leave a link at any name MailCraft gives a file or folder of
  its own there. A new file is made only where nothing is (`create_private`, `AtomicFile`), and one
  that is there is opened without following a link and looked at through its handle before anything
  of it changes (`open_own`, `crates/engine/src/store.rs`; on Unix `O_NOFOLLOW`, on Windows
  `FILE_FLAG_OPEN_REPARSE_POINT`). The word index, the packs of header lines and what says that a
  change of encryption isn't finished (`.converting`) are also refused when they are a second name of
  another file (Unix only). What is remembered of the encryption (`.encryption`) is read by any of its
  names, as a backup by hard links gives it a second one, and never written through: a change puts a new
  file in its place. A
  link at the lock file's name is replaced by a lock file, unless another MailCraft holds the lock
  of what it leads to. Documents of calendar and contacts servers are neither read, kept nor removed
  through a link, and the mailbox isn't encrypted while one is in the place of their folder.
  `crates/engine/src/store_planted_tests.rs` lists every such name and plants a link at each, and
  `crates/engine/tests/deleting_sites.rs` lists the places that open a file to write or remove one.
- **The content folder may be a link**, by its owner's choice (on another disk): new content is
  saved through it, nothing in it is removed, and the owner is told that. So somebody who puts such
  a link there can have MailCraft add files to a folder the owner can write: message content, named
  by its hash, and packs of header lines, one of which grows at its end when a pack of the number
  the mailbox uses is there already. A file there keeps its bytes, but for one that has the name of
  a piece of content and isn't it: damaged, or of another length, it is written again with the right
  content. One of the same name and length only has its time renewed.
- **Files are the owner's alone:** on Unix the mailbox file and its message content are created
  0600 and their folders 0700 (`crates/engine/src/store.rs`), and so are the settings folder, the
  logs and the pictures kept from the web (`apps/mailcraft/src/logging.rs`,
  `apps/mailcraft/src/picture_cache.rs`); a settings, log or picture folder that an earlier version
  left open to others is closed when MailCraft next uses it. On Windows they live in the owner's
  profile.
- **The temporary folder is everyone's** (`/tmp` on Linux and the BSDs: any user of the computer
  lists it and writes to it), so what MailCraft puts there goes into a new folder that only the
  owner opens: 0700, under a random name, never through anything already at that name
  (`own_temp::TempPlace`, `crates/ui-egui/src/own_temp.rs`). That holds for a window screenshot
  asked for on the control channel without a `path` (the PNG itself is 0600), for an attachment
  being previewed, and for messages and attachments dragged out of the window (on Windows only, where the
  temporary folder is in the owner's profile and has its access). A screenshot stays for the
  program that asked for it and is taken away once it is a day old, at the next start or the next
  such screenshot; the sweep takes only a real folder with a name MailCraft gives, never a link,
  and on Unix only the owner's own. `cargo xtask temp-folder` fails on code outside the tests that
  names the temporary folder and is not listed, with the reason, in
  `xtask/temp-folder-uses.txt`, whatever system the code is for.
- **Secrets are in the operating system's credential store** (Windows Credential Manager, the macOS
  keychain, the Secret Service: GNOME Keyring, KWallet; `apps/mailcraft/src/secrets.rs`), never in
  the mailbox file, `ui.json`, a command line, a URL or a log line. They are `#[serde(skip)]` and redacted
  from `Debug` output (`SyncRequest`, `Tokens` in `crates/model/src/sync.rs`) and from error text. Access tokens are never stored.
  `ui.json` holds the key names of the entries MailCraft wrote, moved or read (`rememberedKeys`,
  names only), so that the full wipe and turning Remember sign-in off delete all of them, whichever
  mailbox they were for, and report any that stay (AU2-18, AU3-18). Those names are sealed with the
  settings: while they can't be read (the credential store is locked, or has another key), turning it
  off deletes the entries of the accounts of the mailbox that is open, says that others may remain, and
  deletes the others once the names can be read, even if it is on again by then; removing an account deletes
  its entries under every name it may have had. A secret belongs to one confirmed account as it
  is: it is kept under that account's own name (its address and its servers, and for an Exchange
  server account the certificate it trusts besides the system's) and read and written by that
  account alone, never looked up by an address. The certificate is part of what the owner
  confirms, and nothing is read from the store, and no server is contacted, for a mailbox whose
  servers are not confirmed, nor for one where two accounts share an address until the owner has
  confirmed it (AU3-02, AU3-03). A Microsoft or Google sign-in goes only to that provider's own mail
  servers, never to this computer outside a test (AU3-19). An own identity provider, whose token goes
  to the account's own servers, never has an address Microsoft, Google, Yahoo or AOL is known to sign
  people in at (`OAuth::check`). Work started for a mailbox (a sign-in, the copy
  before a switch to Graph) records `Session::openings()` and is dropped when another mailbox has
  taken its place; a mailbox waiting for confirmation starts no switch (AU2-15, AU2-16). So does
  every background job of the window, listed in one place (`crates/ui-egui/src/jobs.rs`): each
  Send/Receive (IMAP, Microsoft Graph, Exchange, JMAP, Inbox passes, shared mailboxes), the
  calendar and its check, free and busy times, the to-dos, the rules, the automatic replies and the
  categories.
  When another mailbox takes the place of the open one they are all called off, an answer that
  still comes for the old one is let go of whole, and no answer is taken in for an account under
  the address of the account open now; a shared mailbox's sign-in is checked against its owner's
  address (AU3-08, AU3-09, AU3-10, AU3-21, AU3-V8). A message handed to a server to be sent is
  marked so in the mailbox file first, and the run's answer clears the mark: a message still marked
  at the account's next run (the answer was let go of, or MailCraft stopped mid-send) is held as
  one that may have been sent, never sent again until the owner says so (AU3-26). A
  `mailto:` link handed in from outside saves a message with changes to Drafts first (AU2-19).
- **The owner's own private keys** (#30; File › Options › Security). An imported key never
  passes through a command: the window reads the file the owner picked and hands it, with a
  `.p12`'s passphrase typed into the import dialog, to the host in a job, never in a command's
  params, `ui.json`, a log or an error. The rules are in one place
  (`crates/engine/src/private_keys.rs`): an OpenPGP key must have a passphrase, and not an empty
  one (each secret part is tried with an empty passphrase, its key derivation capped); a `.p12`
  kept by MailCraft must have its private key encrypted in the file, not only under its MAC; the
  file holds one secret key and nothing else, since the whole file is what is kept; and no RSA
  private-key operation runs in the process (an OpenPGP key with any RSA part, a subkey for
  encryption too, is refused, and a `.p12`'s kind is its private key's own PKCS #8 algorithm and
  curve, its certificate required to match it). What passes is kept as it came, still protected
  by its passphrase, in the operating system's credential store under `key:openpgp:<fingerprint>`
  or `key:smime:<sha-256>` (S/MIME only on Linux and FreeBSD: on Windows and macOS a `.p12` goes
  into the certificate store or the keychain, which keep it themselves), at most 64 of them, and
  nothing is kept that the page doesn't list; nothing is kept where there is no credential store.
  `ui.json` holds only their public facts, and removing MailCraft's data deletes them from the
  store. A key is removed, and an OpenPGP key marked Verified, only by the owner's own click: the
  commands are never an agent's, and the buttons don't answer input the control channel
  injected (`MailApp::driven`), so an agent allowed to click can't do either. Marking the owner's
  own key Verified on import covers only the User IDs that are the mailbox's accounts' addresses.
- **GnuPG is run, never a shell** (`apps/mailcraft/src/own_keys/gnupg.rs`): `gpgconf
  --list-components` names `gpg`, and `gpg` lists the owner's secret keys and the User IDs it
  holds valid, with fixed arguments and no input, for at most 20 seconds and 4 MB of output (a
  program that runs longer or writes more is stopped and said not to work), and its colon
  listing read for a few fields with every value bounded. Validity is asked under GnuPG's direct
  trust model whatever its options say (`--trust-model=direct`), so that a key counts as Verified
  only by what the owner set on that very key in GnuPG, never through the web of trust, TOFU or
  `trust-model always`; it is asked at start, by Refresh, and when the window comes back to the
  front, at most once a minute.
- **The control channel** (only when started with `--control`) listens on `127.0.0.1` only, and every
  request must carry a key: 32 random bytes from the operating system, written to a key file created
  0600 on Unix and compared in constant time (`apps/mailcraft/src/control_server.rs`,
  `crates/control-key`). Another user can't drive the app; another program running as the owner
  can read the key, which is the next item's problem.
- **The hand-over between two starts** (#505). A second start on the mailbox file a MailCraft
  started with doesn't open it again: the first start holds a lock beside it (`<mailbox>.lock`, let go of by the system however the
  program ends) and listens on `127.0.0.1`, on a port the system picks, for a later start's one
  line; the port and 32 random bytes from the operating system are in `<mailbox>.instance`,
  created 0600 on Unix (on Windows with the rights its folder gives) and removed on exit. A later
  start (a second click, a `mailto:` link, a file opened from the file manager) connects only to
  loopback and first has the listener prove it is the window that wrote that file: it sends a random
  nonce, and the window answers HMAC-SHA256 over it and both ends of that connection, keyed with the
  key, as the control port answers the MCP bridge. The nonce comes with the same made with the two
  ends the other way round, which shows the window that the start has the key: it answers nobody
  else, and keeps that connection's place from its first line on. Only then does it send the key and what it was
  started with, and exit. After a crash the port may be another program's, another user's even: that
  one can't answer, and is told neither the link nor the file's path. In a folder others can write to,
  the `.instance` file itself may be somebody else's, with a key of theirs. So a start hands a link or
  a path over only by one that is judged to be this user's alone: on Linux, macOS and the BSDs by the
  owner and the mode of the file it opened (0600, and not on a volume of which macOS ignores the
  ownership); on Windows by its folder, whose real path must be in the user's profile or MailCraft's
  settings folder, so that a mailbox kept elsewhere, on `D:\` say, is handed none. Else it says so,
  and the owner opens the thing from the window. A start with nothing to open then sends only that it
  was started, without the desktop's token, which brings the window forward. A link in the file's
  place, or a file with a second name, is refused altogether. Whoever takes the mailbox's
  lock, a window or `mailcraft-cli`, removes an `.instance` a run that is gone left behind. An older
  MailCraft that is still open can't answer either and is handed nothing. A key is compared in
  constant time, and a line without the right one changes nothing. What is handed over is hostile input:
  one line of at most 1 MB, at most 256 things of at most 32 KB each, and each kept only when it
  is a `mailto:` link (which the compose command reads as RFC 6068 says, taking only the
  recipients, the subject and the body, without line breaks in a header) or the whole path of a
  message, calendar, contact, mbox, `.mailcraft` or `.mailcraftshare` file that is there and can be
  read, at most 32 message files at a time; anything else is dropped, and only how many is logged. The desktop's
  activation token the later start was given (`XDG_ACTIVATION_TOKEN`, else `DESKTOP_STARTUP_ID`;
  Linux and the BSDs, #1059) goes with it as one more field, kept only as opaque text of at most 4 KB
  without control characters or spaces, never logged, so that the window may come forward under
  Wayland; a bad one is dropped and the links still open, and an older MailCraft ignores the
  field. A file is opened
  once, without waiting (`O_NONBLOCK` on Unix), checked through that handle to be a regular file
  and read from it (`mailcraft_engine::io::read_regular_file`), so a pipe or device swapped in
  for it is refused rather than read or waited on; every open of a `.mailcraft` file
  (`store::open`) goes the same way. Windows has no such flag: there a named pipe's path is
  refused only once it is open. A message file is put into the local folder Imported, never a
  server's folder, Drafts, the Outbox, Sent, Junk or Deleted Items, as a read, received message
  that is never a draft (a file that says it is unsent too), selected and shown in the list, and
  opens read-only in a window of its own. Opened again it is the copy already there: the same
  Message-ID and, when that copy keeps the SHA-256 of the file it came from, the same SHA-256; a
  copy without one by its Message-ID alone. The SHA-256 is kept in a header of MailCraft's own,
  `X-MailCraft-Opened-File-SHA256`, which no message brings in (the MIME reader drops it, and
  every import too) and which, like the meeting-answer note, is never written into a saved file,
  an mbox, a server's copy or what is sent (`crates/mime/src/write.rs`). A calendar or
  contact file is imported only when the owner answers the window's question (an agent names no
  file to import). What another program shared (`*.mailcraftshare`, #3374) starts a new message with
  the text and the files that are in it, and does nothing else: it names no path, so nothing on the
  computer is attached that isn't in the file itself; a recipient, a sender or anything else it says
  is not looked at; nothing is sent, opened or fetched, and the message being written is saved to
  Drafts first. It is one file, read through one handle and taken whole or refused, with the sizes it
  gives checked before anything of that size is read: at most 200 files, 64 MB each and 256 MB
  together, 100,000 characters of text, 20 web addresses, each `http` or `https`; names lose their
  folders and the text its control characters (`mailcraft_engine::shared`). No web address opens
  one. Another user can't reach the window: the key file is not theirs to read. A start that finds the lock held but nobody answering says MailCraft is
  already open and does not open the mailbox twice; it gives a listener a few seconds for a whole
  answer, however slowly that comes, so one that stalls can't hold it. A crashed run's lock is gone. The sample mailbox and a run without preferences that names no
  `--mailbox` take no lock and don't listen at the start (`apps/mailcraft/src/single_instance.rs`). A
  `.mailcraft` file the window opens later (File › Open, a recent one, a drop, a hand-over) or saves
  to has its lock taken first, before anything is read or asked, while the open mailbox's is still
  held; one another window has open is refused and the open mailbox stays as it was. Once the
  window has the other file open, later starts are told of it and the old lock is let go of; after
  File › New nothing is held (#517).
- **Other apps on the phone** can hand MailCraft for Android a `mailto:` link (a web page can too), a
  share (text, a subject and files) or a calendar file of at most 2 MB. Nothing of it is sent, or
  added to the calendar, by itself. (A share with files is saved to Drafts after a moment, as any
  message being written is.) A link or a share only starts a message: the link is read by the core as RFC 6068 says;
  of a share, 100,000 characters of text and 20 files are taken at most, 25 MB each and 50 MB
  together, each only from another app's provider (never a `file:` address or MailCraft's own),
  its kind told by its bytes and its name made one plain line. A calendar file is read whole or
  refused, and added only after a yes to a question that names it, counts what it holds and says
  how many events it replaces; a second one meanwhile is turned away. So that no tap meant for
  another app answers for the owner, that yes, and Send or Discard in such a message, count
  only after a second on screen and in focus (no second again once the owner typed in a message
  that had been), and never by a touch through or under another app's window (`OutsideQuestion.kt`).
  An answer begun with Reply on a notification is such a message too. An app that keeps a window over
  MailCraft can so hold these up, which the phone says; it can't answer them. This holds,
  and is tested, for what another app hands over.
- **Idle connections to the loopback ports.** Any user of the computer can connect to the hand-over's
  port and the control port. A connection that has not shown the key gets little: at most 16 per
  port at a time, and one more takes the place of the one that has waited longest, so that idle
  ones neither use up threads and file handles nor keep the owner's own out; of its line only the
  fields that show the key are kept, so that it takes no more memory than its own 1 MB; one deadline for the
  whole request (5 seconds for the hand-over, 30 for the control port), not one per byte; and a
  listener that rests 100 ms when the system has no connection to give. Connections that showed the
  key keep their place, at most 32 per port (`apps/mailcraft/src/loopback.rs`); a later start and the
  MCP bridge show it in their first line, before they send anything to be done. Until that line is
  read, somebody who opens new connections fast enough can have theirs sent away too: nothing was
  asked by then, and they connect again, a start for 8 seconds and the bridge for 5, and then say
  that MailCraft wasn't reached. Somebody that fast can slow these two ports down, as anything
  that uses up the processor does.
- **Agents on the same computer.** The agent gate ([MCP](mcp.md#agents-get-only-what-the-owner-allows))
  binds agents that reach MailCraft only through MCP. The control channel takes a request without
  the bridge's `agent` marking for the owner's own script, so an agent that can run a shell or read
  files as the owner (it could read the control key in the settings folder, or the mailbox file
  itself, or run `mailcraft-cli`) is outside the gate. Run such an agent as another user or in a
  sandbox, and don't start the app with `--control` while one is around. With
  `--control-agents-only` every control request is an agent's, allowed nothing in advance, so the
  running window can't be driven past the owner's question; the mailbox file and `mailcraft-cli`
  stay within such an agent's reach.

### A supply-chain compromise

A malicious or vulnerable dependency, GitHub Action or build step.

- **Dependencies:** `cargo deny check` ([`deny.toml`](../deny.toml); `cargo xtask deny`, a job of CI
  that `ci-ok` requires) fails on a RustSec vulnerability, allows only OSI-permissive licences (no
  GPL, LGPL or AGPL), and only crates.io as a source. `Cargo.lock` is committed, and CI and the
  release build with `--locked`, so the lock that is audited is the one that ships. The same
  check runs daily on a schedule (`audit.yml`, the workspace and `fuzz/`'s own lock), and Dependabot
  alerts report known vulnerabilities in crates; crate updates are made by hand. `.github/CODEOWNERS` asks the owners to review the workflows,
  packaging, xtask, the lock files, the updater and the agent gate.
- **Workflows:** every third-party action is pinned to a full commit SHA, kept current by Dependabot
  with a week's cooldown (the shared `craft-common-actions` workflows by hand); checkouts don't keep credentials; workflows get read-only permissions
  unless a job needs more; the release passes its signing secrets by name, not `inherit`.
- **Release signing:** the signing secrets are kept in the protected `release` environment, which
  accepts the branch `main` only and has required reviewers (the release allow-list), so each job
  in it waits for one of them to approve it. That approval is the boundary: GitHub enforces it
  outside the repository, while the workflows, the allow-list and `cargo xtask workflows` are
  repository code that anything merged to `main` can change. Only the jobs that sign, and the one
  that makes the release, run in it, on a release run alone. No tag starts a build: a release run
  is started by hand on `main` by someone on the allow-list (`packaging/ci/release-gate.sh`, a
  second check), and only when CI's own `ci-ok` passed on its commit and its version is not
  published (checked by the first job, which the others need); every job that signs runs the
  same gate first, so a re-run by anyone else stops too. A test build is unsigned and gets no
  secrets. The draft has no tag; only a repository admin can publish it (the `v*` tag ruleset),
  and immutable releases keep a published release as it was. The tag and the notes are not public
  before Publish; the run's log and summary are, and its artifacts for at most a day. A stolen
  account on the allow-list can start a run and approve it itself, so it could sign a draft of
  `main`, but not publish it unless it is also an admin's. Dependencies are compiled in a
  step with no signing secret in its environment (Windows and macOS builds, and `xtask`, which
  signs the checksums), and the secrets reach only the step that signs; release builds use no build
  cache. The workflow makes a draft release, which an admin publishes by hand.
  [zizmor](https://docs.zizmor.sh/) checks the workflows on every change to them, and
  [OpenSSF Scorecard](https://scorecard.dev/) scores the repository weekly.
- **Build tools:** the shared workflows are pinned to full commit SHAs too, and every tool the
  release downloads by URL (nfpm, appimagetool and the AppImage runtime, the Artifact Signing
  client, rustup-init, wasm-opt) and WiX (a NuGet package) is an exact version checked against a recorded sha256 before
  use; trunk runs offline. Every release file gets a build provenance attestation
  (`gh attestation verify <file> -R UCSLabs/mailcraft`).
- Pure-Rust TLS (rustls), and no handwritten JavaScript.

## Assurance case

Why MailCraft's security requirements are met, and the evidence for it.

**Claim.** MailCraft keeps the owner's correspondence and sign-ins confidential and intact against
the adversaries above: nothing in a message runs or reaches out by itself, sign-ins never leave
memory or the operating system's credential store, and hostile input never crashes it or
corrupts the mailbox.

**Threat model.** The assets and adversaries above, each with the mechanism that answers it and
the file that holds it.

**Trust boundaries.** Everything from outside is hostile and checked where it crosses in:
messages and attachments (`crates/mime`, `crates/html`, `crates/ical`, `crates/vcard`,
`crates/charset`); mail servers and Microsoft Graph (`crates/proto`, `crates/net`); the web, for
pictures the owner asked for (`mailcraft_net::pictures::fetch`, the only way out but for the account's own server, `crates/jmap/src/pictures.rs`); mailbox and
settings files (`crates/engine/src/store.rs`); commands from the control channel and MCP
(`crates/engine`, the agent gate in `docs/mcp.md`).

**Secure design principles applied.**

| Principle | How |
|---|---|
| Least privilege | Agents get only what the owner grants (Safe, Owner, Never); the Microsoft permissions are only those used, optional ones asked for by themselves; settings, logs and kept pictures are for the owner alone |
| Fail-safe defaults | Pictures from the web off; an unencrypted connection only to loopback; a missing STARTTLS is an error; an update that doesn't verify is not kept |
| Economy of mechanism | No web view, no script or CSS engine: HTML becomes display blocks from a short whitelist (`crates/html/src/style.rs`) |
| Complete mediation | Every action is a command through one registry, whichever surface asked for it; every picture through one fetcher, checked on every redirect |
| Separation | The engine does no I/O with servers; the host does it on a background thread and the engine only applies results |
| Input validation | Sizes, counts and depths clamped; `get()` instead of indexing; strings sliced at character boundaries; CR, LF and NUL stripped from headers |

**Common weaknesses countered.**

| Weakness | Countered by |
|---|---|
| Memory safety (CWE-119, -416, -787) | Rust, with `unsafe_code = "forbid"` in every crate |
| Crashes and panics (CWE-248, -400) | No `unwrap`, `expect` or `panic!` in production code (denied by lint); a command that fails leaves the mailbox as it was |
| Injection into headers and protocol lines (CWE-93, -113) | CR, LF and NUL stripped from every header value and protocol argument |
| Cross-site scripting and active content (CWE-79) | No script engine; HTML reduced to display blocks |
| Server-side request forgery from a message (CWE-918) | Pictures only on the owner's say-so, public hosts only, re-checked on every redirect and connection |
| Cleartext transmission (CWE-319) | TLS or STARTTLS for everything of the owner's; rustls, TLS 1.2 and 1.3 only |
| Insecure storage of credentials (CWE-256, -522) | Sign-ins in memory or the operating system's credential store only; redacted from logs and errors |
| Path traversal and deceptive file names (CWE-22, -451) | Every name from mail cleaned before saving: no directions reversed, invisible characters or reserved names |
| Download of code without integrity check (CWE-494) | Updates kept only when MailCraft's own ed25519 signature over `SHA256SUMS.txt` verifies and the checksum matches |

**Evidence.**

- Tests: 2,286, including a test that runs every command with junk parameters
  (`crates/engine/src/tests.rs::hostile_params_never_panic`), property tests that feed arbitrary
  bytes to every reader, and in-process fake servers (`crates/net/src/fake.rs`).
- Fuzzing: a cargo-fuzz target for each reader (`fuzz/`), run in CI weekly and when a reader changes.
- Static analysis on every pull request: clippy with warnings as errors, CodeQL, `cargo deny`
  (advisories, licences, sources), zizmor for the workflows; OpenSSF Scorecard.
- Reviews: changes to sync, the store, sign-in and secrets are read by a code owner
  (`.github/CODEOWNERS`); an external security review's findings were fixed in 0.5.1.
- Vulnerabilities reported privately ([`SECURITY.md`](../SECURITY.md)) are fixed and published as
  advisories crediting the reporter.

## Out of scope and known limits

- **Malware running as the owner.** A program with the owner's rights can read the mailbox, the
  control key and, usually, the credential store. MailCraft doesn't defend against its own user's
  account being compromised.
- **An Encrypted message that could have been changed on the way.** S/MIME's usual encryption
  (AES-CBC, 3DES) can't tell whether its bytes were changed, and a changed copy can be made to put
  what the message says into a web address. So what such a message opened to fetches nothing,
  whatever the owner says, and none of its links leads anywhere, on text or on a picture
  (`Message::links_inert`; the bar above it says so, and where a link would have led is told as
  plain words under the pointer). That holds for honest mail sent so too. The
  phone opens no Encrypted message.
- **No end-to-end encryption yet.** Messages are protected in transit (TLS) but not end to end:
  S/MIME and OpenPGP signatures are checked where a message is read (S/MIME without a revocation
  check), but signing and encrypting what is sent, and opening encrypted mail, are not built
  (#30).
- **The mailbox isn't encrypted at rest unless its owner turns that on** (File › Info; desktop only).
  Off, it relies on the operating system's disk encryption (BitLocker, FileVault, LUKS, GELI). On,
  the mailbox file, content, header blocks and calendar documents are sealed (AES-256-GCM) under a
  key in the system's credential store, against somebody who has the disk or a copy of the files.
  It doesn't protect against a program running as the owner, who can ask that store; it doesn't
  cover MailCraft's settings, downloaded pictures, opened attachments, logs, or what is exported or
  saved; sizes, counts and times of files show; an earlier state of the whole mailbox put back isn't
  noticed, but a file in the clear put in its place isn't opened until its owner says so. What couldn't
  be removed, or may be another mailbox's, is listed in File › Info while it is there. What was in the clear before it was turned on is deleted, and may survive on an SSD, in
  a snapshot or in a backup. With the key and the recovery key both lost, the mailbox is lost.
- **Builds not signed by Windows or macOS.** Releases carry MailCraft's own signature over their
  checksums, which the program checks before it installs an update, but the Windows and macOS
  builds aren't code-signed yet, so the systems warn before running them; check a first download
  against the release's checksums. For that reason a macOS copy doesn't install updates by itself
  (#497): it says a new version is out and links to its page, until the builds are signed with a
  Developer ID and notarized.
- **Message-IDs are not identities.** A sender chooses a Message-ID, so after a server numbers an IMAP mailbox anew, a deletion or move that waits is made again only on the one arrival with that id that also has the same date, sender, subject and recipients; otherwise it is dropped and the owner told. A Graph forward's attachment is taken for the owner's only when its bytes match, and a saved draft is written whole before it is sent, so an edit made on the server meanwhile is not sent. A Microsoft server's Outbox is an ordinary folder: only mail queued on this computer is sent.
- **The web build** runs in the browser's sandbox and inherits the browser's security; it has no
  connection to mail servers of its own. Links open in a new tab with `noopener,noreferrer`
  (only `http`, `https`, `mailto` and `tel`), its headers send `Cross-Origin-Opener-Policy:
  same-origin`, and a `?sample` or `?empty` start never writes the mailbox kept in the browser.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2027-01-01 | minor | What the window lets go of when another mailbox is opened or an account signs in otherwise: shared mailboxes' sign-ins, the open dialog, a password being typed, late answers; a remembered secret's name holds the user too |
| 2027-01-01 | patch | what goes in the shared temporary folder (a screenshot taken without a `path`, an attachment being previewed, messages and attachments dragged out) is in a new folder only the owner opens; `cargo xtask temp-folder` refuses any other use of that folder |
| 2027-01-01 | patch | What another app can hand MailCraft for Android (a link, a share, a calendar file), and what it takes before any of it counts |
| 2027-01-01 | minor | The links of mail from the owner's own address are checked unless the account's own server vouches for it or this program sent the same message from here |
| 2027-01-01 | patch | What waits in a mailbox file this installation did not write last (mail, changes and rules) is held as the file is read, wherever it lies, until the owner has seen it, and so is an earlier state of their own; holding costs no more than the file is large; each save is noted in the settings to tell |
| 2027-01-01 | minor | Loopback ports: how many connections without the key are kept, for how long, and which goes when one more comes |
| 2027-01-01 | minor | The hand-over between two starts: the listener proves it is the window before it is sent anything, and whoever takes the lock removes a stale `.instance` |
| 2027-01-01 | minor | What an encryption that can't tell a change opened to has no link that leads anywhere, as it fetches nothing |
| 2027-01-01 | minor | The MCP bridge keeps its place from its first line on, and what happens before that; little is kept of a line before the key; a later start hands links and paths over only by an address file judged to be its user's alone, by owner and mode or, on Windows, by its folder; an SSH tunnel counts as a relay |
| 2027-01-01 | patch | An agent's question shows every param of its call, in words or as it came, and a draft isn't moved or copied into an Outbox that sends by itself |
| 2027-01-01 | patch | An agent's question names what it is about and can't be written into by the text it quotes; what is asked goes by where the owner's data ends up, and a place nobody said is the account's own counts as others' |
| 2027-01-01 | minor | An agent's question is answered by hand only once it could be read; meanwhile, and while a secret is typed, an agent is let through to listed reads only; every question of the window's own holds an agent too, and its answer is for what it asked about; by default an agent opens only dialogs that change nothing; what it wrote or changed is asked about before the keyboard mails it, and its own input mails nothing unasked; a no holds for a while; what an agent reads of the settings, and what it is given a picture of, is an allow-list |
| 2026-12-31 | patch | What a Digital signature's result is given over: all that is kept of the message is what the bytes it came as say, with no signed file missing, or the result is `notAsItCame` (`partRemoved` when a file was removed here) |
| 2026-12-30 | minor | An open mailbox stays where it was opened, and a link left at a name beside a mailbox is not followed, but for its content folder |
| 2026-12-29 | minor | #3374: a file with what another program shared starts a new message; what it may hold, its limits and what it can't do |
| 2026-12-28 | minor | #3368: the bounds of a folder of mbox files read as a stream |
| 2026-12-28 | patch | #3264: the ten seconds a picture's server is given over `https` are counted from when its name was looked up |
| 2026-12-28 | minor | #1996: Always Cc: who gets a copy of an account's mail is on the Cc line before anything is sent, and an agent changes it only on the owner's yes, shown every address |
| 2026-12-28 | patch | #1059: the hand-over between two starts carries the desktop's activation token (checked, capped, never logged) so the window can come forward under Wayland |
| 2026-12-27 | minor | #3366: the bounds of an `.mbox` import read as a stream |
| 2026-12-27 | patch | #3252: a mail server's word on a sender is read from every `Authentication-Results` it wrote above the hop at which it took the mail in; nothing counts as a pass in a message some of whose header lines were left out as it was read |
| 2026-12-27 | patch | #3231: Add Account sets a domain that names its IMAP server itself (SRV records of RFC 6186, or its own autoconfig document) up as IMAP, without asking whether it is an Exchange server; the page with those servers offers the Exchange server |
| 2026-12-26 | patch | The revocation lists Android fetches over plain `http`, and what somebody on the way can do with them |
| 2026-12-24 | patch | a time in an agent's question is the one the command takes, with the clock's name when it isn't this computer's own, since an agent changes the calendar's zone unasked; the yes holds only by the time zones it was asked by |
| 2026-12-24 | patch | #3216: an Offline Address Book named under another host is asked for by its path on the account's own server alone; a 401 for it after Autodiscover took the sign-in never forgets the password |
| 2026-12-24 | patch | AU3-15: a picture the body hides in every look of the message is listed as an attachment (#2806) |
| 2026-12-23 | patch | A hostile sender's read-receipt request: never answered, by MailCraft or by an Exchange server for it; what a server older than Exchange 2013 SP1 may still do |
| 2026-12-23 | patch | an agent's undo or redo that puts an appointment on its way to an account's server that doesn't have it asks `send` |
| 2026-12-23 | minor | #3227: a GIF plays only on the owner's click, decoded within the caps on pictures by a thread of its own |
| 2026-12-23 | patch | #3074: an own identity provider's addresses are never a provider's known sign-in |
| 2026-12-23 | minor | Dependabot opens one grouped pull request for actions and none for crates: its alerts cover crates, not actions pinned by SHA |
| 2026-12-23 | patch | GHSA-hjjv-cgj7-696q: any armour header in an inline signature's block, a program's own `Version:` too, and a `Hash:` line longer than a program writes, make the message at best partly signed |
| 2026-12-23 | patch | A yes to a picture over plain `http` is only for servers without `https`, also where one leads to another |
| 2026-12-23 | patch | a picture's server that had less than ten seconds left to answer over `https` isn't asked over `http` |
| 2026-12-22 | patch | #3178: autocomplete ranks by recent sends, and puts an address a delivery report says does not exist last; a report counts only for a message sent to that recipient within a week of it, in Sent Items, never from Junk E-mail |
| 2026-12-22 | patch | GHSA-fq73-px8r-vrp4: an OpenPGP or S/MIME signature is of the whole message only when the pane shows the text, HTML and files that were signed (files by name, type and bytes, a file sent as text also in LF lines) and nothing else; an inline one with anything unsigned in it that could hold a sender's words (an armour header, its base64, a dash, a character set, much blank space) is at best partly signed; a signature's part is never opened as TNEF; the header isn't signed |
| 2026-12-22 | minor | The mailbox can be encrypted at rest, off by default: what that covers and what it does not |
| 2026-12-22 | patch | B11: pictures over plain `http` only after `https` failed and the owner said so |
| 2026-12-22 | patch | The minimum under the threat model is CASA and DASA |
| 2026-12-22 | patch | Encrypted mailbox: a file in the clear put in its place, and what stays in the clear beside it |
| 2026-12-22 | patch | Turning Remember sign-in off while the settings can't be read: what is deleted at once, and what later |
| 2026-12-22 | patch | Plain `http` for a picture: only when no encrypted connection to its server can be made |
| 2026-12-20 | patch | #3056: an account's aliases are the owner's own addresses, like the account's, for the sender warnings and reactions, and its send-as addresses (#1313) aren't; an alias's domain joins the organisation's unless it is a public mail provider's; an agent's question to change the list says so |
| 2026-12-19 | patch | the bridge's check of the app is bound to the connection, so a program on another loopback address that relays the challenge gets neither the key nor a request |
| 2026-12-19 | patch | an agent's question lists whole what the yes reaches: a send names every recipient on its line (To, Cc, Bcc), and so does each message put in an Outbox, sent again or given another time; a forward, a meeting's invitees, contacts merged or moved, junk-list senders and the addresses keys are imported for are named each one, or the call is refused as too long to show |
| 2026-12-19 | patch | a contact an agent made or gave an address, and mail an agent put into Sent Items or the Outbox, make nobody a known correspondent, so an agent can't quiet the sender or send warnings, nor lead the suggestions as an address is typed; nor does renaming the owner's contact, taking its address off or moving their sent mail away make those people unknown; and an agent asks before it puts mail into a server's Sent Items or changes a contact a server keeps, since MailCraft on another device would take them for the owner's own |
| 2026-12-19 | patch | GHSA-pmw2-38rr-fqq9: an OpenPGP signature is checked over the parts, or the text, that the reading pane's own MIME reader finds, never another reading of the same bytes; an inline one only in a text shown as the body, in a character set whose bytes are its lines |
| 2026-12-19 | minor | #1313: a sender address is an alias or a send-as address; only aliases count as the owner's own |
| 2026-12-18 | minor | #3005: What counts as the owner's organisation: every address an account takes mail at (an Exchange server's word on the mailbox's other addresses, an IMAP account's aliases) and the domains the owner adds; how the server's answer is read, and that only the owner changes either; the Offline Address Book downloaded once by itself and on Read from server for it (after a download under way; let go of on Work Offline); what the server said forgotten when the account becomes another mailbox; `ca.us` and `k12.ca.us` suffixes; a look-up of the account's own address never replaces what the address book's entry said; a download by itself turned down keeps the password, and the Address Book opened after one tries once more as a read the owner asked for |
| 2026-12-18 | patch | #2969: on Linux and the BSDs `$BROWSER` is tried for web pages only; a `mailto:` or `tel:` address goes to the desktops' openers, which ask the program set for its scheme |
| 2026-12-18 | patch | #2842: a sender warning shows an address, a domain, a link's host and a signer's address whole, so the domain is never cut; names and link texts are still cut at 60 |
| 2026-12-15 | patch | The CASA specification is the floor under this threat model (`casa-requirements.md`) |
| 2026-12-13 | patch | #1524: a malicious picture host: pictures asked of the account's own server, and what stops them |
| 2026-12-12 | patch | #2139: the rules' next second of work counts from when the turn that read the last one's first body ended, so a body that costs more than a second still leaves the window a second free before the next |
| 2026-12-09 | minor | #2606: release signing: no tag starts a build; a release run is started by hand on `main` by someone on the allow-list, every signing job runs the same gate and waits for a required reviewer of the `release` environment (the boundary, enforced by GitHub), which accepts `main` only; only an admin publishes, immutable releases; the draft has no tag and the run's artifacts are kept a day at most |
| 2026-11-23 | patch | What an agent, search, the word index, rules, a message list, a to-do and a meeting made from a message read is the text the reading pane shows in every look its `@media` gives it, one decision for all (phones too), never a text part beside HTML that the pane doesn't show; a body kept on disk is read first or reads as nothing; `cargo xtask text-part` lists the code that reads a text part as it is; a picture's alt text is read only as its stand-in shows it; a PGP or S/MIME signature of a part beside others counts only when the pane shows what was signed; text over a message's own picture is edged so that the picture can't hide it; a soft hyphen or zero-width space doesn't split a word for search; every list a search builds (phones, agents, the command line, the row after a Delete too) reads a bounded amount of HTML, newest first, keeps what it read for the next one and counts what it didn't get to, bodies on disk included; the snippets of `mail.list` are read within a bounded amount; the rules read arriving mail within a bounded amount each second, and a message that may not fit has all its rules wait, unrun, in the file, to run in order in a later second, with or without a server answer; a signature part without its message's bytes is said to be one only when the pane shows all of the message's words |
| 2026-11-22 | patch | The quote of a reply or forward follows the reading pane's own reading of where hidden content starts and ends, whatever it is nested in, at the width and in the theme of the pane or window it was read in, as the other places that read it for one not read there, else only what every look shows |
| 2026-11-22 | minor | SEC-2: on Linux and the BSDs an attachment opens only when its kind is one the desktop knows by name and the desktop, asked first (within five seconds), takes the file for that kind or a doubled kind ending in it; files are never handed to `xdg-open`; in a Flatpak sandbox a kind whose name has several types is not opened, and the owner is told why; Markdown, keys, certificates and signatures ask first everywhere |
| 2026-11-21 | patch | #891: merging contacts keeps any agent mark until the owner edits the merged contact |
| 2026-11-20 | patch | #1776: autocomplete skips Junk and Drafts, ranks by sends from Sent Items and the Outbox without trusting an incoming From, and a new message includes the owner's own addresses while search still offers them last |
| 2026-11-18 | patch | #1674: the agent's classing of Undo and Redo: they put back what the step changed, no longer the whole mailbox |
| 2026-11-17 | patch | #1568: a failed check gives way to Exchange Online's `compauth=none reason=905`, its word that it didn't enforce DMARC because the mail came through another service first (a filtering gateway), for a sender outside the account's own domain; no other `compauth=none` code does, such mail is still not vouched for, and the limit (a spoof of an outside domain sent past the gateway) is said |
| 2026-11-17 | patch | #566 part 2: a rule by a category reads a sender's `Keywords` on IMAP mail, as Outlook does |
| 2026-11-16 | minor | #1544: a reaction sent by one click: six fixed emoji, one recipient (the sender, never the Reply-To, shown beside the emoji), nothing quoted, refused for a message with a sender warning, for drafts, own mail, Junk E-mail and automated mail, held back by Undo Send, asked about for an agent |
| 2026-11-15 | minor | #565: SVG pictures are attack surface: an `<img>` of one is read by a reader of our own (an allowlist, caps before and after usvg's tree, a stroke weighed by its width) with `resvg` built with none of its features, nothing it names is fetched or read, and it is read and drawn only on a thread of its own; fuzzed (`svg`) |
| 2026-11-15 | patch | #891: what an agent opens with `file.open` is marked too, a server's update keeps the mark, and the People card says which contacts don't bring pictures and why |
| 2026-11-15 | patch | Known limits: S/MIME and OpenPGP signatures are checked; encrypting and signing sent mail are not built |
| 2026-11-14 | minor | #1393: People's Address Book downloads an Exchange server account's Offline Address Book from its own server alone, reads it with a capped reader of its own, and keeps of each person what a look-up keeps and their S/MIME certificates (capped, never trusted for being there), in memory alone |
| 2026-11-14 | patch | #1262: Check Names and People's Address Book ask an Exchange server account's address list only on the owner's press or search, and read its answer within caps, keeping a name, an address, four short lines and two numbers of each person, in the window alone |
| 2026-11-13 | minor | #834: mail in Junk E-mail is shown by names only, no attachment there is decoded for a picture; the choice between names and pictures is a checkbox in File › Options too |
| 2026-11-12 | patch | #891: contacts an agent made or gave an address to don't count for pictures until the owner edits them; turning the contacts' switch on asks first |
| 2026-11-12 | patch | #566 part 2: mail moved into the Inbox on another device is copied again when it has no Message-ID or its folder was read without it first |
| 2026-11-12 | patch | #566 part 2: a rule moving new mail into another account waits too behind one that can't tell yet, and nothing is moved or copied into another account after one that still can't tell, or at Run Rules Now; a rule never deletes mail permanently: its Delete puts mail in Deleted Items, and mail there already, or of an account with none, stays |
| 2026-11-12 | patch | #661: an agent is asked `send` before it writes a category to Outlook (sent there, renamed there, new to the list, another colour, or put back so by an undo or redo), and `delete` for an undo or redo that has one deleted there |
| 2026-11-12 | minor | #1103: provider discovery asks the DNS for the domain's Autodiscover hosts (SRV record and `autodiscover.<domain>` alias) beside its exchangers; the Exchange search's alias step, in the place of MS-OXDISCO's plain-HTTP redirect and specified in autodiscover.md, asks the owner before the sign-in goes to the alias's host |
| 2026-11-11 | patch | #566 part 2: a rule copying new mail into another account waits for it whole; nothing is copied of mail the server had before |
| 2026-11-11 | patch | #566 part 2: a rule that can't tell yet waits for new mail whole; no rule for a shared mailbox's mail at Run Rules Now; an undo that sends mail or a rule onto another server asks `send` |
| 2026-11-11 | patch | #661: the window's background jobs that are called off for another mailbox include the categories' |
| 2026-11-11 | minor | #30 part 4: the owner's own private keys kept in the credential store (`key:openpgp:`, `key:smime:`; passphrase-protected, S/MIME on Linux and FreeBSD only) and the rules they pass; running GnuPG (fixed arguments, no shell, a time limit and a cap on its output, the direct trust model) |
| 2026-11-08 | patch | #891: pictures in mail from a sender in the contacts download by themselves once the owner says so, by that ASCII address exactly and only for mail the server vouches for, never in Junk E-mail |
| 2026-11-08 | minor | #836: an outgoing relay the owner marked as needing no sign-in is never shown the password, even when it offers a way to sign in; not for an account that signs in on its provider's page |
| 2026-11-08 | minor | #834: a picture that comes as an attachment, shown as a picture at the owner's switch, is told by its bytes and decoded within the reading pane's caps off the window's thread; files kept on disk are brought in for it within caps |
| 2026-11-08 | minor | #797: who mail says it is from: the account's own address or a sender address its owner listed; any other From never reaches the SMTP envelope, and a reply's From is chosen only among the owner's own addresses |
| 2026-11-08 | patch | The HTML whitelist adds `direction` and the `dir` attribute, which only choose the side a paragraph stands at (a paragraph with neither reads left to right); nothing is run or fetched for them (#603) |
| 2026-11-07 | patch | #843: a `.pst` distribution list's stream of members is read within caps |
| 2026-11-07 | patch | AU3-11, AU3-12, AU3-13, AU3-14, AU3-15, AU3-V5: on Exchange Online only its own verdict above the hop where it took the mail in is read (with its id or none), only for mail it says came in, and a failure there without that word; a copy MailCraft puts on a server leaves every verdict behind; Safe Senders don't take mail its server failed out of Junk; a meeting a server keeps is changed only by its organizer's own message; links are judged in every look a message has, and a message with more looks than are checked says so; a part is shown in place only as a picture an `<img>` asks for |
| 2026-11-07 | patch | AU3-08, AU3-09, AU3-10, AU3-21, AU3-26, AU3-V8, H6: every background job of the window answers only for the mailbox opening it was started under and is called off when another mailbox takes its place; no answer is relabelled with the account open now; a shared mailbox's sign-in is checked against its owner; a message handed to a server is marked as being sent on disk first, and one still marked at the next run is held, not sent again |
| 2026-11-07 | patch | AU3-02, AU3-03, AU3-18, AU3-19: secrets are read and written by the account itself, an Exchange server account's name holds the certificate it trusts, a mailbox where two accounts share an address reads nothing until confirmed, every entry read is noted for the full wipe, removing an account deletes its entries under every name, and no build but a test's sends a Microsoft sign-in to this computer |
| 2026-11-06 | minor | #509: send warnings (a lookalike recipient, compared as it reads without a `+tag` or Gmail's dots; outsiders who would see each other, never without an organisation) are the owner's to answer: refused without `confirmed`, asked in the window, an agent's own answer dropped; headless honours the call's `confirmed`; each recipient counted once, and more than 1,000 different ones a warning of its own (`tooManyRecipients`) |
| 2026-11-05 | minor | #601: a picture behind a box is shown only from the message itself (`cid:`, `data:`); one on the web is never kept or fetched |
| 2026-11-05 | minor | #602: under a reply or forward, the pictures written into a message (`data:`) that the reading pane shows go as parts of their own with Content-IDs naming nothing of the owner, within #533's checks and caps; the rest are left out and a `data:` address is never sent on |
| 2026-11-05 | patch | #781 review: an Exchange stamp already in a mailbox file, which a move from another account may have carried in before, vouches for nothing; only one read by this version is believed |
| 2026-11-04 | patch | #473 follow-up: only a Microsoft or an Exchange server account's copy goes to Deleted Items on undo; on any other account the copy is removed and Delete is asked. An undo that puts back the accounts and takes messages, drafts or contacts away is asked once, naming both, and a yes covers both; the owner's yes holds for the step and the items asked about only, not for one done or downloaded meanwhile |
| 2026-11-04 | patch | #781 review: mail another program uploads to Exchange Online keeps a forged `Internal` stamp (observed for a Graph upload), the same limit a forged topmost `Authentication-Results` already has |
| 2026-11-04 | patch | On Exchange Online, mail Exchange stamps as from inside the organisation (`X-MS-Exchange-Organization-AuthAs: Internal`), from the account's own domain, is vouched for though it has no DMARC verdict |
| 2026-11-03 | patch | #473: an agent's undo or redo that removes a message needs Delete, as one that removes contacts, events or tasks does; a server account's copy goes to Deleted Items on undo and is not counted as a removal |
| 2026-10-31 | minor | #566 part 2: a rule copies mail into no Outbox either |
| 2026-10-31 | minor | #517: a mailbox file opened or saved to later in a window takes its lock first, and one another window has open is refused; the lock follows the mailbox the window has open |
| 2026-10-29 | minor | #599: a message's `@media` is tested against the pane's width class and the theme only, within caps; what a sender hid is kept apart from the text for search, rules and agents, and not shown or quoted |
| 2026-10-29 | patch | #599 review: `@media` is tested against the width the body is laid out at, to the pixel; a picture shown only under a dark or narrow `@media` is fetched when that look is shown, which tells its server the theme or width |
| 2026-10-28 | minor | A message's `<style>` blocks are read for the style whitelist by a reader of our own, within caps and fuzzed; nothing in a sheet is run or fetched (#598) |
| 2026-10-27 | minor | #508: the sender-warning banner can be dismissed by the owner only (`mail.dismissWarnings`, class settings); a new kind of warning shows it again |
| 2026-10-26 | minor | #533: pictures written into a message (`data:` PNG, JPEG, GIF or WebP, checked by their bytes, capped per picture and per message) are shown as attached ones are; `data:` stays refused in links and backgrounds |
| 2026-10-26 | patch | Authentication results, and every other trace or authentication header, are read as the receiving server wrote them: encoded-words are decoded only where RFC 2047 allows them (`Subject`, `Comments`, `Organization`, `Thread-Topic`, `Keywords`, the names of addresses and of attachments) |
| 2026-10-26 | minor | #508: sender warnings (a failed check, a name that hides another address, a lookalike sender, a link that goes somewhere else, External), what they rest on and what they don't; vouching's reading of the server's verdict moved to `crates/model/src/auth_results.rs` |
| 2026-10-26 | minor | #508: a failed check reads any sender's address and holds for the owner's own addresses, `compauth=pass` overrides it; Safe Links unwrapped, other link rewriters not compared; only exact `xn--` labels read; direction marks stripped, full-width `＠`, one-word names |
| 2026-10-26 | minor | #508: what draws nothing and look-alike `@`/`.` read as seen in names, addresses and link texts; `p=none` failures are cautions; names from Sent Items and list members' names not compared; URL Defense links read, several Safe Links targets compared |
| 2026-10-26 | minor | #508: padding of what isn't shown is a warning and takes no room; blank fillers are spaces; Cyrillic and Greek capitals and mathematical letters in skeletons; Safe Links round another rewriter unwrapped; only registered DMARC policy properties |
| 2026-10-26 | patch | #497: a macOS copy doesn't install updates by itself until its builds are signed with a Developer ID and notarized |
| 2026-10-26 | minor | #505 (second review): the opened message is selected and shown; dedupe by Message-ID and kept SHA-256 together; the SHA-256 header dropped by the MIME reader and every import, and MailCraft's own notes never written out; `.mailcraft` files opened without waiting; Windows named pipes not covered |
| 2026-10-26 | minor | #505 (review): a message file from the system goes to the local folder Imported, once, never as a draft; files named from outside are opened without waiting and checked through their handle; at most 32 message files a hand-over; what the lock covers |
| 2026-10-26 | minor | #505: the hand-over between two starts (loopback, a key file for the owner alone, bounded and checked like anything from outside); a calendar or contact file from the system is imported only on the owner's word |
| 2026-10-26 | minor | #459: where the account's own server gives no DMARC verdict, its `dkim=pass` whose `header.d` (or `header.i`) is the sender's domain, or the organisation's above it, vouches as a `dmarc=pass` does; a verdict it gave is never overruled; another domain's signature, a signer in a comment and SPF do not count; a clause cut off at 4,000 characters or left open is not read, and a header not read to its end, or with a DMARC verdict in another header of the same server's, takes no signature; `header.i` is read only where the clause names no `header.d`; the short public-suffix list is a limit for a signer's own `d=` |
| 2026-10-26 | minor | #508 with #459: vouching (its `dkim=pass` arm too) is read in `crates/model/src/auth_results.rs`, which a failed check shares, cut-off clauses and all |
| 2026-10-26 | minor | #501: server certificates are checked by the operating system's verifier instead of a built-in Mozilla root set: Windows and macOS trust what the system trusts and may fetch a missing intermediate; Linux and FreeBSD use the system's certificate store |
| 2026-10-26 | minor | #458: a `dmarc=pass` whose `header.from` is the organisation's domain (Gmail's way: `shop.example` for `news.shop.example`) vouches for the names under it; a bare suffix or a hosting platform's domain never does |
| 2026-10-25 | minor | #308: the people the search box offers after `from:`, `to:` and `cc:` come from autocomplete's source, on this computer only |
| 2026-10-25 | minor | #350: web addresses are read by MailCraft's own strict reader (`crates/link`), not the `url` crate, and opened by a program with the address as its one argument on every system (`rundll32 url.dll,FileProtocolHandler` on Windows, `open` on macOS, `$BROWSER` and the desktops' openers elsewhere), not the `webbrowser` crate; `mailto:` and `tel:` are written without spaces or quotes before they are launched; ambiguous addresses (backslash, no `//`, a percent sign or a full stop of another script in a host) are no links |
| 2026-10-25 | minor | Batch P4: a change waiting over an IMAP renumbering is made only on a message that is the same mail, not by Message-ID alone; a forward's attachments are matched by content; a saved Graph draft is sent as the owner has it; a Microsoft server's Outbox is never the send queue |
| 2026-10-25 | minor | Security run 2, batch P3: cancellations need the organizer's address or the keeping account; an `.ics` import replaces only the same organizer's meeting; no import into an Outbox; autocomplete skips Junk and clamps dates; replies quote what the HTML reads as; vouching reads the `dmarc` clause alone and never for mail from a file |
| 2026-10-25 | minor | AU2-P6: every link the window follows passes the opener's check on every system (the web address is parsed, needs a host, and what is launched is the parser's text); a comma or semicolon in an attachment's name becomes an underscore, so Explorer is never handed a second argument; .deskthemepack, .afploc, .ftploc, .vncloc, .wcx, .its, .cdr and .smi are never opened; a Microsoft sign-in (XOAUTH2) is made only to Microsoft's own mail servers or this computer, and a shared mailbox's name for a stored sign-in belongs to a Microsoft account alone; in the browser build links open in a new tab with `noopener,noreferrer`, pages are served with `Cross-Origin-Opener-Policy: same-origin`, and `?sample` or `?empty` never writes the mailbox kept in the browser |
| 2026-10-25 | minor | The agent gate covers undo and redo of what was deleted or sent, `ui.copySelection` and the appointment window's save and send; the MCP bridge makes the app prove it holds the control key before sending it |
| 2026-10-25 | minor | Late sign-in and Graph-switch copy dropped after a mailbox swap; credential-store key names indexed so the wipe and Remember-off remove every entry; a handed mailto: keeps the open draft (AU2-15, 16, 18, 19) |
| 2026-10-23 | minor | C1 PR-c: a mailbox opened from a file is unconfirmed until its servers are confirmed; nothing of it reaches a server meanwhile |
| 2026-10-23 | minor | C1 PR-b: remembered passwords and sign-ins are filed under the address and the servers they go to; changing a server asks again; older entries move once |
| 2026-10-23 | minor | Batch 5: attachments saved with Save As are marked from the Internet (Windows zone, macOS quarantine; Linux has no such mark); the launchable kinds that are never opened grow, legacy Office binaries ask first, and the same list bars the files an agent may have written; a web link the parser rejects is never handed to the opener |
| 2026-10-23 | minor | Batch 4: no rule moves mail into an Outbox; agents are asked before deleting contacts, tasks, events and categories, and before an undo that reverts rules, signatures or accounts; questions show complete parameters or are refused; calendar questions name the event and the people invited; Copy Diagnostics is not for agents |
| 2026-10-23 | minor | C1 PR-a: a `.mailcraft` attachment is saved, never opened; secrets in memory dropped when a mailbox is replaced; agent questions for account and open commands name servers; rules trimmed on repair |
| 2026-10-23 | minor | Supply chain: release builds only from `main` after CI; compile and sign in separate steps; WiX checked by hash; `--locked`; daily cargo-deny; Dependabot for crates; wider CODEOWNERS |
| 2026-10-23 | minor | iCalendar work is bounded as a whole: a zone a file defines is resolved once per offset, its parts and dates are capped at 64, one parse has a work budget (past it the times are kept as written and a note says so), an invitation's card reads its first event only, and a series with a count is not walked from its first day (PR-d) |
| 2026-10-23 | minor | Counts bounded: recipients, categories and header bytes per message, mbox import, items while a mailbox file is read, accounts, folders and categories on load; repair linear (PR-e) |
| 2026-10-23 | minor | An IMAP server's answer to one command is capped in text, responses, folders, messages and time; flags and mailbox names are cut short |
| 2026-10-23 | minor | Always-download pictures need the server's `dmarc=pass`, ASCII addresses, and Junk subfolders count as Junk; an invitation changes a local meeting only for its organizer, whose address is shown; the update question names installing; the log keeps no subjects, addresses or folder names |
| 2026-10-22 | minor | `--control-agents-only`: every control request is an agent's, allowed nothing in advance; the mailbox file and `mailcraft-cli` stay within reach of an agent running as the owner |
| 2026-10-21 | minor | The HTML whitelist adds padding and margins (0 to 64 px), lines (1 to 4 px, solid, dashed or dotted), `border-radius` (up to 24 px) and `line-height` (1 to 2.5 times), all clamped, functions refused (#71) |
| 2026-10-21 | minor | The HTML whitelist adds `width` (tables, cells), `max-width` and centring by automatic margins, all clamped (#150) |
| 2026-10-20 | minor | An assurance case: the claim, trust boundaries, secure design principles, common weaknesses countered, evidence; releases carry MailCraft's own signature |
| 2026-10-19 | minor | Agents on the same computer: the agent gate binds agents that reach MailCraft only through MCP; one with a shell or the owner's files is outside it |
| 2026-10-19 | minor | The settings folder, the logs and the pictures kept from the web are created for the owner alone on Unix (0700, 0600); open ones from earlier versions are closed |
| 2026-10-16 | minor | Release signing in the protected `release` environment; draft releases |
| 2026-10-16 | minor | Pinned build tools with checksums; build provenance for release files |
| 2026-10-15 | major | First version: assets, adversaries, mechanisms with their files, known limits |

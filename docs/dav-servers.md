# Calendar and contacts servers (CalDAV, CardDAV)

> **Last reviewed:** 2026-12-28 · **Last updated:** 2026-12-29 · **Change:** minor

What MailCraft does with calendars and contacts on a CalDAV or CardDAV server
([#209](https://github.com/UCSLabs/mailcraft/issues/209)), which servers it has met, and how to help
try one. A preview, in the desktop app only.

## Setting one up

File › Info › Calendars and Contacts, for a mail account. Type the addresses your provider gives, or let
**Find** look for them. Nothing is asked of any server before that.

Two ticks for each account say what is sent:

- **Send my calendar changes**
- **Send my contact changes**

Both are on for a server you set up now, in that window. An account that had its server before the ticks
were there is asked, at each start until you answer. The question names every server it is about. Until
then, and after a no, the calendars and contacts can only be read here. (An account whose server lets
you change nothing isn't asked. If you used `MAILCRAFT_DAV=1` before, you are asked too.) Taking a tick
away loses no change: what waits stays, and goes when the tick is back. An answer to a meeting that waits is
given up instead, and MailCraft says so: it would be weeks old by then.

The answer is for that server and that user name. Give the account another server, user name,
certificate or mail address, and you are asked again. Only your own hand gives it: no script, command
or agent can.

Starting MailCraft with `MAILCRAFT_DAV=read` reads from these servers and sends nothing, whatever the
ticks say. `MAILCRAFT_DAV=0` turns all of it off.

## What goes up, and what doesn't

| | Sent | Refused, with the reason |
|---|---|---|
| Appointments | new, changed, deleted | moving one out of a server's calendar |
| Repeating appointments | the whole series changed or deleted; one day left out | a new series; one day changed on its own; a series that has such days |
| Meetings (with other people) | your answer to somebody else's: Accept, Tentative or Decline, each only after you say yes to it, and only where the server says it tells the organizer itself. Otherwise an invitation in the mail is answered by mail, as before | all other changes: they are made on the server |
| Contacts (IMAP accounts) | new, changed, deleted, moved between address books | an address book the server lets you only read |

- A change is written into the document the server sent, so what MailCraft doesn't show stays in it.
- It goes only over the version you saw. If the server has another by then, the server's stays and **your
  version is kept**, as an appointment or contact of its own on this computer. The Send/Receive problems
  list says so until you clear it, also after a restart.
- A contact somebody deleted on the server while you changed it here stays deleted there, and your version
  is kept as a contact on this computer. An appointment does the same. Of something you deleted here there
  is nothing to keep: if the server still has it, it comes back and MailCraft says so.
- A server that doesn't say which version of an event it has (no `ETag`, or only a weak one) can't be
  changed safely: MailCraft says so before you change anything.
- An appointment that still waits has a small tray on it in the calendar, and File › Info counts what
  waits. Stopping to use a server, or removing the account, asks first when something does
  (what waits goes with a removed account; after stopping, what you wrote stays on this computer).

**Before you go back to an older version of MailCraft,** let everything be sent (File › Info shows
nothing waiting): 0.18 can make a waiting new contact twice.

## Servers

MailCraft's own tests use a stand-in server. The project has not tried sending, or answering a meeting, on a real server itself, so
this stays a preview: keep a backup of calendars and contacts you can't lose.

What people have reported in [#209](https://github.com/UCSLabs/mailcraft/issues/209). "Not tried" means nobody has said,
not that it fails.

| Server | Reading calendars | Reading contacts | Sending appointments | Sending contacts | Worth knowing |
|---|---|---|---|---|---|
| iCloud | Yes | Yes | Yes, single ones | Yes: added, changed, deleted | Needs an app-specific password. Calendars and contacts are on two hosts: leave "These servers have a password of their own" unticked when the mail account already has that password. A changed series, a conflict and working offline are not tried |
| Nextcloud | Yes | Not reported | Yes | Not reported | The user name is the short login, not the mail address. Address: `https://<host>/remote.php/dav/` |
| Radicale | Yes | Not reported | Yes | Not reported | |
| Synology (Calendar and Contacts, DSM 7.4) | Yes | Yes | Not tried | Not tried | |
| mailcow, SOGo | Yes | Not reported | Not tried | Not tried | The user name is the whole address. Address: `https://<host>/SOGo/dav/<address>/Calendar/`. Most of its events may be meetings, which can be answered from here at most |
| Infomaniak | Yes | Not reported | Not tried | Not tried | Has a user name and password of its own |
| Baïkal, Stalwart, Fastmail | Not reported | Not reported | Not tried | Not tried | |
| Google, Microsoft | No | No | No | No | Sign in to those accounts instead |

A server has to be reached over `https`; plain `http` works only on this computer.

## Trying a server

A trial takes about an hour and needs no knowledge of programs. You need an account on the server, a
second program on the same account to compare with (the server's own web page or a phone), and MailCraft.

**Before you start**

1. On the server, make a **new calendar and a new address book for the trial only**. Never use your real
   ones: something may go wrong. Delete both when you are done.
2. Fill them with invented things: two appointments, one weekly series, three contacts. Invite nobody
   but yourself, from a second address of your own (only for part F).
3. In MailCraft: File › Info › Calendars and Contacts. Give the addresses, leave both ticks on, save. Wait
   until the calendar and the address book show.
4. Look in both places after each step below. "There" is the server's page or the phone, "here" is
   MailCraft. MailCraft sends within a few seconds and reads calendars about once a minute and contacts
   every quarter of an hour; Send/Receive reads at once.
5. In each part, close and start MailCraft once between two steps, a different place each time.

**A. Appointments**

| Do this | Look for this |
|---|---|
| Make an appointment here. Change its title and time, then delete it | Each change shows there, once. No second copy after the next read |
| Make one there. Give it a second alarm, a long note and an attachment, if the server can. Change its title here | There, the alarm, the note and the attachment are as they were |
| Change an appointment twice within ten seconds | The second change is what stays, in both places |
| Change the title or time of a meeting, or something in a calendar you may only read (don't answer the meeting here: that writes to its organizer, see F) | MailCraft refuses and says why |
| If MailCraft says of every appointment that the server doesn't say which version it has | Stop here and report it. That server can't be written to safely |

**B. The weekly series** (made there)

| Do this | Look for this |
|---|---|
| Change its title here. Move it by an hour. Delete one day | There, the whole series has the new title and time and only that day is gone |
| Look at a week after the clocks change | The time of day is still right |
| Do the same with a series in another time zone | The same |

**C. Both sides at once** (press nothing in between, so that MailCraft hasn't read the change yet)

| Do this | Look for this |
|---|---|
| Change the same appointment there and here | There, that side's version stays. Here you see it too, and yours is a second appointment on this computer. File › Send/Receive problems says so |
| Delete an appointment there and change it here | It stays deleted there. Yours is kept on this computer, with a line in the problems |
| Change a contact's phone number there and its company here | The contact has both |
| Change the same phone number there and here | One contact, not two. Note which number stayed |
| Delete a contact there and change it here | It stays deleted there. Yours is a contact on this computer, with a line in the problems |
| Move a contact to another address book there and change it here | It is there once, in the new book. Yours is kept on this computer |

**D. When something is cut off**

| Do this | Look for this |
|---|---|
| Go offline. Make, change and delete an appointment. Close MailCraft, go online, start it | Before: a small tray on the ones that wait, and File › Info counts them. After: each went up once |
| Change an appointment and switch the network off in the same second. Do it a few times. Then go online | One appointment, with your change. No copy on this computer that nobody needs |
| The same with a new appointment, a deleted one, a new contact and a changed contact | Once each, none twice |
| Change an appointment and end MailCraft at once (end the task). Start it again | The same |

**E. The calendar itself changes** (make an appointment here while offline first, so that something waits)

| Do this | Look for this |
|---|---|
| Rename the calendar there, then go online | The new name shows here and what waited goes up |
| Make it read-only for you there, if the server can | MailCraft says the server wouldn't take the change, and yours is kept here |
| Delete the calendar there | It goes here. What waited is kept on this computer, and what you had deleted is named in the problems |
| If the server is down for maintenance | Nothing disappears here, and it goes on by itself later |

**F. Answering a meeting** (only between two addresses of your own: a real organizer would get your answers)

| Do this | Look for this |
|---|---|
| From your second address, invite the trial account to a meeting. Accept it here, in the calendar | MailCraft asks first and says that the server tells the organizer. The second address hears once, and the server shows Accepted. No mail about it in your Sent Items |
| Change your answer to Decline here | The second address hears of it, once. The meeting stays in the calendar, declined |
| Accept another meeting from the invitation in the mail | One answer arrives, not two, whichever way it went |
| Go offline, answer, close MailCraft, go online, start it | One answer arrives |
| Answer by mail while offline, and then answer the same meeting again | You are told that the earlier answer was moved from the Outbox to Deleted Items. Online again, only the second arrives |

**G. Contacts**

| Do this | Look for this |
|---|---|
| Add a contact here, change it, delete it | Each shows there, once |
| Change the name of a contact that has a photo and is in a group | The photo and the group are still there |
| Give a contact a phone number with spaces and brackets | It may be written another way after the next read. There is still one contact, and no copy |
| Move one to another address book here | It is there once |

**What to report** in [#209](https://github.com/UCSLabs/mailcraft/issues/209): the server and its version,
which steps did what the table says, and for each that didn't: what you did, what you saw there and here,
and what MailCraft said. **Leave out** your name, addresses, user names, passwords and the server's own
address, also in pictures. The titles you invented for the trial may stay.

If you know how to ask a server by hand, two answers help most: whether `getetag` (from `PROPFIND`) and
the `ETag` of a `GET` are the same, quoted, and without `W/` in front, also behind your usual proxy; and
whether a new appointment is listed under the address it was sent to.

## Revision history

| Date | Change |
|---|---|
| 2026-12-29 | #209: answering a meeting: what goes up, what the tick does to it, and a part of the trial for it |
| 2026-12-28 | #209: first version |

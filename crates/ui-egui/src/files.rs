// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files coming in and going out: picking a mailbox to open, something to import or attach, and
//! where an export goes.
//!
//! Desktop: the host shows a native dialog without blocking the window ([`Services::file_dialog`])
//! and the answer is picked up on a later frame. Browser: a picked or dropped file arrives as bytes
//! through [`Services::inbox`], and whatever is saved is handed over as a download.
//!
//! [`Services::file_dialog`]: crate::Services::file_dialog
//! [`Services::inbox`]: crate::Services::inbox

use std::sync::mpsc::{Receiver, TryRecvError};

use base64_lite::encode;
use serde_json::{Value, json};

use crate::MailApp;

/// A native file dialog the host is asked to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDialogRequest {
    /// Pick a file to open; `purpose` says what for (`mailbox`, `import`, `attach`). Files to
    /// attach may be picked several at once ([`FileDialogRequest::picks_many`]).
    Open { purpose: String },
    /// Pick a folder (to import the mbox files under it).
    Folder,
    /// Pick a path to save to, given a suggested file name.
    Save { name: String },
}

/// What to do with the path picked in a dialog.
pub(crate) enum AfterPick {
    SignatureFile {
        name: String,
        key: String,
    },
    /// Open the picked mailbox, bring the picked file in, or attach it (by purpose), to the
    /// message being written that asked for it (#286: the keyboard may be elsewhere by then).
    Open(String, Option<u64>),
    /// Run this command with the picked path as `path`.
    Export {
        command: String,
        params: Value,
    },
    /// Show what is in the picked folder, ready to import ([`crate::import_tree`]).
    Tree,
    /// Ask for the picked .pst file's password and place, then import it ([`crate::import_pst`]).
    Pst,
}

impl AfterPick {
    /// Whether what is picked is for the mailbox that was open when it was asked for.
    fn of_the_mailbox(&self) -> bool {
        match self {
            AfterPick::Open(purpose, _) => purpose != "mailbox",
            AfterPick::Export { command, .. } => command != "ui.reportProblem",
            AfterPick::Tree | AfterPick::Pst | AfterPick::SignatureFile { .. } => true,
        }
    }
}

impl FileDialogRequest {
    /// Whether the dialog lets the owner pick several files: only to attach them, each in turn.
    pub fn picks_many(&self) -> bool {
        matches!(self, FileDialogRequest::Open { purpose } if purpose == "attach")
    }
}

pub struct PendingDialog {
    rx: Receiver<Option<Vec<String>>>,
    after: AfterPick,
    /// The extension of the name a Save dialog suggested, put back on a name typed without one.
    ext: Option<String>,
    /// The window of the system the dialog was asked from, which comes forward again once it is
    /// answered (#1282).
    from: Option<u64>,
    /// The mailbox it was asked for ([`mailcraft_engine::Session::openings`]): what is picked is
    /// used for no other.
    opening: u64,
}

/// A target that was removed, renamed or restored must not receive an earlier picker's result.
pub(crate) fn invalidate_signature(app: &mut MailApp, name: Option<&str>) {
    if app.file_dialog.as_ref().is_some_and(|d| {
        matches!(&d.after, AfterPick::SignatureFile { name: target, .. }
        if name.is_none_or(|name| name.eq_ignore_ascii_case(target)))
    }) {
        app.file_dialog = None;
        // The picked file would be dropped without a word otherwise.
        crate::signatures::refuse(app, tl!("The signature changed while the signature file picker was open.").to_string());
    }
}

/// Commands that write a file, and the name they suggest.
pub(crate) fn export_name(app: &MailApp, id: &str, params: &Value) -> Option<String> {
    let s = &app.session;
    // The same names the commands give: made safe by `opening`, as every file named from mail is.
    let clean = mailcraft_engine::opening::export_name;
    Some(match id {
        "file.saveAs" => format!("mailbox.{}", mailcraft_engine::io::MAILBOX_EXT),
        "file.save" if s.path.is_none() && app.services.persist.is_none() => format!("mailbox.{}", mailcraft_engine::io::MAILBOX_EXT),
        // The message named (a Save As that waited for its download names it), else the selected,
        // by the name the command gives it.
        "file.exportMessage" => {
            let message = mailcraft_engine::p::id(params, "id").and_then(|id| s.mailbox.message(id)).or_else(|| s.reading_message());
            message.map_or_else(|| clean("message", "eml"), mailcraft_engine::cmd::file::eml_name)
        }
        "file.saveAsPdf" => {
            // Named as the command names it: params it refuses leave the selected messages' name.
            let mut request = mailcraft_engine::cmd::file::print_request(s, params).unwrap_or_default();
            request.labels = crate::printing::labels();
            mailcraft_engine::cmd::file::print_name(s, &request)
        }
        "file.exportFolder" => clean(&s.mailbox.folder(s.view.folder).map(|f| f.name.clone()).unwrap_or_default(), "mbox"),
        "file.exportCalendar" => clean(
            &mailcraft_engine::p::u64(params, "id").and_then(|id| s.mailbox.event(id)).map_or("calendar".to_string(), |e| e.title.clone()),
            "ics",
        ),
        "file.exportContacts" => "contacts.vcf".to_string(),
        // Report a Problem on GitHub with the diagnostics: a file to attach on the page.
        "ui.reportProblem" if crate::report_problem::saves_file(params) => crate::report_problem::file_name(app),
        "mail.saveAttachment" => {
            let index = params.get("index").and_then(Value::as_u64)? as usize;
            let id = mailcraft_engine::p::id(params, "id").or(s.reading())?;
            // Only the file's own name, cleaned: a message can name its attachment anything. A
            // file inside an attached message (#3026) is saved under its own.
            match mailcraft_engine::cmd::mail::attached::inner_param(params).ok()? {
                Some(inner) => s.attached_file_to_save(id, index, inner).ok()?.0,
                None => s.attachment_save_name(id, index, s.mailbox.message(id)?.attachments.get(index)?),
            }
        }
        // A picture of the message, or the bytes the window holds of one (its name only from its bytes).
        "mail.savePicture" => mailcraft_engine::cmd::mail::save_picture::suggested_name(s, params)?,
        // A file of a message-file window's message (#3112).
        "ui.saveWindowAttachment" => {
            let (_, message, index) = crate::windows::file_attachment(app, params).ok()?;
            crate::windows::held_save_name(&message, index)?
        }
        _ => return None,
    })
}

/// A user-run command that writes a file and has no `path` yet: ask where (desktop) or download
/// what it produces (browser). `None` for every other command.
pub(crate) fn intercept(app: &mut MailApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    // Open, Import and Attach without a file: pick one.
    if id == "file.importFolderTree" && params.get("path").is_none() && params.get("entries").is_none() && params.get("staged").is_none() {
        // A host that can't ask for a folder lets the command say what it needs.
        app.services.file_dialog.as_ref()?;
        return Some(ask(app, FileDialogRequest::Folder, AfterPick::Tree));
    }
    // (A host without file dialogs, the browser among them, lets the command say what it needs:
    // in the browser, that it isn't supported there yet.)
    if id == "file.importPst" && params.get("path").is_none() && params.get("data").is_none() && params.get("staged").is_none() {
        app.services.file_dialog.as_ref()?;
        return Some(ask(app, FileDialogRequest::Open { purpose: "pst".into() }, AfterPick::Pst));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if id == "file.import"
        && let Some(started) = crate::import_mbox::start(app, params)
    {
        return Some(started);
    }
    if params.get("path").is_none() && params.get("data").is_none() && params.get("staged").is_none() {
        let purpose = match id {
            "file.open" => Some("mailbox"),
            "file.import" => Some("import"),
            "compose.attach" if app.session.compose.is_some() => Some("attach"),
            "signature.picture.add" if app.session.signature_edit.is_some() => Some("picture"),
            "insert.picture" if app.session.compose.is_some() && app.session.signature_edit.is_none() => Some("bodyPicture"),
            _ => None,
        };
        if let Some(purpose) = purpose {
            open(app, purpose);
            return Some(Ok(json!({"pending": purpose})));
        }
    }
    // Save All Attachments: into a folder the owner picks (the browser downloads each file).
    // (Of the message named, which a window of its own names whatever is selected; one with no
    // files to save says so without a folder being asked for.)
    let has_files = |app: &mut MailApp| {
        let named = mailcraft_engine::p::id(params, "id").or(app.session.reading());
        match mailcraft_engine::p::u64(params, "index").and_then(|i| usize::try_from(i).ok()) {
            // The files of the message attached there (#3026), as its chip's menu listed them.
            Some(index) => named.is_some_and(|m| crate::attached_files::listing(app, m, index).is_ok_and(|files| !files.is_empty())),
            None => named.and_then(|m| app.session.mailbox.message(m)).is_some_and(|m| m.listed_attachments().next().is_some()),
        }
    };
    if id == "mail.saveAllAttachments" && params.get("path").is_none() && has_files(app) {
        if app.services.download.is_some() {
            return Some(download_all(app, id, params.clone()));
        }
        app.services.file_dialog.as_ref()?;
        // The files of an attached message: those of the one chosen, whatever happens to the
        // message while the folder is asked for (#3026).
        let params = crate::attachment_open::bind(app, params);
        return Some(ask(app, FileDialogRequest::Folder, AfterPick::Export { command: id.to_string(), params }));
    }
    // The files of a message-file window's message (#3112): into a folder, as Save All's.
    if id == "ui.saveAllWindowAttachments" && params.get("path").is_none() {
        if app.services.download.is_some() {
            return Some(download_all(app, id, params.clone()));
        }
        app.services.file_dialog.as_ref()?;
        // (Of the window it was asked for, whatever becomes of that one meanwhile.)
        let params = crate::windows::bind_file(app, params)?;
        return Some(ask(app, FileDialogRequest::Folder, AfterPick::Export { command: id.to_string(), params }));
    }
    if params.get("path").is_some() || !app.enabled(id) {
        return None;
    }
    let name = export_name(app, id, params)?;
    if app.services.download.is_some() {
        return Some(download(app, id, params.clone()));
    }
    // No way to ask: let the command answer with its bytes (scripts, tests).
    app.services.file_dialog.as_ref()?;
    // An attachment, or a file inside an attached message: the one chosen, whatever happens to the
    // message while where to save it is asked (#3026); and one of a message-file window, that
    // window's (#3112).
    let params = match id {
        "mail.saveAttachment" => crate::attachment_open::bind(app, params),
        "ui.saveWindowAttachment" => crate::windows::bind_file(app, params)?,
        _ => params.clone(),
    };
    Some(ask(app, FileDialogRequest::Save { name }, AfterPick::Export { command: id.to_string(), params }))
}

/// Run an export without a path and hand its bytes to the browser.
fn download(app: &mut MailApp, id: &str, params: Value) -> Result<Value, String> {
    let r = app.execute(id, params)?;
    let (Some(name), Some(data)) = (r.get("name").and_then(Value::as_str), r.get("data").and_then(Value::as_str)) else { return Ok(r) };
    let bytes = base64_lite::decode(data).ok_or_else(|| "the export wasn't readable".to_string())?;
    let Some(save) = &app.services.download else { return Ok(r) };
    save(name, &bytes)?;
    app.status(crate::i18n::fmt(tl!("Downloaded {name}"), &[("name", name)]));
    Ok(json!({"name": name, "bytes": bytes.len(), "downloaded": true}))
}

/// Save All Attachments in the browser: each file handed over as a download of its own.
fn download_all(app: &mut MailApp, command: &str, params: Value) -> Result<Value, String> {
    let r = app.execute(command, params)?;
    let Some(save) = &app.services.download else { return Ok(r) };
    let mut n = 0usize;
    for f in r.get("files").and_then(Value::as_array).into_iter().flatten() {
        let (Some(name), Some(data)) = (f.get("name").and_then(Value::as_str), f.get("data").and_then(Value::as_str)) else { continue };
        let bytes = base64_lite::decode(data).ok_or_else(|| "the attachment wasn't readable".to_string())?;
        save(name, &bytes)?;
        n += 1;
    }
    let said = tln!(n, "Downloaded {n} attachment", "Downloaded {n} attachments");
    let cut = r.get("partsCut").and_then(Value::as_bool).unwrap_or(false);
    app.status(if cut { format!("{said} {}", tl!("The message has more parts than MailCraft reads: some files may be missing.")) } else { said });
    Ok(json!({"saved": n, "downloaded": true}))
}

/// Pick a file to open (`mailbox`), bring in (`import`) or attach (`attach`).
pub(crate) fn open(app: &mut MailApp, purpose: &str) {
    let asking = if matches!(purpose, "attach" | "bodyPicture") { app.session.compose_id() } else { None };
    if let Some(f) = &app.services.open_async {
        // (What comes of it says itself what it was picked for: [`crate::Delivered`].)
        f(purpose, asking);
        return;
    }
    let _ = ask(app, FileDialogRequest::Open { purpose: purpose.to_string() }, AfterPick::Open(purpose.to_string(), asking));
}

pub(crate) fn ask(app: &mut MailApp, req: FileDialogRequest, after: AfterPick) -> Result<Value, String> {
    if app.file_dialog.is_some() {
        app.status(tl!("A file dialog is already open."));
        return Ok(json!({"pending": "fileDialog"}));
    }
    let Some(show) = &app.services.file_dialog else {
        let msg = tl!("File dialogs aren't available here").to_string();
        app.status(msg.clone());
        return Err(msg);
    };
    let ext = match &req {
        FileDialogRequest::Save { name } => std::path::Path::new(name).extension().map(|e| e.to_string_lossy().into_owned()),
        _ => None,
    };
    app.file_dialog = Some(PendingDialog { rx: show(req), after, ext, from: app.windows.focused, opening: app.session.openings() });
    // A host that answered at once is handled right away.
    poll(app).unwrap_or(Ok(json!({"pending": "fileDialog"})))
}

/// `path` with `.ext` added when its name has no extension (a Linux save dialog keeps a name
/// typed over the suggestion as it is), unless a file of that name is already there: the dialog
/// asked about overwriting the name typed, not that one.
pub(crate) fn with_extension(path: String, ext: &str) -> String {
    let p = std::path::Path::new(&path);
    if p.extension().is_some() || p.file_name().is_none() {
        return path;
    }
    let added = format!("{path}.{ext}");
    if std::path::Path::new(&added).exists() { path } else { added }
}

/// Pick up the answer of an open file dialog, if it has arrived (every frame, from `logic`), and
/// finish what it was for. `None` while there is nothing to finish.
pub(crate) fn poll(app: &mut MailApp) -> Option<Result<Value, String>> {
    let picked = match app.file_dialog.as_ref().map(|d| d.rx.try_recv()) {
        None | Some(Err(TryRecvError::Empty)) => return None,
        Some(Ok(picked)) => picked,
        // The host dropped the dialog without an answer: as good as cancelled.
        Some(Err(TryRecvError::Disconnected)) => None,
    };
    let d = app.file_dialog.take()?;
    app.windows.refocus = d.from;
    // Another mailbox took the place of the one it was asked for: a message of this one isn't
    // written to the file chosen for that one's, nor a file brought into it.
    if d.opening != app.session.openings() && d.after.of_the_mailbox() {
        let said = tl!("Another mailbox was opened meanwhile, so nothing was changed. Start again for the mailbox you want.").to_string();
        app.status(said.clone());
        return Some(Err(said));
    }
    let mut picked = picked.unwrap_or_default();
    // Several files to attach: each in turn, and one that can't be (too large, unreadable) doesn't
    // keep the others out.
    if let AfterPick::Open(purpose, asking) = &d.after
        && purpose == "attach"
        && picked.len() > 1
    {
        return Some(attach_all(app, &picked, *asking));
    }
    // A dialog for one file answers with one; anything more is not taken.
    picked.truncate(1);
    let Some(mut path) = picked.pop() else {
        // A message's server copy fetched for this save isn't held any longer (#1561).
        if matches!(&d.after, AfterPick::Export { command, .. } if command == "file.exportMessage") {
            app.session.forget_for_save();
        }
        return Some(Ok(json!({"cancelled": true})));
    };
    if let Some(ext) = &d.ext {
        path = with_extension(path, ext);
    }
    let r = match d.after {
        AfterPick::SignatureFile { name, key } => {
            let result = if crate::signature_files::key_for_name(app, &name).as_deref() != Some(key.as_str()) {
                Err(tl!("The signature changed while the signature file picker was open.").to_string())
            } else {
                app.execute("ui.signatureFile", json!({"name": name, "path": path}))
            };
            if let Err(why) = &result {
                crate::signatures::refuse(app, why.clone());
            }
            result
        }
        AfterPick::Open(purpose, asking) => opened_path(app, &purpose, &path, asking),
        AfterPick::Tree => app.run("ui.dialog", json!({"name": "importTree", "path": path})),
        AfterPick::Pst => app.run("ui.dialog", json!({"name": "importPst", "path": path})),
        AfterPick::Export { command, mut params } => {
            if let Some(o) = params.as_object_mut() {
                o.insert("path".into(), json!(path));
            }
            if let Err(why) = crate::attachment_open::still_asked(app, &mut params) {
                app.status(why.clone());
                return Some(Err(why));
            }
            let r = app.execute(&command, params);
            // (Report a Problem says itself where its file went and what to do with it.)
            if r.is_ok() && command == "ui.reportProblem" {
                // The file is saved and GitHub's page open: now the window it came from closes,
                // unless what went into the page was cut and the rest is still to be copied.
                let mut close_report = false;
                match &mut app.dialog {
                    Some(crate::dialogs::Dialog::ReportProblem(d)) if d.keep_open => {
                        d.waiting = false;
                        d.cut = true;
                    }
                    Some(crate::dialogs::Dialog::ReportProblem(_)) => close_report = true,
                    _ => {}
                }
                if close_report {
                    app.set_dialog(None);
                }
            } else if let (Ok(v), "mail.saveAllAttachments" | "ui.saveAllWindowAttachments") = (&r, command.as_str()) {
                let n = v.get("saved").and_then(Value::as_u64).unwrap_or(0) as usize;
                let said = tln!(n, "Saved {n} attachment", "Saved {n} attachments");
                // What was read of a message past the reader's limits is not all of its files (#3139).
                let cut = v.get("partsCut").and_then(Value::as_bool).unwrap_or(false);
                app.status(if cut {
                    format!("{said} {}", tl!("The message has more parts than MailCraft reads: some files may be missing."))
                } else {
                    said
                });
            } else if let Ok(v) = &r {
                // The file's name, never the whole path (#1401).
                let name = file_name(&path);
                app.status(saved_said(&command, v, &name));
            }
            r
        }
    };
    if let Err(e) = &r {
        app.status(e.clone());
    }
    Some(r)
}

/// The last part of a path: what the window says of a file it wrote or read, never where it is.
pub(crate) fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

/// What the status bar says once an export has written its file `name` (#1401): how much went
/// into it, in plain words.
pub(crate) fn saved_said(command: &str, v: &Value, name: &str) -> String {
    match command {
        // (A copy of the mailbox without what couldn't be read of it never passes for a whole one.)
        "file.saveAs" => copy_not_whole(v).unwrap_or_else(|| crate::i18n::fmt(tl!("Saved {name}"), &[("name", name)])),
        "file.exportFolder" => {
            let n = v.get("messages").and_then(Value::as_u64).unwrap_or(0);
            crate::i18n::fmt(&tln!(n, "Saved {n} message to {name}", "Saved {n} messages to {name}"), &[("name", name)])
        }
        // Written from what this computer keeps rather than as it was received (#1561): said.
        "file.exportMessage" if v.get("asReceived").and_then(Value::as_bool) == Some(false) => crate::i18n::fmt(
            tl!("Saved the message to {name}, written from what this computer keeps of it: not byte for byte as it was received"),
            &[("name", name)],
        ),
        "file.exportMessage" => crate::i18n::fmt(tl!("Saved the message to {name}"), &[("name", name)]),
        // A print cut at its last page is said, never silently kept short (#32).
        "file.saveAsPdf" if v.get("truncated").and_then(Value::as_bool) == Some(true) => {
            let n = v.get("maxPages").and_then(Value::as_u64).unwrap_or(0);
            crate::i18n::fmt(
                &tln!(
                    n,
                    "Saved {name}: only its first {n} page was written, the rest is left out",
                    "Saved {name}: only its first {n} pages were written, the rest is left out"
                ),
                &[("name", name)],
            )
        }
        _ => crate::i18n::fmt(tl!("Saved {name}"), &[("name", name)]),
    }
}

/// What a copy of the mailbox (`file.saveAs`, its answer `v`) is without, and what never goes from
/// it; `None` for a whole one.
pub(crate) fn copy_not_whole(v: &Value) -> Option<String> {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).filter(|n| *n > 0);
    let missing = n("unavailable").map(|n| {
        tln!(
            n,
            "The copy is not complete: {n} file of the mailbox couldn't be read",
            "The copy is not complete: {n} files of the mailbox couldn't be read"
        )
    });
    let held = n("held").map(|n| {
        tln!(
            n,
            "{n} message still to be sent or uploaded is held back in the copy",
            "{n} messages still to be sent or uploaded are held back in the copy"
        )
    });
    let waiting = n("waiting").and_then(|n| waits_again(usize::try_from(n).unwrap_or(usize::MAX)));
    let said: Vec<String> = [missing, held, waiting].into_iter().flatten().collect();
    (!said.is_empty()).then(|| said.join(". "))
}

/// What is said of `n` changes whose server document couldn't come along to where the mailbox is kept now.
pub(crate) fn waits_again(n: usize) -> Option<String> {
    (n > 0).then(|| {
        tln!(
            n,
            "{n} change to a calendar or contact waits until MailCraft has read it from its server again",
            "{n} changes to calendars or contacts wait until MailCraft has read them from their servers again"
        )
    })
}

/// The largest file imported in the browser: read whole, it is in the page's memory (4 GB at the
/// most) several times over while it comes in.
pub const MOST_IMPORTED_IN_A_PAGE: u64 = 256 << 20;

/// Why a picked file of `size` bytes isn't read for an import in the browser, if it isn't: decided
/// before any of it is.
pub fn unread_import(size: u64) -> Option<crate::Unread> {
    let mb = (MOST_IMPORTED_IN_A_PAGE >> 20).to_string();
    let why = tl!("the browser imports files of up to {mb} MB; MailCraft on a computer imports larger ones");
    (size > MOST_IMPORTED_IN_A_PAGE).then(|| crate::Unread::Failed(crate::i18n::fmt(why, &[("mb", &mb)])))
}

/// What of an imported file of mail didn't come in, though it isn't here (`file.import`'s answer
/// `v`), and what to do about it; and how many signatures can't be checked.
pub(crate) fn left_out(v: &Value) -> Option<String> {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).filter(|n| *n > 0);
    let mut said = Vec::new();
    if let Some(c) = n("notRead") {
        said.push(tln!(
            c,
            "{n} more message in the file didn't come in: it has more than one import takes. Importing it again may bring in more; messages without an ID or a date come in twice.",
            "{n} more messages in the file didn't come in: it has more than one import takes. Importing it again may bring in more; messages without an ID or a date come in twice."
        ));
    }
    if let Some(c) = n("tooLarge") {
        said.push(too_large(c));
    }
    if let Some(c) = n("noRoom") {
        said.push(no_room(c));
    }
    said.extend(unchecked(v));
    (!said.is_empty()).then(|| said.join(" "))
}

/// That `n` messages of a file are larger than one may be.
pub(crate) fn too_large(n: u64) -> String {
    crate::i18n::fmt(
        &tln!(n, "{n} message is left out: it is larger than {mb} MB.", "{n} messages are left out: each is larger than {mb} MB."),
        &[("mb", &(mailcraft_engine::io::MAX_FILE >> 20).to_string())],
    )
}

/// That `n` Encrypted messages of a file have no room here.
pub(crate) fn no_room(n: u64) -> String {
    tln!(
        n,
        "{n} Encrypted message is left out: this mailbox has no room for it.",
        "{n} Encrypted messages are left out: this mailbox has no room for them."
    )
}

/// How many signed messages an import (its answer `v`) brought in without what a check needs.
pub(crate) fn unchecked(v: &Value) -> Option<String> {
    let n = v.get("unchecked").and_then(Value::as_u64).filter(|n| *n > 0)?;
    Some(tln!(
        n,
        "The signature of {n} message can't be checked: this mailbox has no room for what that takes.",
        "The signatures of {n} messages can't be checked: this mailbox has no room for what that takes."
    ))
}

/// The most files attached from one pick: a person picks a handful, a stuck key a great many.
pub const MOST_ATTACHED: usize = 100;

/// The most bytes one file to attach may have: a larger one is never read
/// ([`mailcraft_engine::cmd::compose::MAX_ATTACHMENT`], which refuses it after reading).
pub const MOST_ATTACHMENT_BYTES: u64 = mailcraft_engine::cmd::compose::MAX_ATTACHMENT as u64;

/// The most bytes read for one pick together: on the desktop that much memory, in the browser
/// more than a page can hold at all, and the message being written would go down with it.
pub const MOST_ATTACHED_BYTES: u64 = 256 << 20;

/// Which of a pick's files are read, from their sizes alone, before any is read: in order, at
/// most [`MOST_ATTACHED`], none larger than [`MOST_ATTACHMENT_BYTES`] (never read; a message
/// couldn't carry it), and none from the first that would take the pick past
/// [`MOST_ATTACHED_BYTES`] together. `None` is read; `Some` says why it isn't. The host that
/// picks in the browser does this before reading anything, and so does the desktop.
pub fn reads_of_pick(sizes: &[u64]) -> Vec<Option<crate::Unread>> {
    let mut total: u64 = 0;
    let mut past_total = false;
    sizes
        .iter()
        .enumerate()
        .map(|(i, size)| {
            if i >= MOST_ATTACHED {
                return Some(crate::Unread::PastMost);
            }
            if *size > MOST_ATTACHMENT_BYTES {
                return Some(crate::Unread::TooLarge);
            }
            past_total |= total.saturating_add(*size) > MOST_ATTACHED_BYTES;
            if past_total {
                return Some(crate::Unread::PastTotal);
            }
            total = total.saturating_add(*size);
            None
        })
        .collect()
}

/// Attach each of `paths`, in the order the dialog lists them, to the message being written
/// `asking` (#286), reading only what [`reads_of_pick`] allows by their sizes. Said once: how
/// many went in, and why one didn't ([`attached_said`]).
pub(crate) fn attach_all(app: &mut MailApp, paths: &[String], asking: Option<u64>) -> Result<Value, String> {
    // A file whose size can't be read (gone since it was picked, or not the owner's to read)
    // is never read either: said with what went wrong, and the plan is of the files whose sizes
    // are known, each kept beside its own path.
    // Only the first MOST_ATTACHED are looked at: the rest are never read, so not even asked for.
    let sizes: Vec<Result<u64, String>> =
        paths.iter().take(MOST_ATTACHED).map(|p| std::fs::metadata(p).map(|m| m.len()).map_err(|e| e.to_string())).collect();
    let known: Vec<u64> = sizes.iter().filter_map(|size| size.as_ref().ok().copied()).collect();
    let mut plan = reads_of_pick(&known).into_iter();
    let mut batch = Batch::default();
    for (i, path) in paths.iter().enumerate() {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        match sizes.get(i) {
            None => batch.unread(name, &crate::Unread::PastMost),
            Some(Err(why)) => batch.unread(name, &crate::Unread::Failed(why.clone())),
            Some(Ok(_)) => match plan.next().flatten() {
                None => batch.took(app.run("compose.attach", on_message(json!({"path": path}), asking))),
                Some(why) => batch.unread(name, &why),
            },
        }
    }
    attached_said(app, batch)
}

/// What attaching several files came to: how many went in, the first reason one didn't, and
/// how many weren't read at all, past the most files or the most bytes of one pick.
#[derive(Default)]
struct Batch {
    attached: usize,
    failed: Option<String>,
    past_most: usize,
    past_total: usize,
}

impl Batch {
    fn took(&mut self, r: Result<Value, String>) {
        match r {
            Ok(_) => self.attached += 1,
            Err(e) => self.failed = self.failed.take().or(Some(e)),
        }
    }

    /// `name` wasn't read, for `why` (a `Failed` carries only what went wrong).
    fn unread(&mut self, name: &str, why: &crate::Unread) {
        match why {
            crate::Unread::Failed(why) => self.took(Err(crate::i18n::fmt(tl!("{name} couldn't be read ({why})"), &[("name", name), ("why", why)]))),
            crate::Unread::TooLarge => {
                let mb = (MOST_ATTACHMENT_BYTES >> 20).to_string();
                self.took(Err(crate::i18n::fmt(tl!("{name} is larger than {mb} MB"), &[("name", name), ("mb", &mb)])));
            }
            crate::Unread::PastMost => self.past_most += 1,
            crate::Unread::PastTotal => self.past_total += 1,
        }
    }
}

/// Say once what attaching a pick of files came to: how many went in, the first reason one
/// didn't, and that the rest were left out when more than [`MOST_ATTACHED`] were picked or
/// they would come to more than [`MOST_ATTACHED_BYTES`] together. An error only when none
/// went in.
fn attached_said(app: &mut MailApp, batch: Batch) -> Result<Value, String> {
    app.ui.backstage = false;
    let Batch { attached, failed, past_most, past_total } = batch;
    let mut said = tln!(attached, "Attached {n} file", "Attached {n} files");
    if past_most > 0 {
        let most = MOST_ATTACHED.to_string();
        let rest = tln!(past_most, "{n} more was left out: at most {most} files at a time", "{n} more were left out: at most {most} files at a time");
        said = format!("{said} · {}", crate::i18n::fmt(&rest, &[("most", &most)]));
    }
    if past_total > 0 {
        let mb = (MOST_ATTACHED_BYTES >> 20).to_string();
        let rest = tln!(past_total, "{n} more was left out: at most {mb} MB at a time", "{n} more were left out: at most {mb} MB at a time");
        said = format!("{said} · {}", crate::i18n::fmt(&rest, &[("mb", &mb)]));
    }
    let mut r = json!({"attached": attached});
    if past_most + past_total > 0 {
        r["leftOut"] = json!(past_most + past_total);
    }
    match failed {
        Some(e) if attached == 0 => {
            app.status(e.clone());
            Err(e)
        }
        Some(e) => {
            app.status(format!("{said} · {e}"));
            r["failed"] = json!(e);
            Ok(r)
        }
        None => {
            app.status(said);
            Ok(r)
        }
    }
}

/// What a file is for when nobody said: a mailbox opens, a message/calendar/contact file is
/// brought in, anything else is attached to the message being written `writing`, if there is
/// one. A picture let go over a message in HTML (`let_go`) goes into its text, at the caret, as
/// Insert › Pictures puts it: the system says nothing of where it was let go.
fn purpose_of(app: &MailApp, name: &str, writing: Option<u64>, let_go: bool) -> &'static str {
    use mailcraft_engine::io::Format;
    match (Format::from_extension(name), writing) {
        (Some(Format::Mailbox), _) => "mailbox",
        (_, None) => "import",
        (None, Some(c)) if let_go && is_picture_name(name) && takes_pictures(app, c) => "bodyPicture",
        (_, Some(_)) => "attach",
    }
}

/// Whether `name` is that of a picture Insert › Pictures takes, by its extension.
fn is_picture_name(name: &str) -> bool {
    let ext = std::path::Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
    matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg" | "jpe" | "jfif" | "gif" | "webp"))
}

/// Whether the message being written `compose` takes pictures in its text: it is in HTML, and no
/// signature is open (the editing commands are the signature's then).
fn takes_pictures(app: &MailApp, compose: u64) -> bool {
    app.session.signature_edit.is_none() && app.session.composing_by_id(compose).is_some_and(|c| c.format == mailcraft_engine::BodyFormat::Html)
}

/// `params` for a command on the message being written `asking` (none: the current one).
fn on_message(mut params: Value, asking: Option<u64>) -> Value {
    if let (Some(compose), Some(map)) = (asking, params.as_object_mut()) {
        map.insert("compose".into(), json!(compose));
    }
    params
}

/// A picture let go over the message being written `asking`, put in its text; one the text can't
/// take (a file that is no picture after all, an animated one over the cap, one past the
/// message's thirty pictures or 20 MB) is attached instead, so that a file let go over a message
/// never goes nowhere. `picture` and `attachment` are the two commands' params for the file `name`.
fn in_text_or_attached(app: &mut MailApp, name: &str, picture: Value, attachment: Value, asking: Option<u64>) -> Result<Value, String> {
    let why = match app.execute("insert.picture", on_message(picture, asking)) {
        Ok(r) => return Ok(r),
        Err(e) => app.refusal_said(&e),
    };
    let r = app.run("compose.attach", on_message(attachment, asking))?;
    app.status(crate::i18n::fmt(tl!("{name} is attached: it can't go in the text ({why})"), &[("name", name), ("why", &why)]));
    Ok(r)
}

fn opened_path(app: &mut MailApp, purpose: &str, path: &str, asking: Option<u64>) -> Result<Value, String> {
    // A key file (#30): read here, at most a key file's size, and handed on as bytes, never as a
    // path a command opens.
    if crate::security::is_purpose(purpose) {
        crate::security::picked(app, purpose, path, read_key_file(path));
        return Ok(json!({"picked": purpose}));
    }
    let r = match purpose {
        "mailbox" => app.run("file.open", json!({"path": path})),
        "attach" => app.run("compose.attach", on_message(json!({"path": path}), asking)),
        "bodyPicture" => app.run("insert.picture", on_message(json!({"path": path}), asking)),
        "picture" => {
            crate::signatures::add_picture(app, json!({"path": path}));
            return Ok(json!({"picture": path}));
        }
        _ => app.run("file.import", json!({"path": path})),
    };
    // (A mailbox goes into Recent, and File closes, once it is open: `MailApp::run`.)
    if r.is_ok() && purpose != "mailbox" {
        app.ui.backstage = false;
    }
    r
}

/// The key file at `path`, of at most [`crate::own_keys::MAX_FILE`] bytes.
fn read_key_file(path: &str) -> Result<Vec<u8>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::io::Read as _;
        let too_large = || tl!("That file is larger than a key file can be.").to_string();
        let file =
            std::fs::File::open(path).map_err(|e| crate::i18n::fmt(tl!("The file couldn't be read ({why})"), &[("why", &e.kind().to_string())]))?;
        let max = crate::own_keys::MAX_FILE as u64;
        if file.metadata().map(|m| !m.is_file() || m.len() > max).unwrap_or(true) {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        file.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(|e| e.kind().to_string())?;
        if bytes.len() as u64 > max {
            return Err(too_large());
        }
        Ok(bytes)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err(tl!("The browser can't read files by path").to_string())
    }
}

/// The mailbox file at `path` was opened: first in File's Recent, and File closes.
pub(crate) fn remember_recent(app: &mut MailApp, path: &str) {
    app.ui.backstage = false;
    app.ui.recent.retain(|p| p != path);
    app.ui.recent.insert(0, path.to_string());
    app.ui.recent.truncate(10);
}

/// Something the program was started with or handed: a file, a file named the way desktops name
/// one (`file://`), or a `mailto:` link, which starts a new message. A file is attached to the
/// message the window with the keyboard writes ([`crate::windows::compose_window::target`]):
/// from the main window, the reading pane's alone, never one in a window behind it.
pub(crate) fn dropped_path(app: &mut MailApp, path: &str) {
    landed(app, path, crate::windows::compose_window::target(app), false);
}

/// A file let go over a window: the one showing the message being written `writing`, or one
/// with none. That message takes it whether or not its window has the keyboard (a file dragged
/// from the desktop leaves the keyboard where it was).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn let_go(app: &mut MailApp, path: &str, writing: Option<u64>) {
    // (A mailbox let go with it, before it, may have closed that message.)
    let writing = writing.filter(|c| app.session.composing_by_id(*c).is_some());
    landed(app, path, writing, true);
}

fn landed(app: &mut MailApp, path: &str, writing: Option<u64>, let_go: bool) {
    if is_mailto_link(path) {
        // A link from outside doesn't destroy a message being written: it is saved to Drafts
        // first, and if it can't be, the link waits for the owner.
        let saved = app.session.compose.as_ref().is_some_and(|c| c.dirty);
        if saved && let Err(e) = app.run("compose.saveDraft", json!({})) {
            app.status(crate::i18n::fmt(
                tl!("A link asked for a new message, but the one you are writing couldn't be saved first: {why}"),
                &[("why", &e)],
            ));
            return;
        }
        if let Err(e) = app.run("mail.new", json!({"mailto": path.trim()})) {
            app.status(e);
        } else if saved {
            app.status(tl!("The message you were writing was saved to Drafts; a link opened a new one"));
        }
        return;
    }
    let path = local_path(path);
    let purpose = purpose_of(app, &path, writing, let_go);
    // Mail from a file dropped on the window or handed over by the system (an exported folder
    // double-clicked, #1401) is asked about first: how many messages, and where they go.
    if purpose == "import" && is_mail_file(&path) {
        wait_to_ask(app, path);
        return;
    }
    if purpose == "bodyPicture" {
        if in_text_or_attached(app, &file_name(&path), json!({"path": path}), json!({"path": path}), writing).is_ok() {
            app.ui.backstage = false;
        }
        return;
    }
    let _ = opened_path(app, purpose, &path, writing);
}

/// What `file.import` would take the file at `path` for: by its extension, and for a name without
/// one MailCraft knows, by how the file begins.
fn kind_of(path: &str) -> Option<mailcraft_engine::io::Format> {
    use mailcraft_engine::io::Format;
    #[cfg(not(target_arch = "wasm32"))]
    if Format::from_extension(path).is_none() {
        use std::io::Read as _;
        let mut head = Vec::new();
        mailcraft_engine::io::regular_file(std::path::Path::new(path)).ok()?.take(512).read_to_end(&mut head).ok()?;
        return Format::detect(path, &head);
    }
    Format::from_extension(path)
}

/// Whether `path` is a file of mail (one message, or many), as `file.import` would take it.
fn is_mail_file(path: &str) -> bool {
    use mailcraft_engine::io::Format;
    matches!(kind_of(path), Some(Format::Eml | Format::Mbox))
}

/// `path` waits its turn to be asked about ([`ask_next`]): once, and no more than
/// [`MOST_WAITING`] at a time.
fn wait_to_ask(app: &mut MailApp, path: String) {
    let asking = matches!(&app.dialog, Some(crate::dialogs::Dialog::Confirm { command, params, .. })
        if command == "file.import" && params.get("path").and_then(Value::as_str) == Some(path.as_str()));
    if !asking && app.opened_waiting.len() < MOST_WAITING && !app.opened_waiting.contains(&path) {
        app.opened_waiting.push_back(path);
    }
    ask_next(app);
}

/// The most calendar and contact files waiting to be asked about; more are left alone.
const MOST_WAITING: usize = 32;

/// [`MailApp::open_from_system`].
pub(crate) fn from_system(app: &mut MailApp, what: &str) {
    use mailcraft_engine::io::Format;
    if is_mailto_link(what) {
        return dropped_path(app, what);
    }
    if is_calendar_link(what) {
        return subscribe_from_link(app, what);
    }
    let path = local_path(what);
    if crate::shared_in::is_share(&path) {
        return crate::shared_in::open(app, &path);
    }
    // (While a message is being written, a file of no kind its name tells is attached to it, below:
    // nothing is imported then.)
    let writing = crate::windows::compose_window::target(app).is_some();
    let kind = if writing { Format::from_extension(&path) } else { kind_of(&path) };
    match kind {
        Some(Format::Eml) => {
            // Read in a window of its own and filed nowhere (#515): the owner keeps it with Move
            // to Folder or Save As, and closing the window leaves nothing in the mailbox.
            app.ui.backstage = false;
            // (No frame may have been drawn since a message was sent: its window is no longer one.)
            crate::windows::let_go_of_gone(app);
            let opened = crate::opened_message::read(&path).and_then(|o| app.windows.add_file(o.message, o.bytes, 0));
            if let Err(e) = opened {
                app.status(e);
            }
        }
        Some(Format::Ics | Format::Vcf) => wait_to_ask(app, path),
        _ => dropped_path(app, &path),
    }
}

/// Save As in the window of a message file ([`crate::opened_message`]): the file's own bytes,
/// where the owner says (a download in the browser).
pub(crate) fn save_opened(app: &mut MailApp, window: u64, m: &mailcraft_model::Message, bytes: &[u8]) {
    let name = mailcraft_engine::cmd::file::eml_name(m);
    if let Some(save) = &app.services.download {
        match save(&name, bytes) {
            Ok(()) => app.status(crate::i18n::fmt(tl!("Downloaded {name}"), &[("name", &name)])),
            Err(e) => app.status(e),
        }
        return;
    }
    let _ = ask(
        app,
        FileDialogRequest::Save { name },
        AfterPick::Export { command: "ui.saveWindowMessage".to_string(), params: json!({"window": window}) },
    );
}

/// Whether `text` is a `mailto:` link, by its scheme.
fn is_mailto_link(text: &str) -> bool {
    text.trim().get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
}

/// Whether `text` is a link to a calendar on the web as a browser hands one over: `webcal://` or
/// `webcals://`. (An `https://` address is no such link: it could be anything.)
pub fn is_calendar_link(text: &str) -> bool {
    text.trim().split_once("://").is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("webcal") || scheme.eq_ignore_ascii_case("webcals"))
}

/// A `webcal://` link the system handed over: Subscribe to Internet Calendar opens with the
/// address in it, and nothing is read or kept until the owner presses Subscribe (a link is
/// somebody else's: it never subscribes by itself). The address is checked as text first, and
/// only its host is said (the rest may be a secret). A dialog that is open stays: the link is
/// left alone, and the status bar says so.
fn subscribe_from_link(app: &mut MailApp, link: &str) {
    let host = match mailcraft_model::subscription::check_address(link) {
        Ok(checked) => checked.host,
        Err(problem) => return app.status(problem.message()),
    };
    if app.dialog.is_some() {
        return app.status(tl!("A calendar link was left alone: close the open dialog, then open the link again"));
    }
    let Some(dialog) = crate::dialogs::open_dialog(app, "subscribe", &json!({"address": link.trim()})) else { return };
    app.ui.backstage = false;
    app.set_dialog(Some(dialog));
    app.status(crate::i18n::fmt(tl!("A link to the calendar at {host}: nothing is read until you press Subscribe"), &[("host", &host)]));
}

/// The next calendar or contact file the system asked MailCraft to open, asked about once
/// nothing else is: Import runs `file.import` with it, Cancel leaves it. The question is the
/// window's, so only the owner answers it (an agent can't name a file to import).
pub(crate) fn ask_next(app: &mut MailApp) {
    if app.dialog.is_some() {
        return;
    }
    let Some(path) = app.opened_waiting.pop_front() else { return };
    let ask = import_question(app, &path);
    app.set_dialog(Some(crate::dialogs::Dialog::Confirm { command: "file.import".to_string(), params: json!({"path": path}), ask: Box::new(ask) }));
}

/// The name of the folder mail imported now goes to (#1401): the folder in view, or, for a
/// folder of an account a server keeps, this computer's Imported folder.
fn import_target(app: &MailApp) -> String {
    use mailcraft_engine::io::{Lands, lands_in, mail_aimed_at};
    let mb = &app.session.mailbox;
    // Where `file.import` with no folder named puts mail: the folder in view, never an Outbox
    // (its account's Drafts or Inbox), and this computer's Drafts or Imported for a server's.
    let landed = mail_aimed_at(mb, app.session.view.folder, None, true).ok().map(|aimed| lands_in(mb, aimed));
    match landed {
        Some(Lands::Folder(f)) => mb.folder(f).map_or_else(|| mailcraft_model::IMPORTED.to_string(), |f| crate::nav::folder_name(f).to_string()),
        _ => mailcraft_model::IMPORTED.to_string(),
    }
}

/// Largest mail file counted for the question before an import: a larger one is not read on the
/// window's thread just to count it, and the question says no number.
const MOST_COUNTED: u64 = 8 << 20;

/// How many messages the mail file at `path` holds, read as the import would read it; `None`
/// when it can't be read (the import then says why) or is larger than [`MOST_COUNTED`].
#[cfg(not(target_arch = "wasm32"))]
fn messages_in_file(path: &str) -> Option<usize> {
    use std::io::Read as _;
    let file = mailcraft_engine::io::regular_file(std::path::Path::new(path)).ok()?;
    if file.metadata().ok()?.len() > MOST_COUNTED {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MOST_COUNTED.saturating_add(1)).read_to_end(&mut bytes).ok()?;
    if u64::try_from(bytes.len()).map_or(true, |n| n > MOST_COUNTED) {
        return None;
    }
    mailcraft_engine::io::count_messages(path, &bytes)
}

#[cfg(target_arch = "wasm32")]
fn messages_in_file(_path: &str) -> Option<usize> {
    None
}

/// What the owner is asked before a file from outside is imported: mail (#1401), a calendar or
/// contacts.
pub(crate) fn import_question(app: &MailApp, path: &str) -> crate::dialogs::Question {
    use mailcraft_engine::io::Format;
    let name = file_name(path);
    if is_mail_file(path) {
        let folder = import_target(app);
        let text = match messages_in_file(path) {
            Some(n) => crate::i18n::fmt(
                &tln!(n, "Import {n} message from {name} into {folder}?", "Import {n} messages from {name} into {folder}?"),
                &[("name", &name), ("folder", &folder)],
            ),
            None => crate::i18n::fmt(tl!("Import the messages in {name} into {folder}?"), &[("name", &name), ("folder", &folder)]),
        };
        let text = format!("{text} {}", tl!("Messages already in that folder are left out."));
        return crate::dialogs::Question::new(tl!("Import Mail"), text, tl!("Import"), Value::Null);
    }
    let (title, text) = if kind_of(path) == Some(Format::Vcf) {
        (tl!("Import Contacts"), crate::i18n::fmt(tl!("Import the contacts in {name} into Contacts?"), &[("name", &name)]))
    } else {
        (tl!("Import Calendar File"), crate::i18n::fmt(tl!("Import the appointments and tasks in {name} into your calendar?"), &[("name", &name)]))
    };
    crate::dialogs::Question::new(title, text, tl!("Import"), Value::Null)
}

/// The path a `file://` URL names (percent-decoded; `file:///C:/x` is `C:/x`, `file:///home/x`
/// is `/home/x`); anything else is taken to be a path already.
pub fn local_path(text: &str) -> String {
    let Some(rest) = text.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("file://")).and_then(|_| text.get(7..)) else {
        return text.to_string();
    };
    // Only this computer's files: `file://host/share` is left for the system to refuse.
    let Some(path) = rest.strip_prefix("localhost/").map(|p| format!("/{p}")).or_else(|| rest.starts_with('/').then(|| rest.to_string())) else {
        return text.to_string();
    };
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let hex = |at: usize| bytes.get(at).and_then(|h| char::from(*h).to_digit(16)).and_then(|d| u8::try_from(d).ok());
        match (b, hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high << 4) | low);
                i += 3;
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }
    let path = String::from_utf8_lossy(&out).into_owned();
    // A drive letter after the leading slash is a Windows path.
    let mut chars = path.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some('/'), Some(drive), Some(':')) if drive.is_ascii_alphabetic() => path.get(1..).unwrap_or("").to_string(),
        _ => path,
    }
}

/// Files that arrived asynchronously: from the web picker, each for what it was opened for and
/// for the message that asked ([`crate::Delivered::asked`]); dropped in the browser, each for
/// what its kind says, to the message with the keyboard. A picker that was cancelled delivers
/// nothing, so what it was opened for is never what a dropped file is taken for. Files picked
/// to attach arrive together, and the files of one pick for one message are a batch, as on the
/// desktop: each in turn, and said once ([`attached_said`]); two picks for the same message
/// ([`crate::Delivered::pick`]) are said each by itself.
pub(crate) fn drain_inbox(app: &mut MailApp) {
    let take = |inbox: &Option<crate::Inbox>| {
        inbox.as_ref().map(|inbox| std::mem::take(&mut *inbox.lock().unwrap_or_else(|e| e.into_inner()))).unwrap_or_default()
    };
    let mut files = take(&app.services.picked);
    files.extend(take(&app.services.inbox));
    let mut files = files.into_iter().peekable();
    while let Some(first) = files.next() {
        let Some(("attach", asking)) = first.asked.as_ref().map(|(purpose, asking)| (purpose.as_str(), *asking)) else {
            delivered_one(app, first);
            continue;
        };
        // The rest of its pick: what follows it, picked to attach for the same message in the
        // same pick (a pick is delivered whole, under one lock).
        let number = first.pick;
        let mut pick = vec![first];
        while let Some(next) = files.next_if(|d| d.pick == number && d.asked.as_ref().is_some_and(|(p, a)| p == "attach" && *a == asking)) {
            pick.push(next);
        }
        if pick.len() == 1
            && let Some(one) = pick.pop()
        {
            delivered_one(app, one);
            continue;
        }
        let mut batch = Batch::default();
        for d in pick {
            match d.bytes {
                Ok(bytes) => batch.took(app.run("compose.attach", on_message(json!({"name": d.name, "data": encode(&bytes)}), asking))),
                Err(why) => batch.unread(&d.name, &why),
            }
        }
        let _ = attached_said(app, batch);
    }
}

/// One file that arrived: opened, brought in, attached or put in the body, as it was picked for.
fn delivered_one(app: &mut MailApp, d: crate::Delivered) {
    let dropped = d.asked.is_none();
    let (purpose, asking) = d.asked.unwrap_or_else(|| {
        let writing = crate::windows::compose_window::target(app);
        (purpose_of(app, &d.name, writing, true).to_string(), writing)
    });
    if crate::security::is_purpose(&purpose) {
        let bytes = d.bytes.map_err(|_| crate::i18n::fmt(tl!("{name} couldn't be read"), &[("name", &d.name)]));
        crate::security::picked(app, &purpose, &d.name, bytes);
        return;
    }
    let bytes = match d.bytes {
        Ok(bytes) => bytes,
        Err(why) => {
            let mut batch = Batch::default();
            batch.unread(&d.name, &why);
            let _ = attached_said(app, batch);
            return;
        }
    };
    let (name, data) = (d.name, encode(&bytes));
    let r = match purpose.as_str() {
        "mailbox" => app.run("file.open", json!({"name": name, "data": data})),
        "attach" => app.run("compose.attach", on_message(json!({"name": name, "data": data}), asking)),
        "bodyPicture" if dropped => in_text_or_attached(app, &name, json!({"file": name, "data": data}), json!({"name": name, "data": data}), asking),
        "bodyPicture" => app.run("insert.picture", on_message(json!({"file": name, "data": data}), asking)),
        _ => app.run("file.import", json!({"name": name, "data": data})),
    };
    if r.is_ok() {
        app.ui.backstage = false;
    }
}

/// Base64 for handing bytes to commands (the engine has the full codec; the front end only needs
/// these two directions and no dependency for them).
pub(crate) mod base64_lite {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b = [chunk.first().copied().unwrap_or(0), chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
                if i <= chunk.len() {
                    out.push(TABLE.get(((n >> shift) & 63) as usize).copied().unwrap_or(b'A') as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(text.len() / 4 * 3);
        let (mut acc, mut bits) = (0u32, 0u32);
        for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
            let v = TABLE.iter().position(|t| *t == c)? as u32;
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod attach_many_tests;

#[cfg(test)]
mod export_name_tests;
#[cfg(test)]
mod save_copy_tests;

#[cfg(test)]
mod system_tests;

#[cfg(test)]
mod mail_drop_tests;

#[cfg(test)]
mod tests {
    use super::base64_lite::{decode, encode};
    use super::local_path;

    #[test]
    fn file_urls_become_paths() {
        assert_eq!(local_path("file:///home/avery/Mail/a%20note.eml"), "/home/avery/Mail/a note.eml");
        assert_eq!(local_path("FILE:///C:/Users/avery/caf%C3%A9.ics"), "C:/Users/avery/café.ics");
        assert_eq!(local_path("file://localhost/tmp/x.vcf"), "/tmp/x.vcf");
        // Not this computer's, not a URL, or broken: left as it came.
        assert_eq!(local_path("file://server/share/x.eml"), "file://server/share/x.eml");
        assert_eq!(local_path("C:\\mail\\100%.eml"), "C:\\mail\\100%.eml");
        assert_eq!(local_path("file:///tmp/100%zz%"), "/tmp/100%zz%");
        assert_eq!(local_path("file"), "file");
        assert_eq!(local_path(""), "");
    }

    #[test]
    fn base64_round_trips() {
        for bytes in [&b""[..], b"a", b"ab", b"abc", b"abcd", &[0u8, 255, 7, 200, 13]] {
            assert_eq!(decode(&encode(bytes)).as_deref(), Some(bytes));
        }
        assert_eq!(encode(b"hello"), "aGVsbG8=");
        assert_eq!(decode("aGVs\nbG8="), Some(b"hello".to_vec()));
        assert_eq!(decode("***"), None);
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `PHOTO`: a contact's picture, when the card gives its bytes.
//!
//! Read in the forms the versions have: vCard 2.1 (`PHOTO;JPEG;ENCODING=BASE64:`), 3.0
//! (`PHOTO;ENCODING=b;TYPE=JPEG:`, RFC 2426) and 4.0 (`PHOTO:data:image/jpeg;base64,…`, RFC 6350).
//! What it is follows from its bytes, whatever the card calls it: a PNG, JPEG or GIF within
//! [`ContactPicture::MAX_BYTES`] is kept ([`ContactPicture::new`]), anything else is dropped. A
//! picture given as an address (`PHOTO;VALUE=uri:https://…`) is never fetched, and isn't kept:
//! looking it up would tell whoever keeps it that the card is being looked at. Written as vCard
//! 3.0.

use mailcraft_model::ContactPicture;

use crate::lines::ContentLine;
use crate::text::{base64_bytes, unescape};

/// Most characters of a value read for a picture: the base64 of [`ContactPicture::MAX_BYTES`], with
/// room for line breaks and a `data:` header. A longer one is too large, and isn't decoded.
const MAX_VALUE: usize = ContactPicture::MAX_BYTES / 3 * 4 + ContactPicture::MAX_BYTES / 16 + 1024;

/// The picture of one `PHOTO` line; `None` for one that holds none kept (an address, junk,
/// another kind of file, one too large).
pub(crate) fn read(line: &ContentLine) -> Option<ContactPicture> {
    if line.value.len() > MAX_VALUE {
        return None;
    }
    let bytes = match line.param("ENCODING").unwrap_or("").to_ascii_uppercase().as_str() {
        "B" | "BASE64" => base64_bytes(&line.value),
        _ => {
            let value = unescape(&line.value);
            let value = value.trim();
            if !value.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:")) {
                // An address (`https:`, `cid:`, a file's), or text: never fetched.
                return None;
            }
            let (head, data) = value.get(5..)?.split_once(',')?;
            if !head.split(';').any(|p| p.trim().eq_ignore_ascii_case("base64")) {
                // A picture's bytes are never written as percent-escaped text in practice.
                return None;
            }
            base64_bytes(data)
        }
    };
    ContactPicture::new(bytes)
}

/// The `PHOTO` line of `picture`; `None` for one the reader wouldn't keep as itself (a mailbox
/// file's is hostile too).
pub(crate) fn line(picture: &ContactPicture) -> Option<String> {
    let kept = ContactPicture::new(picture.data.to_vec())?;
    (kept.mime == picture.mime)
        .then(|| format!("PHOTO;ENCODING=b;TYPE={}:{}", kept.vcard_type(), mailcraft_charset::base64::STANDARD.encode(kept.data.as_slice())))
}

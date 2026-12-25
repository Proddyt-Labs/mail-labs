// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The server's Outbox, listed while it holds mail (#747), has its name read as every folder's is
//! (#454): a tab or a line break in it parts words.

use super::*;
use crate::folder::FolderId;

fn outbox_named(name: &str) -> Specials {
    let outbox = FolderInfo {
        id: FolderId::new("Out1").unwrap(),
        change_key: None,
        display_name: name.to_owned(),
        total_count: Some(1),
        unread_count: Some(0),
        child_folder_count: Some(0),
        class: "IPF.Note".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    Specials { outbox: Some(outbox), ..Specials::default() }
}

#[test]
fn the_servers_outbox_with_mail_is_named_as_every_folder_is() {
    let mut deltas = EwsFolderDeltas::default();
    assert_eq!(server_outbox(&mut deltas, &outbox_named("Out\tbox\n2")), None);
    assert_eq!(deltas.changed.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Out box 2"]);
    let mut deltas = EwsFolderDeltas::default();
    server_outbox(&mut deltas, &outbox_named("Out\u{7f}box"));
    assert_eq!(deltas.changed.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Outbox"]);
    // A name of nothing is still no folder.
    let mut deltas = EwsFolderDeltas::default();
    server_outbox(&mut deltas, &outbox_named("\t "));
    assert!(deltas.changed.is_empty());
}

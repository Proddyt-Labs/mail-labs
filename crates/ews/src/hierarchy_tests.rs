// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The name of an Exchange server's folder as its hierarchy says it (#454): a line break or a tab
//! in it parts words, as in every name coming in.

use super::*;

fn page_of(names: &[&str]) -> HierarchyPage {
    let folders: String = names
        .iter()
        .enumerate()
        .map(|(n, name)| format!("<t:Create><t:Folder><t:FolderId Id=\"F{n}\"/><t:ParentFolderId Id=\"Root\"/><t:DisplayName>{name}</t:DisplayName></t:Folder></t:Create>"))
        .collect();
    let body = format!(
        "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><m:SyncFolderHierarchyResponse xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><m:ResponseMessages>\
         <m:SyncFolderHierarchyResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:SyncState>s1</m:SyncState><m:IncludesLastFolderInRange>true</m:IncludesLastFolderInRange><m:Changes>{folders}</m:Changes></m:SyncFolderHierarchyResponseMessage>\
         </m:ResponseMessages></m:SyncFolderHierarchyResponse></s:Body></s:Envelope>"
    );
    SyncFolderHierarchy::new("").answer(&Reply::parse(body.as_bytes()).unwrap()).unwrap()
}

#[test]
fn a_line_break_or_a_tab_in_a_folders_name_parts_its_words() {
    let page = page_of(&["Team\tProjects&#10;2026", " \t ", "Q3  Reports ", "A\u{7f}B", "\u{200b}"]);
    let names: Vec<&str> = page.changed.iter().map(|f| f.name.as_str()).collect();
    // (A name of nothing is no folder, as before.)
    // (Another control character goes, as from Microsoft and JMAP; a name that shows nothing is a
    // folder still.)
    assert_eq!(names, ["Team Projects 2026", "Q3 Reports", "AB", "Folder"]);
    assert_eq!(page.unreadable.len(), 1);
    // Each says the server names it otherwise; one named plainly doesn't (#454).
    assert!(page.changed.iter().all(|f| f.name_cleaned));
    assert!(page_of(&["Team Projects"]).changed.iter().all(|f| !f.name_cleaned));
}

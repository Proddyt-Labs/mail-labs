// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the window shows when MailCraft starts (#1400): Mail, or the module that was open when
//! it was closed.

/// File › Options › General › When MailCraft starts, show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartView {
    /// Mail, whatever was open before.
    #[default]
    Mail,
    /// The module in view when MailCraft was closed: Mail, Calendar, People or Tasks.
    Last,
}

impl StartView {
    /// In picker order.
    pub const ALL: [StartView; 2] = [StartView::Mail, StartView::Last];

    /// The value used in `ui.json` and by the `ui.startView` command.
    pub fn code(self) -> &'static str {
        match self {
            StartView::Mail => "mail",
            StartView::Last => "last",
        }
    }

    pub fn from_code(code: &str) -> Option<StartView> {
        StartView::ALL.into_iter().find(|s| s.code().eq_ignore_ascii_case(code.trim()))
    }

    /// The English name (translated with `tl!` where shown).
    pub fn label(self) -> &'static str {
        match self {
            StartView::Mail => "Mail",
            StartView::Last => "What was open when it was closed",
        }
    }
}

/// An unknown saved value reads as the default rather than discarding the whole `ui.json`.
impl<'de> serde::Deserialize<'de> for StartView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
        Ok(v.as_str().and_then(StartView::from_code).unwrap_or_default())
    }
}

impl serde::Serialize for StartView {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.code())
    }
}

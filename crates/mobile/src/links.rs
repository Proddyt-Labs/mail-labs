// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where a link of a message really goes. Only `http`, `https`, `mailto`, `tel` and `cid` are
//! followed; a web address is read by `mailcraft-link`, which writes it the way it is shown and
//! launched, so that the host shown is the host reached. Everything else is no link.

use mailcraft_link::WebLink;
use mailcraft_model::link_rules::Rules;

use crate::records::{LinkKind, LinkRules, LinkTarget};

/// `url` as a link that may be followed, or `None` when it is none: another scheme, a control or
/// invisible format character in it, a web address that is read in more than one way or has no
/// host, or one too long.
///
/// A web address that `rules` lets lose its tracking codes is shown and opened without them, and
/// `original` keeps it as written.
#[uniffi::export]
pub fn link_target(url: String, rules: LinkRules) -> Option<LinkTarget> {
    let mut target = vouched(url)?;
    let rules = Rules { on: true, keep: rules.keep, untouched: rules.untouched };
    if target.kind == LinkKind::Web
        && let Some(clean) = rules.clean(&target.shown)
    {
        target.original = Some(std::mem::replace(&mut target.shown, clean));
    }
    Some(target)
}

/// `url` as it is, when it may be followed: no tracking code comes off here.
pub(crate) fn vouched(url: String) -> Option<LinkTarget> {
    let url = url.trim_matches(' ');
    if !mailcraft_html::is_safe_url(url) {
        return None;
    }
    let scheme = url.split_once(':').map(|(s, _)| s.to_ascii_lowercase())?;
    match scheme.as_str() {
        "http" | "https" => WebLink::parse(url).map(|l| LinkTarget { kind: LinkKind::Web, shown: l.into_string(), original: None }),
        "mailto" => Some(LinkTarget { kind: LinkKind::Mail, shown: url.to_string(), original: None }),
        // Android matches a scheme in lower case only.
        "tel" => Some(LinkTarget { kind: LinkKind::Phone, shown: format!("tel:{}", url.split_once(':').map_or("", |(_, n)| n)), original: None }),
        "cid" => Some(LinkTarget { kind: LinkKind::Part, shown: url.to_string(), original: None }),
        _ => None,
    }
}

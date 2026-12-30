// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The tracking codes taken off a link when it is opened or its address copied: our own list,
//! each entry checked against its company's public documentation, and the links left alone.
//! Built in, never downloaded, and not taken from any other program's list.
//!
//! Not on the list: Instagram's `igshid` (nothing published about it); Marketo's `mkt_tok` (its
//! forms are filled in by it,
//! <https://experienceleague.adobe.com/en/docs/experience-cloud-kcs/kbarticles/ka-28213>); and
//! Omeda's `oly_enc_id` and `oly_anon_id` (some sign-ins may depend on them, and Omeda's
//! redirected conversions fail without them, <https://www.omeda.com/ios-17-updates-omeda-impact>).

use crate::WebLink;

const CODES: [&str; 24] = [
    // Google Analytics' campaign tagging, these nine and no other `utm_` name (`utm_zone` is a
    // place on a map): <https://support.google.com/analytics/answer/10917952>
    "utm_id",
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_source_platform",
    "utm_term",
    "utm_content",
    "utm_creative_format",
    "utm_marketing_tactic",
    // Google Ads: <https://support.google.com/google-ads/answer/9744275>
    "gclid",
    // Google Ads on iOS: <https://support.google.com/google-ads/answer/10417364>
    "gbraid",
    "wbraid",
    // Campaign Manager 360: <https://support.google.com/campaignmanager/answer/9182069>
    "dclid",
    // Meta: <https://developers.facebook.com/documentation/ads-commerce/conversions-api/parameters/fbp-and-fbc>
    "fbclid",
    // Microsoft Advertising: <https://learn.microsoft.com/en-us/advertising/guides/uet-conversion-api-integration>
    "msclkid",
    // TikTok: <https://ads.tiktok.com/help/article/tiktok-click-id>
    "ttclid",
    // X: <https://docs.x.com/x-ads-api/measurement/web-conversions>
    "twclid",
    // LinkedIn: <https://learn.microsoft.com/en-us/linkedin/marketing/conversions/enabling-first-party-cookies>
    "li_fat_id",
    // Yandex: <https://yandex.com/support/metrica/en/data/yclid.html>
    "yclid",
    // Mailchimp: <https://mailchimp.com/developer/marketing/docs/e-commerce/>
    "mc_cid",
    "mc_eid",
    // HubSpot: <https://knowledge.hubspot.com/email/links-in-emails-or-ctas-lead-to-an-error-page>
    "_hsenc",
    "_hsmi",
    // Vero: <https://help.getvero.com/vero-1/customers/what-is-vero_id>
    "vero_id",
];

/// Hosts (and those under them) whose links are never touched.
const LEFT_ALONE: [&str; 42] = [
    // Security services that rewrite links: what they check or sign is the whole address.
    "safelinks.protection.outlook.com",
    "safelinks.protection.office365.us",
    "urldefense.com",
    "urldefense.us",
    "urldefense.proofpoint.com",
    "mimecast.com",
    "mimecastprotect.com",
    "linkprotect.cudasvc.com",
    "secure-web.cisco.com",
    // Check Point and Avanan:
    // <https://sc1.checkpoint.com/documents/Harmony_Email_and_Collaboration/Email_Security/Admin_Guide/Topics/click-time-protection/rewritten-avanan-url.html>
    // <https://sc1.checkpoint.com/documents/Avanan_Admin_Guide/Email_Security/Admin_Guide/Topics/click-time-protection/rewritten-avanan-url.html>
    // <https://blog.checkpoint.com/product-updates/click-time-protection-replaced-url-domain-change/>
    "checkpoint.com",
    "checkpoint.click",
    "avanan.click",
    "url-protection.com",
    // Trellix: <https://docs.trellix.com/data-and-email/docs/enabling-or-disabling-rewriting-urls>
    "fireeye.com",
    // Symantec: <https://support.symantec.com/en_US/article.TECH236164.html>
    "clicktime.symantec.com",
    // Trustwave: <https://support.levelblue.com/software/MailMarshal_SMTP/LevelBlue_MailMarshal_BTM_FAQ.pdf>
    "scanmail.trustwave.com",
    "mailmarshal.cloud",
    // Trend Micro: <https://success.trendmicro.com/en-US/solution/KA-0001374>
    "trendmicro.com",
    // Meetings.
    "teams.microsoft.com",
    "teams.microsoft.us",
    "teams.live.com",
    "teams.cloud.microsoft",
    "zoom.us",
    "zoomgov.com",
    "meet.google.com",
    "webex.com",
    "gotomeeting.com",
    "gotomeet.me",
    "meet.goto.com",
    "whereby.com",
    "meet.jit.si",
    "join.skype.com",
    // Signing in.
    "login.microsoftonline.com",
    "login.microsoft.com",
    "login.live.com",
    "accounts.google.com",
    "login.yahoo.com",
    "api.login.yahoo.com",
    "appleid.apple.com",
    // MailCraft's own.
    "mailcraft.work",
    "mailcraft.me",
    "mailcraft.pro",
];

/// Path segments of a page that signs in.
const SIGN_IN: [&str; 9] = ["login", "signin", "sign-in", "sign_in", "oauth", "oauth2", "authorize", "sso", "saml"];

/// Words that say a link takes the owner off a list or to their choices.
const UNSUBSCRIBE: [&str; 6] = ["unsub", "optout", "opt-out", "opt_out", "opt out", "preference"];

/// Names of what signs an address; so is any name holding `signature` or `hmac`.
const SIGNED: [&str; 9] = ["sig", "_sig", "sign", "hash", "_hash", "mac", "digest", "checksum", "redirect_uri"];

fn is_code(name: &str) -> bool {
    CODES.iter().any(|c| name.eq_ignore_ascii_case(c))
}

fn name_of(pair: &str) -> &str {
    pair.split_once('=').map_or(pair, |(name, _)| name)
}

/// Whether `pair` is a code. A fragment's has to have a `=`, or a heading such as `#gclid` would
/// go.
fn taken(pair: &str, fragment: bool) -> bool {
    (!fragment || pair.contains('=')) && is_code(name_of(pair))
}

/// `params` (between `&`) without the codes: `None` when it holds none.
fn strip(params: &str, fragment: bool) -> Option<String> {
    let code = |pair: &str| taken(pair, fragment);
    if !params.split('&').any(code) {
        return None;
    }
    Some(params.split('&').filter(|pair| !code(pair)).collect::<Vec<_>>().join("&"))
}

/// `%XX` read back, the rest as it is, in lower case: only to decide what to leave alone.
fn readable(text: &str) -> String {
    let mut bytes = text.bytes();
    let mut out = Vec::with_capacity(text.len());
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut ahead = bytes.clone();
            if let (Some(hi), Some(lo)) = (ahead.next().and_then(hex), ahead.next().and_then(hex)) {
                out.push(hi * 16 + lo);
                bytes = ahead;
                continue;
            }
        }
        out.push(b);
    }
    String::from_utf8_lossy(&out).to_ascii_lowercase()
}

fn hex(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).and_then(|d| u8::try_from(d).ok())
}

/// Whether the link is one that is never touched.
fn left_alone(link: &WebLink, path: &str, query: &str, fragment: &str) -> bool {
    let host = link.host().trim_end_matches('.');
    if LEFT_ALONE.iter().any(|d| host.strip_suffix(d).is_some_and(|head| head.is_empty() || head.ends_with('.'))) {
        return true;
    }
    let path = readable(path);
    // An address inside the path: what wraps it may read all that follows as that address's.
    if path.contains("://") {
        return true;
    }
    if host.strip_prefix("www.").unwrap_or(host) == "github.com" && (path == "/ucslabs/mailcraft" || path.starts_with("/ucslabs/mailcraft/")) {
        return true;
    }
    // (A program's own route after `#` signs in as a path does.)
    // (A code's value there is no part of the route.)
    let route = fragment.split('?').next().unwrap_or("").split('&').filter(|pair| !taken(pair, true)).map(readable);
    let signs_in = |part: &str| part.split(['/', '!']).any(|segment| SIGN_IN.contains(&segment));
    if signs_in(&path) || route.into_iter().any(|part| signs_in(&part)) {
        return true;
    }
    // (A route after `#` has a `?` of its own.)
    let pairs = || query.split('&').chain(fragment.split(['&', '?']));
    let names: Vec<String> = pairs().map(|pair| readable(name_of(pair))).collect();
    let named = |list: &[&str]| names.iter().any(|n| list.contains(&n.as_str()));
    if names.iter().any(|n| n.contains("signature") || n.contains("hmac"))
        || named(&SIGNED)
        || (named(&["expires"]) && named(&["key", "keyid", "key-pair-id", "awsaccesskeyid", "googleaccessid", "accesskeyid", "token"]))
    {
        return true;
    }
    // The host, the path and what is not a code: a campaign's own name says nothing.
    let kept = pairs().filter(|pair| !is_code(name_of(pair))).map(readable);
    std::iter::once(host.to_string()).chain([path.clone()]).chain(kept).any(|part| UNSUBSCRIBE.iter().any(|word| part.contains(word)))
}

/// `link` with the tracking codes of its query and of what follows `#` taken off; `None` when
/// there is none to take off, or the link is one that is left alone: unsubscribing and
/// preferences, signed addresses, security services' rewrites, meetings, signing in and
/// MailCraft's own. Nothing else changes: the rest, its order and its escapes stay as they are,
/// and `?` or `#` goes only when nothing is left after it.
pub fn without_tracking_codes(link: &WebLink) -> Option<WebLink> {
    let text = link.as_str();
    let (before, fragment) = text.split_once('#').map_or((text, None), |(b, f)| (b, Some(f)));
    let (base, query) = before.split_once('?').map_or((before, None), |(b, q)| (b, Some(q)));
    // The path: after `scheme://authority`.
    let path = base.split_once("://").and_then(|(_, rest)| rest.find('/').and_then(|at| rest.get(at..))).unwrap_or("");
    // A fragment may be a route with parameters of its own after a `?`: both halves are read.
    let halves = fragment.map(|f| f.split_once('?').map_or((f, None), |(route, params)| (route, Some(params))));
    // A code's pair that holds `;` or a second `?` may be more than one parameter to the server:
    // nothing of such a link is taken off.
    let doubtful = |params: &str, fragment: bool| params.split('&').any(|pair| taken(pair, fragment) && pair.contains([';', '?']));
    if query.is_some_and(|q| doubtful(q, false))
        || halves.is_some_and(|(route, params)| doubtful(route, true) || params.is_some_and(|p| doubtful(p, true)))
    {
        return None;
    }
    let new_query = query.and_then(|q| strip(q, false));
    let new_fragment = halves.and_then(|(route, params)| {
        let new_route = strip(route, true);
        let new_params = params.and_then(|p| strip(p, true));
        if new_route.is_none() && new_params.is_none() {
            return None;
        }
        let mut out = new_route.unwrap_or_else(|| route.to_string());
        if let Some(p) = new_params.as_deref().or(params)
            && !p.is_empty()
        {
            out.push('?');
            out.push_str(p);
        }
        Some(out)
    });
    if (new_query.is_none() && new_fragment.is_none()) || left_alone(link, path, query.unwrap_or(""), fragment.unwrap_or("")) {
        return None;
    }
    let mut out = base.to_string();
    for (mark, new, old) in [('?', new_query, query), ('#', new_fragment, fragment)] {
        let part = match &new {
            Some(new) if new.is_empty() => None,
            Some(new) => Some(new.as_str()),
            None => old,
        };
        if let Some(part) = part {
            out.push(mark);
            out.push_str(part);
        }
    }
    Some(WebLink { text: out, host: link.host.clone(), https: link.https })
}

#[cfg(test)]
#[path = "tracking_tests.rs"]
mod tracking_tests;

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whose `Authentication-Results` is believed: on Exchange Online only the one it writes with its
//! own id above the hop where it took the mail in from the internet, for mail it says came in
//! (AU3-V5); and none that MailCraft itself carried onto a server (AU3-11).
//!
//! The headers are shaped as Exchange Online writes them, with invented hosts, addresses and ids.

use crate::auth_results::{AUTH_AS, Failed, Summary, dkim_passed, failed_check, forget_stamps, summary, vouched};
use crate::sender_warnings::{self, FactsBuilder, Warning};
use crate::{Account, AccountKind, Address, Mailbox, Message, Security, Server};

/// Ada's Microsoft 365 account at Lumen.
fn microsoft() -> Account {
    Account { kind: AccountKind::Microsoft, email: "ada@lumen.example".into(), ..Account::default() }
}

/// The same mailbox reached over IMAP at Microsoft's host.
fn microsoft_imap() -> Account {
    Account {
        kind: AccountKind::Imap,
        email: "ada@lumen.example".into(),
        incoming: Some(Server { host: "outlook.office365.com".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    }
}

fn h(name: &str, value: &str) -> (String, String) {
    (name.into(), value.into())
}

const OWN_PASS: &str = "mx.microsoft.com 1; spf=pass (sender ip is 192.0.2.10) smtp.mailfrom=example.org; dkim=pass (signature was verified) \
                        header.d=example.org;dmarc=pass action=none header.from=example.org;compauth=pass reason=100";
const OWN_FAIL: &str = "mx.microsoft.com 1; spf=fail (sender ip is 198.51.100.7) smtp.mailfrom=example.org; dkim=none (message not signed) \
                        header.d=none;dmarc=fail action=quarantine header.from=example.org;compauth=fail reason=000";
const FORGED_PASS: &str = "mx.microsoft.com 1; dmarc=pass action=none header.from=example.org;compauth=pass reason=100";
const EDGE: &str = "from mail.example.org (192.0.2.10) by AM3PEPF0000A001.mail.protection.outlook.com (10.167.16.1) with Microsoft SMTP Server \
                    id 15.20.1 via Frontend Transport; Tue, 3 Nov 2026 10:00:01 +0000";

/// Exchange's hops inside, topmost first.
fn inside() -> Vec<(String, String)> {
    vec![
        h(
            "Received",
            "from AM9PR01MB1234.eurprd01.prod.outlook.com (2603:10a6::1) by DB9PR01MB5678.eurprd01.prod.outlook.com with HTTPS; Tue, 3 Nov 2026 10:00:03 +0000",
        ),
        h(
            "Received",
            "from AS9PR06CA0001.eurprd06.prod.outlook.com (2603:10a6::2) by AM9PR01MB1234.eurprd01.prod.outlook.com (2603:10a6::1) with Microsoft SMTP Server; Tue, 3 Nov 2026 10:00:02 +0000",
        ),
        h(
            "Received",
            "from AM3PEPF0000A001.eurprd04.prod.outlook.com (2603:10a6::3) by AS9PR06CA0001.outlook.office365.com (2603:10a6::2) with Microsoft SMTP Server; Tue, 3 Nov 2026 10:00:02 +0000",
        ),
    ]
}

/// What the sender wrote, `extra` among it.
fn senders(extra: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out = vec![h("DKIM-Signature", "v=1; a=rsa-sha256; d=example.org; s=s1; b=AAAA"), h("From", "Bank <alerts@example.org>")];
    out.extend(extra);
    out.push(h("Subject", "Your statement"));
    out
}

/// Exchange's stamps, written below the sender's headers.
fn stamps(direction: &str, auth_as: &str) -> Vec<(String, String)> {
    vec![
        h("X-MS-Exchange-Organization-MessageDirectionality", direction),
        h(AUTH_AS, auth_as),
        h("X-MS-Exchange-CrossTenant-FromEntityHeader", "Internet"),
    ]
}

/// Mail from outside as Exchange Online delivers it, its verdict `results` above the edge hop.
fn external(results: &str, below: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut headers = inside();
    headers.push(h("Authentication-Results", results));
    headers.push(h(
        "Received-SPF",
        "Pass (protection.outlook.com: domain of example.org designates 192.0.2.10 as permitted sender) receiver=protection.outlook.com; client-ip=192.0.2.10",
    ));
    headers.push(h("Received", EDGE));
    headers.extend(senders(below));
    headers.extend(stamps("Incoming", "Anonymous"));
    headers
}

/// Mail between colleagues: Exchange's hops inside alone, no verdict, `extra` among the sender's.
fn internal_mail(from: &str, extra: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut headers = inside();
    headers.push(h("From", from));
    headers.extend(extra);
    headers.extend(stamps("Originating", "Internal"));
    headers
}

fn message(from: &str, headers: Vec<(String, String)>) -> Message {
    Message { from: Address::new("", from), uid: 7, headers, fresh_stamps: true, hops_kept: true, ..Message::default() }
}

#[test]
fn exchange_onlines_own_verdict_above_its_edge_hop_is_believed() {
    for account in [microsoft(), microsoft_imap()] {
        let m = message("alerts@example.org", external(OWN_PASS, Vec::new()));
        assert!(vouched(Some(&account), &m));
        assert_eq!(failed_check(Some(&account), &m), None);
        let m = message("alerts@example.org", external(OWN_FAIL, Vec::new()));
        assert!(!vouched(Some(&account), &m));
        assert_eq!(failed_check(Some(&account), &m), Some(Failed::Dmarc));
        // Mail brought in from a file has nothing to go by.
        let m = Message { uid: 0, ..message("alerts@example.org", external(OWN_PASS, Vec::new())) };
        assert!(!vouched(Some(&account), &m));
    }
}

#[test]
fn internal_mail_is_never_vouched_for_by_an_authentication_results() {
    // A colleague: vouched for by Exchange's own stamp, which no outsider can write.
    let colleague = message("bo@lumen.example", internal_mail("Bo <bo@lumen.example>", Vec::new()));
    assert!(vouched(Some(&microsoft()), &colleague));
    // A colleague's own message, or one through a connector, with a verdict it wrote itself.
    let forged = internal_mail("Bank <alerts@example.org>", vec![h("Authentication-Results", FORGED_PASS)]);
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", forged.clone())));
    // Not even with a hop by Exchange's edge written above it.
    let mut edged = vec![h("Authentication-Results", FORGED_PASS), h("Received", EDGE)];
    edged.extend(forged);
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", edged)));
    // And a forged failure is no warning.
    let fail = internal_mail("Bank <alerts@example.org>", vec![h("Authentication-Results", OWN_FAIL)]);
    assert_eq!(failed_check(Some(&microsoft()), &message("alerts@example.org", fail)), None);
}

#[test]
fn a_verdict_below_the_edge_hop_came_with_the_message() {
    // Exchange says it failed; the sender's own header below says it passed.
    let m = message("alerts@example.org", external(OWN_FAIL, vec![h("Authentication-Results", FORGED_PASS)]));
    assert!(!vouched(Some(&microsoft()), &m));
    assert_eq!(failed_check(Some(&microsoft()), &m), Some(Failed::Dmarc));
    // With no verdict of Exchange's above the hop, the one below is not read.
    let mut headers = inside();
    headers.push(h("Received", EDGE));
    headers.extend(senders(vec![h("Authentication-Results", FORGED_PASS)]));
    headers.extend(stamps("Incoming", "Anonymous"));
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", headers)));
    // Nor is a hop the sender wrote below Exchange's own, with a verdict above it.
    let forged_edge = vec![h("Authentication-Results", FORGED_PASS), h("Received", &EDGE.replace("AM3PEPF0000A001", "FAKE01"))];
    let m = message("alerts@example.org", external(OWN_FAIL, forged_edge));
    assert!(!vouched(Some(&microsoft()), &m));
}

#[test]
fn only_exchanges_own_id_and_its_word_that_the_mail_came_in_count() {
    // Another id above the hop.
    for other in ["mx.lumen.example; dmarc=pass header.from=example.org", "mx.microsoft.com.evil.example; dmarc=pass header.from=example.org"] {
        assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", external(other, Vec::new()))), "{other}");
    }
    // No word on where it came from, or the word that it was sent inside, or two words.
    let without = |keep: &dyn Fn(&(String, String)) -> bool| external(OWN_PASS, Vec::new()).into_iter().filter(keep).collect::<Vec<_>>();
    let none = without(&|(name, _)| name != "X-MS-Exchange-Organization-MessageDirectionality");
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", none)));
    for direction in ["Originating", "Incoming, Originating"] {
        let mut headers = without(&|(name, _)| name != "X-MS-Exchange-Organization-MessageDirectionality");
        headers.push(h("X-MS-Exchange-Organization-MessageDirectionality", direction));
        assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", headers)), "{direction}");
    }
    let mut twice = external(OWN_PASS, Vec::new());
    twice.push(h("X-MS-Exchange-Organization-MessageDirectionality", "Originating"));
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", twice)));
    // No edge hop at all.
    let no_edge = without(&|(name, value)| !(name == "Received" && value == EDGE));
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", no_edge)));
    // An edge host named in a comment is no hop by it.
    let commented = external(OWN_PASS, Vec::new())
        .into_iter()
        .map(
            |(name, value)| {
                if value == EDGE { (name, "from x (by A1.mail.protection.outlook.com) by relay.example.net".to_string()) } else { (name, value) }
            },
        )
        .collect();
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", commented)));
}

#[test]
fn headers_in_another_order_are_read_by_where_they_stand() {
    // Exchange's stamps on top instead of at the bottom: the same.
    let mut headers = external(OWN_PASS, Vec::new());
    let stamps: Vec<_> = headers.iter().filter(|(name, _)| name.starts_with("X-MS-")).cloned().collect();
    headers.retain(|(name, _)| !name.starts_with("X-MS-"));
    let mut on_top = stamps;
    on_top.extend(headers.clone());
    assert!(vouched(Some(&microsoft()), &message("alerts@example.org", on_top)));
    // The verdict moved below the edge hop is no longer Exchange's.
    let at = |headers: &[(String, String)], name: &str| headers.iter().position(|(n, _)| n == name).unwrap();
    let mut moved = external(OWN_PASS, Vec::new());
    let verdict = moved.remove(at(&moved, "Authentication-Results"));
    let edge = moved.iter().position(|(_, value)| value == EDGE).unwrap();
    moved.insert(edge + 1, verdict);
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", moved)));
    // The edge hop topmost of all: nothing of Exchange's above it.
    let mut first = external(OWN_PASS, Vec::new());
    let edge = first.remove(first.iter().position(|(_, value)| value == EDGE).unwrap());
    first.insert(0, edge);
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", first)));
}

#[test]
fn a_message_placed_on_a_server_by_mailcraft_forgets_every_verdict_it_carried() {
    let mut m = message("alerts@example.org", external(OWN_PASS, Vec::new()));
    m.headers.push(h("ARC-Authentication-Results", "i=1; mx.microsoft.com 1; dmarc=pass header.from=example.org"));
    m.headers.push(h("authentication-results", FORGED_PASS));
    forget_stamps(&mut m);
    let names: Vec<&str> = m.headers.iter().map(|(name, _)| name.as_str()).collect();
    assert!(names.iter().all(|name| !name.eq_ignore_ascii_case("Authentication-Results")
        && !name.eq_ignore_ascii_case("ARC-Authentication-Results")
        && !name.eq_ignore_ascii_case(AUTH_AS)));
    // The rest stays as it was, in order.
    assert!(names.contains(&"Received-SPF") && names.contains(&"DKIM-Signature") && names.contains(&"Subject"));
    assert!(!vouched(Some(&microsoft()), &m));
}

/// Exchange Online writes no authserv-id for consumer mailboxes (and did not for others before):
/// such a verdict above the edge hop is its own, below the hop or without its word that the mail
/// came in it vouches for nothing.
const NO_ID_PASS: &str = "spf=pass (sender IP is 192.0.2.10) smtp.mailfrom=example.org; dkim=pass (signature was verified) \
                          header.d=example.org;dmarc=pass action=none header.from=example.org;compauth=pass reason=100";
const NO_ID_FAIL: &str = "spf=fail (sender IP is 198.51.100.7) smtp.mailfrom=example.org; dkim=none (message not signed) \
                          header.d=none;dmarc=fail action=oreject header.from=example.org;compauth=fail reason=000";

#[test]
fn a_verdict_without_an_id_above_the_edge_hop_is_exchanges() {
    for account in [microsoft(), microsoft_imap()] {
        let m = message("alerts@example.org", external(NO_ID_PASS, Vec::new()));
        assert!(vouched(Some(&account), &m));
        let m = message("alerts@example.org", external(NO_ID_FAIL, Vec::new()));
        assert!(!vouched(Some(&account), &m));
        assert_eq!(failed_check(Some(&account), &m), Some(Failed::Dmarc));
    }
    // Below the hop it came with the message.
    let mut headers = inside();
    headers.push(h("Received", EDGE));
    headers.extend(senders(vec![h("Authentication-Results", NO_ID_PASS)]));
    headers.extend(stamps("Incoming", "Anonymous"));
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", headers)));
    // Without Exchange's word that it came in, it vouches for nothing.
    let mut headers: Vec<_> =
        external(NO_ID_PASS, Vec::new()).into_iter().filter(|(name, _)| name != "X-MS-Exchange-Organization-MessageDirectionality").collect();
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", headers.clone())));
    headers.push(h("X-MS-Exchange-Organization-MessageDirectionality", "Originating"));
    assert!(!vouched(Some(&microsoft()), &message("alerts@example.org", headers)));
}

/// A failure above the edge hop is a warning even when Exchange's word on which way the mail went
/// is missing (a forged failure can only add one), so that losing that word never takes the
/// warning away.
#[test]
fn a_failure_above_the_edge_hop_counts_without_the_word_that_the_mail_came_in() {
    for verdict in [OWN_FAIL, NO_ID_FAIL] {
        let headers: Vec<_> =
            external(verdict, Vec::new()).into_iter().filter(|(name, _)| name != "X-MS-Exchange-Organization-MessageDirectionality").collect();
        let m = message("alerts@example.org", headers);
        assert!(!vouched(Some(&microsoft()), &m));
        assert_eq!(failed_check(Some(&microsoft()), &m), Some(Failed::Dmarc), "{verdict}");
    }
}

/// Mail from outside relayed to Exchange Online through another service, in the shape such mail
/// is delivered (invented hosts, addresses and ids): Exchange's own verdict above its topmost edge
/// hop, then what the relay carried, with a second edge hop lower down and the earlier verdicts
/// under other names. `results` is the topmost verdict.
fn relayed(results: &str, domain: &str) -> Vec<(String, String)> {
    let mut headers = inside();
    headers.extend([
        h("Authentication-Results", results),
        h("Received-SPF", &format!("Pass (protection.outlook.com: domain of {domain} designates 192.0.2.20 as permitted sender)")),
        h(
            "Received",
            "from AM0PR02CU001.outbound.protection.outlook.com (192.0.2.20) by LO1PEPF0000A0FD.mail.protection.outlook.com (10.167.16.2) \
             with Microsoft SMTP Server; Tue, 3 Nov 2026 10:00:01 +0000",
        ),
        h("ARC-Seal", "i=1; a=rsa-sha256; s=arcselector; d=microsoft.com; cv=none; b=AAAA"),
        h("ARC-Message-Signature", "i=1; a=rsa-sha256; c=relaxed/relaxed; d=microsoft.com; s=arcselector; b=BBBB"),
        h(
            "ARC-Authentication-Results",
            &format!("i=1; mx.microsoft.com 1; spf=fail smtp.mailfrom={domain}; dmarc=fail action=oreject header.from={domain}"),
        ),
        h("DKIM-Signature", &format!("v=1; a=rsa-sha256; d={domain}; s=s1; b=CCCC")),
        h("Received", "from relay.example.net (198.51.100.9) by AM0PR02CU001.outbound.protection.outlook.com with Microsoft SMTP Server"),
        h(
            "X-MS-Exchange-Authentication-Results",
            &format!(
                "mx.microsoft.com 1; spf=fail (sender IP is 198.51.100.9) smtp.mailfrom={domain}; dmarc=fail action=oreject header.from={domain}"
            ),
        ),
        h("Received-SPF", &format!("Fail (protection.outlook.com: domain of {domain} does not designate 198.51.100.9 as permitted sender)")),
        h(
            "Received",
            "from relay.example.net (198.51.100.9) by LO1PEPF0000A0CC.mail.protection.outlook.com (10.167.16.3) with Microsoft SMTP Server",
        ),
        h("From", &format!("Lin Zhao <lin@{domain}>")),
        h(
            "Authentication-Results-Original",
            &format!("mx.microsoft.com 1; dkim=none (message not signed) header.d=none; dmarc=none action=none header.from={domain}"),
        ),
        h("Subject", "Quarterly figures"),
    ]);
    headers.extend(stamps("Incoming", "Anonymous"));
    headers
}

/// Checked against the shapes of real headers (AU3-V5): the verdict above the topmost edge hop is
/// read, with or without an id; the lower hop, the failures under other names and the earlier
/// ARC verdict are not.
#[test]
fn relayed_mail_is_judged_by_the_verdict_above_the_topmost_edge_hop() {
    let pass = "mx.microsoft.com 1; spf=pass (sender IP is 192.0.2.20) smtp.mailfrom=example.org; dkim=pass (signature was verified) \
                header.d=example.org;dmarc=pass action=none header.from=example.org;compauth=pass reason=100";
    let m = message("lin@example.org", relayed(pass, "example.org"));
    assert!(vouched(Some(&microsoft()), &m));
    assert_eq!(failed_check(Some(&microsoft()), &m), None);
    // From a consumer mailbox: no id.
    let no_id = "spf=pass (sender IP is 192.0.2.20) smtp.mailfrom=example.com; dkim=pass (signature was verified) \
                 header.d=example.com;dmarc=pass action=none header.from=example.com;compauth=pass reason=100";
    let m = message("lin@example.com", relayed(no_id, "example.com"));
    assert!(vouched(Some(&microsoft()), &m));
    assert_eq!(failed_check(Some(&microsoft()), &m), None);
    // Without the topmost verdict, nothing below it is read in its place: not the failures under
    // other names, nor a verdict below the lower hop.
    let mut headers = relayed(pass, "example.org");
    headers.retain(|(name, _)| name != "Authentication-Results");
    let m = message("lin@example.org", headers.clone());
    assert!(!vouched(Some(&microsoft()), &m));
    assert_eq!(failed_check(Some(&microsoft()), &m), None);
    let at = headers.iter().position(|(_, value)| value.contains("LO1PEPF0000A0CC")).unwrap();
    headers.insert(at, h("Authentication-Results", pass));
    assert!(!vouched(Some(&microsoft()), &message("lin@example.org", headers)));
}

/// #1311: IONOS's servers sign their results `kundenserver.de`, under none of its IMAP hosts'
/// domains: a DMARC pass of theirs vouches for the sender, and the same words from any other
/// server don't.
#[test]
fn ionos_results_signed_kundenserver_vouch_for_the_sender() {
    let ionos = Account {
        kind: AccountKind::Imap,
        email: "luke@ionos-customer.example".into(),
        incoming: Some(Server { host: "imap.ionos.co.uk".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    };
    let message = |results: &str| Message {
        uid: 7,
        from: Address { name: String::new(), email: "news@example.org".into() },
        headers: vec![h("Authentication-Results", results)],
        ..Message::default()
    };
    let pass = message("kundenserver.de; dkim=pass header.i=@example.org; spf=pass smtp.mailfrom=example.org; dmarc=pass header.from=example.org");
    assert!(vouched(Some(&ionos), &pass));
    assert!(!vouched(Some(&ionos), &message("kundenserver.de; dmarc=fail header.from=example.org")));
    assert!(!vouched(Some(&ionos), &message("mail.elsewhere.example; dmarc=pass header.from=example.org")));
    // Another provider's account doesn't take IONOS's word.
    let other = Account { incoming: Some(Server { host: "imap.mail.example".into(), port: 993, security: Security::Tls }), ..ionos.clone() };
    assert!(!vouched(Some(&other), &pass));
}

/// #1568: mail from outside that came through a filtering gateway before Exchange Online, in the
/// shape such mail is delivered (invented hosts, addresses and ids). Exchange checked the
/// gateway's address and a body the gateway had changed, so SPF, DKIM and DMARC failed, and it
/// says with `compauth=none reason=905` that it didn't enforce them for that reason. `results`
/// is Exchange's verdict above its edge hop; below it, the gateway's own, which came with the
/// message as far as anybody can tell.
fn through_a_gateway(results: &str) -> Vec<(String, String)> {
    let mut headers = inside();
    headers.extend([
        h("Authentication-Results", results),
        h("Received-SPF", "Fail (protection.outlook.com: domain of example.org does not designate 198.51.100.30 as permitted sender)"),
        h(
            "Received",
            "from mx1.gateway.example.net (198.51.100.30) by AM3PEPF0000A001.mail.protection.outlook.com (10.167.16.1) with Microsoft SMTP Server; \
             Tue, 3 Nov 2026 10:00:01 +0000",
        ),
        h("ARC-Seal", "i=1; a=rsa-sha256; d=gateway.example.net; s=arc; cv=none; b=DDDD"),
        h(
            "ARC-Authentication-Results",
            "i=1; mx1.gateway.example.net; spf=pass smtp.mailfrom=example.org; dkim=pass header.d=example.org; dmarc=pass header.from=example.org",
        ),
        h(
            "Authentication-Results",
            "mx1.gateway.example.net; spf=pass smtp.mailfrom=example.org; dkim=pass header.d=example.org; dmarc=pass header.from=example.org",
        ),
        h("Received", "from mail.example.org (192.0.2.10) by mx1.gateway.example.net; Tue, 3 Nov 2026 10:00:00 +0000"),
    ]);
    headers.extend(senders(Vec::new()));
    headers.extend(stamps("Incoming", "Anonymous"));
    headers
}

const ROUTED: &str = "mx.microsoft.com 1; spf=fail (sender IP is 198.51.100.30) smtp.mailfrom=example.org; dkim=fail (body hash did not verify) \
                      header.d=example.org;dmarc=fail action=none header.from=example.org;compauth=none reason=905";

#[test]
fn a_failure_exchange_says_came_of_the_route_is_no_warning() {
    for account in [microsoft(), microsoft_imap()] {
        let m = message("alerts@example.org", through_a_gateway(ROUTED));
        assert_eq!(failed_check(Some(&account), &m), None);
        // Nor is it vouched for: the gateway's pass below the edge hop is anybody's to write.
        assert!(!vouched(Some(&account), &m));
        // Without an authserv-id, as Exchange writes it for consumer mailboxes, the same.
        let no_id = ROUTED.trim_start_matches("mx.microsoft.com 1; ");
        assert_eq!(failed_check(Some(&account), &message("alerts@example.org", through_a_gateway(no_id))), None);
        // An SPF failure with no DMARC verdict, for the same reason.
        let spf = "mx.microsoft.com 1; spf=fail (sender IP is 198.51.100.30) smtp.mailfrom=example.org; compauth=none reason=905";
        assert_eq!(failed_check(Some(&account), &message("alerts@example.org", through_a_gateway(spf))), None);
    }
}

#[test]
fn only_the_complex_routing_reason_of_exchange_itself_takes_a_failure_away() {
    let account = microsoft();
    // Exchange let it by for another reason (an allow list, a rule) or didn't check: the failure stands.
    for reason in ["451", "301", "000", "9050", ""] {
        let verdict = ROUTED.replace("reason=905", &format!("reason={reason}"));
        assert_eq!(failed_check(Some(&account), &message("alerts@example.org", through_a_gateway(&verdict))), Some(Failed::Dmarc), "{reason}");
    }
    // A failed composite verdict, or the code in a comment only, is no reason either.
    for verdict in [ROUTED.replace("compauth=none", "compauth=fail"), ROUTED.replace("reason=905", "(reason=905)")] {
        assert_eq!(failed_check(Some(&account), &message("alerts@example.org", through_a_gateway(&verdict))), Some(Failed::Dmarc), "{verdict}");
    }
    // The code below the edge hop, where the sender or the gateway may have written it, is not read.
    let mut headers = external(OWN_FAIL, vec![h("Authentication-Results", ROUTED)]);
    assert_eq!(failed_check(Some(&account), &message("alerts@example.org", headers.clone())), Some(Failed::Dmarc));
    // Nor is a second clause of Exchange's own that gives it for another domain's sender.
    headers = through_a_gateway(&ROUTED.replace("compauth=none reason=905", "compauth=none reason=905 header.from=other.example"));
    assert_eq!(failed_check(Some(&account), &message("alerts@example.org", headers)), Some(Failed::Dmarc));
}

/// The same verdict for a sender at the account's own domain. Exchange gives `reason=905` from how
/// the tenant's mail is routed, so it says it too of a message sent straight to Microsoft 365 past
/// the gateway, where anybody can write a colleague's address on it.
fn spoof_of(from: &str, domain: &str, results: &str) -> Message {
    message(from, through_a_gateway(&results.replace("example.org", domain)))
}

#[test]
fn a_spoof_of_the_owners_own_domain_keeps_its_warning_past_the_route() {
    let spf = "mx.microsoft.com 1; spf=fail (sender IP is 203.0.113.9) smtp.mailfrom=example.org; compauth=none reason=905";
    for account in [microsoft(), microsoft_imap()] {
        assert_eq!(failed_check(Some(&account), &spoof_of("ceo@lumen.example", "lumen.example", ROUTED)), Some(Failed::Dmarc));
        assert_eq!(failed_check(Some(&account), &spoof_of("ceo@lumen.example", "lumen.example", spf)), Some(Failed::Spf));
        // Written in other capitals, with a dot at the end, or at a name under the account's own.
        assert_eq!(failed_check(Some(&account), &spoof_of("CEO@Lumen.EXAMPLE.", "LUMEN.example", ROUTED)), Some(Failed::Dmarc));
        assert_eq!(failed_check(Some(&account), &spoof_of("it@hr.lumen.example", "hr.lumen.example", ROUTED)), Some(Failed::Dmarc));
        // A domain that only starts or ends like the account's is somebody else's: no warning.
        for outside in ["lumen.example.org", "notlumen.example"] {
            assert_eq!(failed_check(Some(&account), &spoof_of(&format!("ceo@{outside}"), outside, ROUTED)), None, "{outside}");
        }
    }
    // The account's address at a name under the organisation's, the sender at the organisation's.
    let uk = Account { email: "ada@uk.lumen.example".into(), ..microsoft() };
    assert_eq!(failed_check(Some(&uk), &spoof_of("ceo@lumen.example", "lumen.example", ROUTED)), Some(Failed::Dmarc));
    // Every other domain of the organisation: added by the owner, another account's, an alias's, or
    // one the server says the mailbox takes mail at. Mail from one isn't tagged External, so a
    // forgery would show no mark at all (#3005 review).
    let forged = Message { account: 1, ..spoof_of("ceo@corvid.example", "corvid.example", ROUTED) };
    let of = |accounts: Vec<Account>, added: &[&str]| {
        let mut mailbox = Mailbox::default();
        (mailbox.accounts, mailbox.organisation_domains) = (accounts, added.iter().map(|d| d.to_string()).collect());
        mailbox
    };
    let own = Account { id: 1, ..microsoft() };
    let base = of(vec![own.clone()], &[]);
    assert_eq!(failed_check(base.receiver(1), &forged), None, "somebody else's domain");
    let other = Account { id: 2, email: "ada@corvid.example".into(), ..microsoft() };
    let server = Account { id: 1, server_addresses: Some(vec!["ada@corvid.example".into()]), ..microsoft() };
    for mailbox in [of(vec![own.clone()], &["corvid.example"]), of(vec![own.clone(), other], &[]), of(vec![server], &[])] {
        assert_eq!(failed_check(mailbox.receiver(1), &forged), Some(Failed::Dmarc));
        assert!(!vouched(mailbox.receiver(1), &forged));
        assert_eq!(summary(mailbox.receiver(1), &forged).unwrap().dmarc.as_deref(), Some("fail"));
        let facts =
            FactsBuilder::default().accounts(&mailbox.accounts).organisation_domains(mailbox.organisation_domains.iter().map(String::as_str)).build();
        let warnings = sender_warnings::check(&forged, mailbox.receiver(1), None, &facts, None::<Vec<(&str, &str)>>);
        assert_eq!(warnings, [Warning::FailedCheck(Failed::Dmarc)]);
        // At a name under it too, and nobody else's domain for that.
        let under = Message { account: 1, ..spoof_of("it@hr.corvid.example", "hr.corvid.example", ROUTED) };
        assert_eq!(failed_check(mailbox.receiver(1), &under), Some(Failed::Dmarc));
        let stranger = Message { account: 1, ..spoof_of("ceo@notcorvid.example", "notcorvid.example", ROUTED) };
        assert_eq!(failed_check(mailbox.receiver(1), &stranger), None);
    }
    // A public mail provider's domain is nobody's organisation, though the owner has an address there.
    let gmail = Account { id: 2, email: "ada@gmail.com".into(), ..microsoft() };
    let both = of(vec![own, gmail], &[]);
    assert_eq!(failed_check(both.receiver(1), &spoof_of("bob@gmail.com", "gmail.com", ROUTED)), None);
    // A domain written in other letters is the same domain however either address writes it.
    let idn = Account { email: "ada@xn--lmen-0ra.example".into(), ..microsoft() };
    assert_eq!(failed_check(Some(&idn), &spoof_of("ceo@l\u{fc}men.example", "xn--lmen-0ra.example", ROUTED)), Some(Failed::Dmarc));
    let idn = Account { email: "ada@l\u{fc}men.example".into(), ..microsoft() };
    assert_eq!(failed_check(Some(&idn), &spoof_of("ceo@xn--lmen-0ra.example", "xn--lmen-0ra.example", ROUTED)), Some(Failed::Dmarc));
}

#[test]
fn mail_exchange_calls_internal_is_not_vouched_for_past_a_failure_it_did_not_enforce() {
    // A connector may make Exchange call mail of the owner's own domain internal; with the
    // failure standing, it is not vouched for, as before #1568.
    let mut m = spoof_of("bo@lumen.example", "lumen.example", ROUTED);
    for (name, value) in &mut m.headers {
        if name == AUTH_AS {
            *value = "Internal".into();
        }
    }
    assert_eq!(failed_check(Some(&microsoft()), &m), Some(Failed::Dmarc));
    assert!(!vouched(Some(&microsoft()), &m));
}

// A server not on Exchange Online believes its own `Authentication-Results` only where nobody but
// it can have written it: a provider's that always writes one on top of whatever came with the
// message, or one that lies above the hop at which the account's server took the mail in. A
// sender can write any header below that hop, its server's id and `dmarc=pass` among it (RFC
// 8601, 7.1); a server that writes no verdict of its own leaves that one on top.

/// Ada's account at a server of her own; its authserv-id is a name under `example.org`.
fn own_server() -> Account {
    Account {
        kind: AccountKind::Imap,
        email: "ada@example.org".into(),
        incoming: Some(Server { host: "imap.example.org".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    }
}

const SELF_PASS: &str = "mx.example.org; spf=pass smtp.mailfrom=bank.example; dkim=pass header.d=bank.example header.s=s1 header.b=AbCd; \
                         dmarc=pass header.from=bank.example";
const SELF_FAIL: &str = "mx.example.org; spf=fail smtp.mailfrom=bank.example; dkim=none; dmarc=fail header.from=bank.example";
/// The hop at which the account's server took the mail in from the internet.
const INTAKE: &str = "from mail.bank.example (mail.bank.example [198.51.100.7]) (using TLSv1.3 with cipher TLS_AES_256_GCM_SHA384 (256/256 bits)) \
                      by mx.example.org (Postfix) with ESMTPS id 4Ab1Cd for <ada@example.org>; Tue, 3 Nov 2026 10:00:01 +0000";
/// The hop at which it handed the mail on to the mailbox store.
const DELIVERY: &str = "from mx.example.org ([192.0.2.25]) by imap.example.org with LMTP id QmFzZTY0 (envelope-from <alerts@bank.example>) \
                        for <ada@example.org>; Tue, 3 Nov 2026 10:00:02 +0000";

/// What the sender wrote below the intake hop, `extra` on top of it.
fn sent(extra: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out = extra;
    out.push(h("Received", "from laptop.bank.example ([203.0.113.4]) by mail.bank.example with ESMTPSA id 77; Tue, 3 Nov 2026 10:00:00 +0000"));
    out.extend(senders(Vec::new()));
    out
}

fn bank(headers: Vec<(String, String)>) -> Message {
    message("alerts@bank.example", headers)
}

/// Whether anything the account's server is taken to have said of `m` vouches for or tells of it.
fn trusted(account: &Account, m: &Message) -> bool {
    vouched(Some(account), m) || !dkim_passed(Some(account), m).is_empty() || summary(Some(account), m).is_some()
}

#[test]
fn a_verdict_a_server_without_one_of_its_own_left_on_top_is_not_believed() {
    // The server wrote none; the sender wrote one with its id below the intake hop.
    let forged = [h("Authentication-Results", SELF_PASS)];
    let mut headers = vec![h("Received", INTAKE)];
    headers.extend(sent(forged.to_vec()));
    assert!(!trusted(&own_server(), &bank(headers.clone())));
    // With the delivery hop on top as well.
    headers.insert(0, h("Received", DELIVERY));
    assert!(!trusted(&own_server(), &bank(headers)));
    // With nothing at all below the forged one.
    assert!(!trusted(&own_server(), &bank(vec![h("Received", INTAKE), h("Authentication-Results", SELF_PASS)])));
    // With a hop of its own below it, made to look like the server's.
    let mut faked = vec![h("Received", INTAKE), h("Authentication-Results", SELF_PASS), h("Received", INTAKE)];
    faked.extend(sent(Vec::new()));
    assert!(!trusted(&own_server(), &bank(faked)));
    // A message no server took in (another program put it there) has no hop to go by.
    assert!(!trusted(&own_server(), &bank(vec![h("Authentication-Results", SELF_PASS)])));
}

#[test]
fn a_verdict_forged_below_the_servers_own_takes_nothing_away_from_its_word() {
    // The server says it failed; the sender's own below says it passed.
    let mut headers = vec![h("Authentication-Results", SELF_FAIL), h("Received", INTAKE)];
    headers.extend(sent(vec![h("Authentication-Results", SELF_PASS)]));
    let m = bank(headers);
    assert!(!vouched(Some(&own_server()), &m));
    assert_eq!(failed_check(Some(&own_server()), &m), Some(Failed::Dmarc));
    assert!(dkim_passed(Some(&own_server()), &m).is_empty());
    assert_eq!(summary(Some(&own_server()), &m).and_then(|s| s.dmarc), Some("fail".into()));
}

#[test]
fn the_servers_own_verdict_above_its_intake_hop_is_believed() {
    // As a filter at the intake writes it, above the server's hop.
    let mut headers = vec![h("Authentication-Results", SELF_PASS), h("Received", INTAKE)];
    headers.extend(sent(Vec::new()));
    let m = bank(headers.clone());
    assert!(vouched(Some(&own_server()), &m));
    assert_eq!(dkim_passed(Some(&own_server()), &m), vec![("bank.example".to_string(), Some("AbCd".to_string()))]);
    assert_eq!(summary(Some(&own_server()), &m).and_then(|s| s.dmarc), Some("pass".into()));
    // With the hops to the mailbox store above it, however many.
    headers.insert(0, h("Received", DELIVERY));
    headers.insert(0, h("Received", &DELIVERY.replace("LMTP", "LMTPS").replace(" ([192.0.2.25])", "")));
    // One over TLS, which says so before `by`.
    let tls = DELIVERY.replace("]) by", "]) (using TLSv1.3 with cipher TLS_AES_256_GCM_SHA384 (256/256 bits)) by").replace("LMTP", "LMTPS");
    headers.insert(0, h("Received", &tls));
    assert!(vouched(Some(&own_server()), &bank(headers.clone())));
    // A forged pass below it changes nothing; the server's failure stays a failure.
    headers.extend(sent(vec![h("Authentication-Results", SELF_FAIL)]));
    assert!(vouched(Some(&own_server()), &bank(headers)));
    let mut failed = vec![h("Received", DELIVERY), h("Authentication-Results", SELF_FAIL), h("Received", INTAKE)];
    failed.extend(sent(vec![h("Authentication-Results", SELF_PASS)]));
    assert!(!vouched(Some(&own_server()), &bank(failed.clone())));
    assert_eq!(failed_check(Some(&own_server()), &bank(failed)), Some(Failed::Dmarc));
}

#[test]
fn only_a_plain_hop_to_the_mailbox_store_is_looked_past() {
    // Hops that say LMTP where the sender writes (its HELO, its envelope address), or that are
    // not in the plain shape, are taken for the intake hop: what is below them isn't believed.
    for hop in [
        "from a)by)imap.example.org)with)LMTP( (mail.bank.example [198.51.100.7]) by mx.example.org (Postfix) with ESMTPS id 1 for <ada+)@example.org>; Tue, 3 Nov 2026 10:00:01 +0000",
        "from a by imap.example.org with LMTP by mx.example.org with ESMTP; Tue, 3 Nov 2026 10:00:01 +0000",
        "from [198.51.100.7] (helo=a) by mx.example.org with esmtps (TLS1.3) (envelope-from <\"x) with LMTP (\"@bank.example>) id 1; Tue, 3 Nov 2026",
        "from mail.bank.example (mail.bank.example [198.51.100.7]) by mx.example.org with LMTP id 1; Tue, 3 Nov 2026 10:00:01 +0000",
        "from x@mail.bank.example by mx.example.org with LMTP id 1; Tue, 3 Nov 2026 10:00:01 +0000",
        "from mx.example.org ([unix socket]) by imap.example.org with LMTPA; Tue, 3 Nov 2026 10:00:02 +0000",
        "by imap.example.org with LMTP id 1; Tue, 3 Nov 2026 10:00:02 +0000",
        // A hop over TLS from outside says so as a store does, but `with ESMTPS`.
        "from mail.bank.example ([198.51.100.7]) (using TLSv1.3 with cipher TLS_AES_256_GCM_SHA384 (256/256 bits)) by mx.example.org with ESMTPS id 1",
        // A comment left open, or a second `with` past it.
        "from mx.example.org ([192.0.2.25]) (using TLSv1.3 with cipher X (256/256 bits) by imap.example.org with LMTPS id 1",
        "from mx.example.org (using TLSv1.3) by imap.example.org with LMTPS id 1 with ESMTP",
    ] {
        let mut headers = vec![h("Received", hop), h("Authentication-Results", SELF_PASS)];
        headers.extend(sent(Vec::new()));
        assert!(!trusted(&own_server(), &bank(headers)), "{hop}");
    }
    // One too long to read whole isn't looked past either.
    let long = format!("{DELIVERY} {}", "x ".repeat(3_000));
    let mut headers = vec![h("Received", &long), h("Authentication-Results", SELF_PASS), h("Received", INTAKE)];
    headers.extend(sent(Vec::new()));
    assert!(!trusted(&own_server(), &bank(headers)));
}

#[test]
fn a_failure_is_read_wherever_the_servers_id_stands_on_top() {
    // A failure can only add a warning, so it is read below the intake hop too, as before: some
    // filters write theirs there.
    let mut headers = vec![h("Received", DELIVERY), h("Received", INTAKE), h("Authentication-Results", SELF_FAIL)];
    headers.extend(sent(Vec::new()));
    let m = bank(headers);
    assert_eq!(failed_check(Some(&own_server()), &m), Some(Failed::Dmarc));
    assert!(!trusted(&own_server(), &m));
}

/// Gmail writes its verdict below the hop at which it took the mail in, and on every message it
/// takes in, so its own is the topmost with its id wherever it stands.
#[test]
fn gmails_own_verdict_below_its_hop_is_believed() {
    let gmail = Account {
        kind: AccountKind::Imap,
        email: "ada@gmail.example".into(),
        incoming: Some(Server { host: "imap.gmail.com".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    };
    let mut headers = vec![
        h("Received", "by 2002:a05:6a10:1234:b0:5c1:1234:5678 with SMTP id abc; Tue, 3 Nov 2026 02:00:02 -0800 (PST)"),
        h("ARC-Authentication-Results", "i=1; mx.google.com; dmarc=pass header.from=bank.example"),
        h(
            "Received",
            "from mail.bank.example (mail.bank.example. [198.51.100.7]) by mx.google.com with ESMTPS id x1; Tue, 3 Nov 2026 02:00:01 -0800 (PST)",
        ),
        h("Received-SPF", "pass (google.com: domain of alerts@bank.example designates 198.51.100.7 as permitted sender)"),
        h(
            "Authentication-Results",
            "mx.google.com; dkim=pass header.i=@bank.example; spf=pass smtp.mailfrom=bank.example; dmarc=pass header.from=bank.example",
        ),
    ];
    headers.extend(sent(Vec::new()));
    assert!(vouched(Some(&gmail), &bank(headers)));
}

#[test]
fn the_hops_a_verdict_is_read_by_stay_on_the_message() {
    // As a message is kept: what nothing reads by name goes to its block, but the topmost hops,
    // down to the one at which the server took the mail in, stay, and the server's verdict is
    // read by them as it was by every line.
    let mut all = vec![h("Received", DELIVERY), h("Authentication-Results", SELF_PASS), h("X-Spam-Score", "0.1"), h("Received", INTAKE)];
    all.extend(sent(vec![h("Received", DELIVERY)]));
    let (kept, block) = crate::headers::split(all.clone());
    let hops: Vec<&str> = kept.iter().filter(|(name, _)| name == "Received").map(|(_, value)| value.as_str()).collect();
    assert_eq!(hops, [DELIVERY, INTAKE]);
    assert_eq!(block.lines().iter().filter(|line| line.name == "Received").count(), 2);
    let m = Message { headers: kept, header_block: block, ..bank(Vec::new()) };
    assert!(vouched(Some(&own_server()), &m));
    assert_eq!(crate::headers::merge(&m.headers, &m.header_block.lines()), all);
    // The sender's verdict below the server's hop stays below it.
    let mut forged = vec![h("Received", DELIVERY), h("Received", INTAKE)];
    forged.extend(sent(vec![h("Authentication-Results", SELF_PASS)]));
    let (kept, block) = crate::headers::split(forged);
    assert!(!vouched(Some(&own_server()), &Message { headers: kept, header_block: block, ..bank(Vec::new()) }));
}

#[test]
fn older_mail_kept_with_only_a_hop_at_exchange_onlines_edge_does_not_vouch() {
    // An earlier version put every `Received` but one at Exchange Online's edge in the block. Mail
    // it kept for an account at a server of its own, whose server wrote no verdict, has the
    // sender's verdict with that server's id on top, and a hop the sender wrote "at the edge"
    // below it: the server's own intake hop is in the block, and nothing splits it again.
    let fake_edge = EDGE.replace("mail.example.org", "mail.bank.example");
    let all = [
        h("Received", DELIVERY),
        h("Received", INTAKE),
        h("Authentication-Results", SELF_PASS),
        h("Received", &fake_edge),
        h("DKIM-Signature", "v=1; a=rsa-sha256; d=bank.example; s=s1; b=AbCd"),
        h("From", "Bank <alerts@bank.example>"),
        h("Subject", "Your statement"),
    ];
    let (working, block): (Vec<_>, Vec<_>) = all.into_iter().enumerate().partition(|(at, _)| ![0, 1].contains(at));
    let block: Vec<crate::headers::HeaderLine> =
        block.into_iter().map(|(at, (name, value))| crate::headers::HeaderLine { at, name, value }).collect();
    let m = Message {
        headers: working.into_iter().map(|(_, line)| line).collect(),
        header_block: crate::headers::HeaderBlock::of(&block),
        ..bank(Vec::new())
    };
    assert!(!trusted(&own_server(), &m));
    // Nor does new mail with such a hop as the topmost below the verdict.
    let mut headers = vec![h("Received", DELIVERY), h("Authentication-Results", SELF_PASS), h("Received", &fake_edge)];
    headers.extend(sent(Vec::new()));
    assert!(!trusted(&own_server(), &bank(headers)));
    // A server of its own behind Exchange Online's edge keeps its hop above the edge's.
    let mut headers = vec![h("Authentication-Results", SELF_PASS), h("Received", INTAKE), h("Received", &fake_edge)];
    headers.extend(sent(Vec::new()));
    assert!(vouched(Some(&own_server()), &bank(headers)));
}

#[test]
fn a_comment_that_swallows_the_servers_own_by_is_not_looked_past() {
    // A HELO that opens a comment the server's `(using …` skip would read to the envelope
    // address, where the sender wrote a `by … with LMTP` of its own.
    for hop in [
        "from a.example (using ( (unknown [192.0.2.1]) by mx.example.org (Postfix) with ESMTP id 1 \
         for <\"ada+)) by h.example with LMTP x\"@example.org>; Tue, 3 Nov 2026 10:00:01 +0000",
        "from a.example ([192.0.2.1]) (using ( by mx.example.org (Postfix) with ESMTPS id 1 \
         for <\"ada+)) by h.example with LMTPS x\"@example.org>; Tue, 3 Nov 2026 10:00:01 +0000",
        "from a.example (using (( by mx.example.org with ESMTP id 1 for <\"x)))) by h.example with LMTPA\"@example.org>",
        // A comment holding the server's `by` and closing before a `by` of the sender's.
        "from a.example (using by mx.example.org with ESMTP id 1 for <x@example.org>) by h.example with LMTP id 2",
        // Quotes or an address inside it: no TLS comment holds one.
        "from a.example (using \"x\") by imap.example.org with LMTP id 1",
        "from a.example (using <x@example.org>) by imap.example.org with LMTP id 1",
    ] {
        let mut headers = vec![h("Received", hop), h("Authentication-Results", SELF_PASS)];
        headers.extend(sent(Vec::new()));
        assert!(!trusted(&own_server(), &bank(headers)), "{hop}");
    }
}

#[test]
fn a_verdict_below_too_many_hops_to_the_store_is_not_read() {
    // Each hop is read whole, and `vouched` may be asked often: past a few, nothing more is read.
    let with = |n: usize| {
        let mut headers = vec![h("Received", DELIVERY); n];
        headers.extend([h("Authentication-Results", SELF_PASS), h("Received", INTAKE)]);
        headers.extend(sent(Vec::new()));
        bank(headers)
    };
    assert!(vouched(Some(&own_server()), &with(8)));
    assert!(!trusted(&own_server(), &with(9)));
    assert!(!trusted(&own_server(), &with(1_000)));
}

/// `all` as a version before this one left it: the lines at `block` in the block with every
/// one that may not stay on a message, the rest on the message, and no word that this version
/// split it.
fn split_before(all: Vec<(String, String)>, block: &[usize]) -> Message {
    let (block, working): (Vec<_>, Vec<_>) =
        all.into_iter().enumerate().partition(|(at, (name, value))| block.contains(at) || !crate::headers::may_stay(name, value));
    let block: Vec<crate::headers::HeaderLine> =
        block.into_iter().map(|(at, (name, value))| crate::headers::HeaderLine { at, name, value }).collect();
    Message {
        headers: working.into_iter().map(|(_, line)| line).collect(),
        header_block: crate::headers::HeaderBlock::of(&block),
        hops_kept: false,
        ..bank(Vec::new())
    }
}

#[test]
fn older_mail_that_kept_a_hop_too_long_for_its_block_does_not_vouch() {
    // A hop of the sender's below its forged verdict, under mime's 64 KiB but over the old 256 KiB
    // block in JSON (`\u0001` is six bytes): a version before left it on the message and put the
    // server's own intake hop in the block. Every line left passes `may_stay`, so nothing splits
    // it again, and the long hop is no hop to the store.
    let long = format!("from x.bank.example by y.bank.example with ESMTP id 1 {}; Tue, 3 Nov 2026 09:59:59 +0000", "\u{1}".repeat(44_000));
    let mut all = vec![h("Received", DELIVERY), h("Received", INTAKE), h("Authentication-Results", SELF_PASS), h("Received", &long)];
    all.extend(sent(Vec::new()));
    let m = split_before(all.clone(), &[0, 1]);
    assert!(m.headers.iter().all(|(name, value)| crate::headers::may_stay(name, value)));
    assert!(!trusted(&own_server(), &m));
    // Read in again as a mailbox file is, it stays so.
    let read = crate::Messages::read([(m.id, std::sync::Arc::new(m.clone()))].into_iter().collect());
    assert!(read.values().all(|m| !trusted(&own_server(), m)));
    // And with its block lost (damaged, or named by a name that isn't one) and a line on it that
    // may not stay, split again from what is left: the server's hop is gone, and it is not marked.
    let mut lost = Message { header_block: crate::headers::HeaderBlock::default(), ..m };
    lost.headers.push(h("X-Spam-Report", "long"));
    let mut read = crate::Messages::read([(lost.id, std::sync::Arc::new(lost))].into_iter().collect());
    assert!(read.values().all(|m| !m.hops_kept && !trusted(&own_server(), m)));
    // Nor after edits that split it again with the block that split made, or take a line away.
    for m in read.values_mut() {
        let m = std::sync::Arc::make_mut(m);
        for extra in ["X-One", "X-Two"] {
            m.headers.push(h(extra, "1"));
            m.split_headers();
        }
        m.remove_header("X-One");
        assert!(!m.hops_kept && !trusted(&own_server(), m));
    }
    // Mail this version split keeps its mark through the same.
    let mut fresh = bank(vec![h("Authentication-Results", SELF_PASS), h("Received", INTAKE)]);
    fresh.headers.push(h("X-One", "1"));
    fresh.split_headers();
    fresh.remove_header("X-One");
    assert!(fresh.hops_kept && vouched(Some(&own_server()), &fresh));
    // Split by this version (as it is read) the intake hop stays on top, below the forged verdict.
    let (headers, header_block) = crate::headers::split(all);
    let m = Message { headers, header_block, ..bank(Vec::new()) };
    assert!(m.headers.iter().any(|(name, value)| name == "Received" && value == INTAKE));
    assert!(!trusted(&own_server(), &m));
}

#[test]
fn only_mail_split_by_this_version_is_believed_by_its_hops() {
    // The server's own verdict above its intake hop: believed only once this version split it.
    let mut all = vec![h("Received", DELIVERY), h("Authentication-Results", SELF_PASS), h("Received", INTAKE)];
    all.extend(sent(Vec::new()));
    assert!(vouched(Some(&own_server()), &bank(all.clone())));
    let older = split_before(all.clone(), &[]);
    assert!(!trusted(&own_server(), &older));
    let older = split_before(all.clone(), &[0]);
    assert!(!trusted(&own_server(), &older));
    // Split again as it is read (a line on it that may not stay), with its block or with every
    // line on the message, it stays unmarked: a block lost with the server's hop in it can't be
    // told from that, and nor can a block a split made of what was left.
    let mut older = split_before(all.clone(), &[0]);
    older.headers.push(h("X-Spam-Report", "long"));
    let read = crate::Messages::read([(older.id, std::sync::Arc::new(older))].into_iter().collect());
    assert!(read.values().all(|m| !m.hops_kept && !trusted(&own_server(), m)));
    let mut joined = all;
    joined.push(h("X-Spam-Report", "long"));
    let m = Message { headers: joined, hops_kept: false, ..bank(Vec::new()) };
    let read = crate::Messages::read([(m.id, std::sync::Arc::new(m))].into_iter().collect());
    assert!(read.values().all(|m| !m.hops_kept && !trusted(&own_server(), m)));
}

#[test]
fn a_message_saved_before_reads_as_not_split_by_this_version() {
    let old: Message = serde_json::from_str(r#"{"id":3,"subject":"Old","headers":[["Received","x"]]}"#).unwrap();
    assert_eq!(old.subject, "Old");
    assert!(!old.hops_kept);
    let new = Message { hops_kept: true, ..Message::default() };
    let back: Message = serde_json::from_str(&serde_json::to_string(&new).unwrap()).unwrap();
    assert!(back.hops_kept);
    // Not written when false: a file for a version before stays as it was.
    assert!(!serde_json::to_string(&Message::default()).unwrap().contains("hopsKept"));
}

/// iCloud Mail writes one `Authentication-Results` header per check, each under an id of its own
/// (`bimi.icloud.com`, `arc.icloud.com`, `dmarc.icloud.com`, …): the DMARC verdict stands in a
/// header below the topmost, and the block together vouches for the sender — as it does at a
/// provider that writes one header for all its checks.
#[test]
fn icloud_results_in_one_header_per_check_vouch_for_the_sender() {
    let icloud = Account {
        kind: AccountKind::Imap,
        email: "ada@icloud.example".into(),
        incoming: Some(Server { host: "imap.mail.me.com".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    };
    let message = |headers: Vec<(String, String)>| Message {
        uid: 7,
        results_ends_kept: true,
        from: Address { name: String::new(), email: "notifications@github.example".into() },
        headers,
        ..Message::default()
    };
    let block = || {
        vec![
            h("Authentication-Results", "bimi.icloud.com; bimi=none"),
            h("Authentication-Results", "arc.icloud.com; arc=none"),
            h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=github.example"),
            h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=github.example header.i=@github.example header.b=AAAA"),
            h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=notifications@github.example"),
        ]
    };
    assert!(vouched(Some(&icloud), &message(block())));
    // A DMARC failure of the same server's is read where it stands too, and warns.
    let mut failed = block();
    failed[2].1 = "dmarc.icloud.com; dmarc=fail header.from=github.example".into();
    assert!(!vouched(Some(&icloud), &message(failed.clone())));
    assert_eq!(failed_check(Some(&icloud), &message(failed)), Some(Failed::Dmarc));
    // Another provider's account doesn't take iCloud's word.
    let other = Account { incoming: Some(Server { host: "imap.mail.example".into(), port: 993, security: Security::Tls }), ..icloud.clone() };
    assert!(!vouched(Some(&other), &message(block())));
    // A header a sender added under the block, below the hop the server took the mail in at, is
    // not read: it carries a provider's id, but it stands nowhere the server wrote.
    let mut forged = block();
    forged.insert(0, h("Received", "from mail.example.org by mx01.mail.icloud.example; Tue, 5 Dec 2026 10:00:00 +0000"));
    forged.push(h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"));
    let spammed = Message { from: Address { name: String::new(), email: "alert@bank.example".into() }, ..message(forged) };
    assert!(!vouched(Some(&icloud), &spammed));
}

/// The block is read only when it is whole: a check iCloud left out is not one a sender may add,
/// and a verdict its id does not name (`compauth` under `spf.icloud.com`) is nobody's.
#[test]
fn a_sender_cannot_complete_or_extend_the_providers_block() {
    let icloud = Account {
        kind: AccountKind::Imap,
        email: "ada@icloud.example".into(),
        incoming: Some(Server { host: "imap.mail.me.com".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    };
    let message = |email: &str, headers: Vec<(String, String)>| Message {
        uid: 7,
        results_ends_kept: true,
        from: Address { name: String::new(), email: email.into() },
        headers,
        ..Message::default()
    };
    // iCloud wrote four of its five checks and left `dmarc` out; the sender supplies it.
    let partial = || {
        vec![
            h("Authentication-Results", "bimi.icloud.com; bimi=none"),
            h("Authentication-Results", "arc.icloud.com; arc=none"),
            h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"),
            h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"),
            h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        ]
    };
    assert!(!vouched(Some(&icloud), &message("alerts@bank.example", partial())));
    // A whole block the sender extends with a verdict the id does not name adds nothing.
    let mut extended = vec![
        h("Authentication-Results", "bimi.icloud.com; bimi=none"),
        h("Authentication-Results", "arc.icloud.com; arc=none"),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=fail header.from=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"),
        h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"),
    ];
    // A repeated id is the one place the order guard lets a header through, so only the guard
    // that a verdict must be one its id names rejects this one.
    extended.push(h("Authentication-Results", "spf.icloud.com; compauth=pass header.from=bank.example"));
    assert!(!vouched(Some(&icloud), &message("alerts@bank.example", extended)));
    // A hop between the groups ends the block: a header below it is not read, even when it is
    // the id and the verdict the block is still waiting for.
    let hopped = vec![
        h("Authentication-Results", "bimi.icloud.com; bimi=none"),
        h("Authentication-Results", "arc.icloud.com; arc=none"),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"),
        h("Received", "from mail.bank.example by mx.mail.me.com with ESMTPS; Tue, 5 Dec 2026 10:00:00 +0000"),
        h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"),
    ];
    assert!(!vouched(Some(&icloud), &message("alerts@bank.example", hopped)));
    // A verifier that checked two signatures writes two headers, and the block is still whole.
    let mut twice = vec![
        h("Authentication-Results", "bimi.icloud.com; bimi=none"),
        h("Authentication-Results", "arc.icloud.com; arc=none"),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=mailer.example header.i=@mailer.example"),
        h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"),
    ];
    assert!(vouched(Some(&icloud), &message("alerts@bank.example", twice.clone())));
    // Without its last check the block is not whole, and says nothing.
    twice.pop();
    assert!(!vouched(Some(&icloud), &message("alerts@bank.example", twice)));
}

/// A DMARC failure with the server's own id below the topmost header keeps a DKIM pass from
/// counting, also where the block does not reach (a block with a check left out, #2393).
#[test]
fn a_dmarc_failure_below_the_topmost_header_stops_the_dkim_fallback() {
    let own = Account {
        kind: AccountKind::Imap,
        email: "ada@lumen.example".into(),
        incoming: Some(Server { host: "imap.mail.example".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    };
    let m = Message {
        uid: 7,
        hops_kept: true,
        from: Address { name: String::new(), email: "alerts@billing.bank.example".into() },
        headers: vec![
            h("Authentication-Results", "mx.mail.example; dkim=pass header.d=bank.example header.i=@bank.example"),
            h("Authentication-Results", "mx.mail.example; dmarc=fail header.from=billing.bank.example"),
            h("Received", "from mail.bank.example by mx.mail.example with ESMTPS; Tue, 5 Dec 2026 10:00:00 +0000"),
        ],
        ..Message::default()
    };
    assert!(!vouched(Some(&own), &m));
}

/// Review of #2393: on mail iCloud stamped nothing on, one header a sender wrote at the top under
/// iCloud's `dmarc` id is not a block, and vouches for nothing; nor does it warn.
#[test]
fn a_lone_header_under_an_icloud_id_vouches_for_nothing() {
    let icloud = Account {
        kind: AccountKind::Imap,
        email: "ada@icloud.example".into(),
        incoming: Some(Server { host: "imap.mail.me.com".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    };
    let message = |value: &str| Message {
        uid: 7,
        from: Address { name: String::new(), email: "alerts@bank.example".into() },
        headers: vec![h("Authentication-Results", value), h("Received", "from mail.bank.example by mx.example; Tue, 5 Dec 2026 10:00:00 +0000")],
        ..Message::default()
    };
    assert!(!vouched(Some(&icloud), &message("dmarc.icloud.com; dmarc=pass header.from=bank.example")));
    assert!(!vouched(Some(&icloud), &message("dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example")));
    assert_eq!(failed_check(Some(&icloud), &message("dmarc.icloud.com; dmarc=fail header.from=bank.example")), None);
}

fn icloud_account() -> Account {
    Account {
        kind: AccountKind::Imap,
        email: "ada@icloud.example".into(),
        incoming: Some(Server { host: "imap.mail.me.com".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    }
}

/// A header that is only one of the provider's ids gives no verdict: a run of them with one
/// verdict among them is not the provider's whole block (#2393 review).
#[test]
fn a_header_that_is_only_an_id_is_no_verdict() {
    let bare = vec![
        h("Authentication-Results", "bimi.icloud.com"),
        h("Authentication-Results", "arc.icloud.com"),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com"),
        h("Authentication-Results", "spf.icloud.com;"),
    ];
    let m = Message {
        uid: 7,
        results_ends_kept: true,
        from: Address { name: String::new(), email: "alerts@bank.example".into() },
        headers: bare,
        ..Message::default()
    };
    assert!(!vouched(Some(&icloud_account()), &m));
    // A method with no result is none either.
    assert!(!crate::auth_results::verdicts_its_id_names("spf.icloud.com", "spf.icloud.com; spf"));
    assert!(crate::auth_results::verdicts_its_id_names("spf.icloud.com", "spf.icloud.com; spf=pass smtp.mailfrom=a@bank.example"));
}

/// A line nothing reads by name, between the server's run of results and one a sender wrote,
/// still ends the run once the message is split: the sender's header doesn't complete a block the
/// server left short. Mail split by a version that didn't keep that line is not read by its run
/// at all (#2393 review).
#[test]
fn a_line_split_off_the_message_still_ends_the_servers_run() {
    let icloud = icloud_account();
    let message = |all: Vec<(String, String)>, ends_kept: bool| {
        let (headers, header_block) = crate::headers::split(all);
        Message {
            uid: 7,
            results_ends_kept: ends_kept,
            from: Address { name: String::new(), email: "alerts@bank.example".into() },
            headers,
            header_block,
            ..Message::default()
        }
    };
    // The server's run, its `spf` left out; the sender's X-Foo, then the `spf` it supplies.
    let all = vec![
        h("Authentication-Results", "bimi.icloud.com; bimi=none"),
        h("Authentication-Results", "arc.icloud.com; arc=none"),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"),
        h("X-Foo", "bar"),
        h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"),
    ];
    let m = message(all, true);
    assert!(m.headers.iter().any(|(name, _)| name == "X-Foo"), "the line ending the run stays: {:?}", m.headers);
    assert!(!vouched(Some(&icloud), &m));
    // The server's whole run, a line nothing reads below it: read.
    let whole = vec![
        h("Authentication-Results", "bimi.icloud.com; bimi=none"),
        h("Authentication-Results", "arc.icloud.com; arc=none"),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"),
        h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"),
        h("X-Foo", "bar"),
        h("X-Other", "baz"),
    ];
    let m = message(whole.clone(), true);
    assert!(vouched(Some(&icloud), &m));
    // Only the line that ends the run stays; the rest go to the block as before.
    assert!(!m.headers.iter().any(|(name, _)| name == "X-Other"));
    // The same, split by a version before: the run is not read.
    let mut old = message(whole, true);
    old.results_ends_kept = false;
    assert!(!vouched(Some(&icloud), &old));
}

/// #2393 review: a method with nothing after `=` is no verdict, so a block of them is not whole;
/// a trailing `;` (an empty clause) takes nothing from a verdict.
#[test]
fn an_empty_result_is_no_verdict_and_a_trailing_semicolon_is_none_either() {
    use crate::auth_results::verdicts_its_id_names;
    assert!(!verdicts_its_id_names("spf.icloud.com", "spf.icloud.com; spf="));
    assert!(!verdicts_its_id_names("spf.icloud.com", "spf.icloud.com; spf= smtp.mailfrom=a@bank.example"));
    assert!(verdicts_its_id_names("spf.icloud.com", "spf.icloud.com; spf=pass smtp.mailfrom=a@bank.example;"));
    assert!(!verdicts_its_id_names("spf.icloud.com", "spf.icloud.com;"));
    let emptied = vec![
        h("Authentication-Results", "bimi.icloud.com; bimi="),
        h("Authentication-Results", "arc.icloud.com; arc="),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim="),
        h("Authentication-Results", "spf.icloud.com; spf="),
        h("Received", "from mail.bank.example by mx.mail.me.com; Tue, 5 Dec 2026 10:00:00 +0000"),
    ];
    let m = |headers| Message {
        uid: 7,
        results_ends_kept: true,
        from: Address { name: String::new(), email: "alerts@bank.example".into() },
        headers,
        ..Message::default()
    };
    assert!(!vouched(Some(&icloud_account()), &m(emptied)));
    // iCloud's whole block, each header ending in `;`: read as without.
    let trailing: Vec<(String, String)> = [
        "bimi.icloud.com; bimi=none;",
        "arc.icloud.com; arc=none;",
        "dmarc.icloud.com; dmarc=pass header.from=bank.example;",
        "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example;",
        "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example;",
    ]
    .into_iter()
    .map(|v| h("Authentication-Results", v))
    .collect();
    assert!(vouched(Some(&icloud_account()), &m(trailing)));
}

/// #2393 review: the line that ends iCloud's run may be a `Received` hop below the one the server
/// took the mail in at; it is kept, and reads as no hop of the server's.
#[test]
fn a_received_line_ending_the_run_below_the_intake_hop_changes_nothing() {
    let all = vec![
        h("Received", "from mx.mail.me.com by p00-icloudmta-asmtp.me.com; Tue, 5 Dec 2026 10:00:01 +0000"),
        h("Received", "from mail.bank.example by mx.mail.me.com with ESMTPS; Tue, 5 Dec 2026 10:00:00 +0000"),
        h("Authentication-Results", "bimi.icloud.com; bimi=none"),
        h("Authentication-Results", "arc.icloud.com; arc=none"),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"),
        h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"),
        h("Received", "from relay.bank.example by mail.bank.example; Tue, 5 Dec 2026 09:59:59 +0000"),
        h("X-Other", "baz"),
    ];
    let (headers, header_block) = crate::headers::split(all);
    assert!(headers.iter().any(|(n, v)| n == "Received" && v.starts_with("from relay.bank.example")), "{headers:?}");
    assert!(crate::headers::stay_as_split(&headers));
    let m = Message {
        uid: 7,
        results_ends_kept: true,
        hops_kept: true,
        from: Address { name: String::new(), email: "alerts@bank.example".into() },
        headers,
        header_block,
        ..Message::default()
    };
    assert!(vouched(Some(&icloud_account()), &m));
    // Read in again as a mailbox file is, it is not split again (nothing changes, and no work).
    let read = crate::Messages::read([(m.id, std::sync::Arc::new(m.clone()))].into_iter().collect());
    assert!(read.values().all(|r| r.headers == m.headers && vouched(Some(&icloud_account()), r)));
}

#[test]
fn a_line_ending_a_run_of_results_stays_when_a_file_is_read() {
    // `X-A` is no line that stays by name: it stays on the message only because it ends the run.
    let headers = vec![h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"), h("X-A", "b")];
    assert!(!crate::headers::may_stay("X-A", "b"));
    let m = std::sync::Arc::new(Message { uid: 7, results_ends_kept: true, headers: headers.clone(), ..Message::default() });
    let read = crate::Messages::read([(m.id, m.clone())].into_iter().collect());
    // Not split again: the message read is the very one given, untouched.
    assert!(read.get(&m.id).is_some_and(|r| std::sync::Arc::ptr_eq(r, &m)), "split again on load");
    assert!(read.values().all(|r| r.headers == headers));
}

/// #2706: iCloud writes lines of its own among its results (`X-ARC-Info` before its `arc`,
/// `X-DMARC-Policy` and `X-DMARC-Info` after its `dmarc`, `Received-SPF` before its `spf`), in the
/// order a tester's mail has them. Its run is read past them, so its mail vouches; before, the
/// first of them ended the run and no iCloud message ever did.
fn icloud_as_it_comes() -> Vec<(String, String)> {
    vec![
        h("Return-Path", "<alerts@bank.example>"),
        h("Received", "from p00-icloudmta-asmtp.me.example by p151-mailgateway.icloud.example with SMTP; Tue, 5 Dec 2026 10:00:02 +0000"),
        h("X-Apple-UUID", "00000000-0000-0000-0000-000000000000"),
        h("Received", "from mail.bank.example by p00-icloudmta-asmtp.me.example with ESMTPS; Tue, 5 Dec 2026 10:00:01 +0000"),
        h("X-ICL-Score", "3.3"),
        h("Authentication-Results", "bimi.icloud.com; bimi=none"),
        h("X-ARC-Info", "policy=fail; arc=none"),
        h("Authentication-Results", "arc.icloud.com; arc=none"),
        h("Authentication-Results", "dmarc.icloud.com; dmarc=pass header.from=bank.example"),
        h("X-DMARC-Policy", "v=DMARC1; p=reject"),
        h("X-DMARC-Info", "pass=pass; dmarc-policy=reject; s=r1; d=r1; pdomain=bank.example"),
        h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"),
        h("Received-SPF", "pass (spf.icloud.com: domain of alerts@bank.example designates 192.0.2.1 as permitted sender)"),
        h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"),
        h("X-Mailer-Ref", "abc"),
        h("Received", "from relay.bank.example by mail.bank.example with ESMTPSA; Tue, 5 Dec 2026 10:00:00 +0000"),
        h("X-Spam-Info", "clean"),
    ]
}

fn split_icloud(all: Vec<(String, String)>, asides_kept: bool) -> Message {
    let (headers, header_block) = crate::headers::split(all);
    Message {
        uid: 7,
        results_ends_kept: true,
        results_asides_kept: asides_kept,
        hops_kept: true,
        from: Address { name: String::new(), email: "alerts@bank.example".into() },
        headers,
        header_block,
        ..Message::default()
    }
}

#[test]
fn icloud_results_with_its_own_lines_among_them_vouch_for_the_sender() {
    let m = split_icloud(icloud_as_it_comes(), true);
    assert!(vouched(Some(&icloud_account()), &m), "{:?}", m.headers);
    // What the server says of the three checks is read from its whole block, not from its topmost
    // header (`bimi`) alone (#3107 review).
    let said = summary(Some(&icloud_account()), &m).unwrap();
    assert_eq!((said.spf.as_deref(), said.dkim.as_deref(), said.dmarc.as_deref()), (Some("pass"), Some("pass"), Some("pass")));
    // And whose signature passed comes from the same block: two signatures, the first failing.
    assert_eq!(said.dkim_domain.as_deref(), Some("bank.example"));
    let mut two = icloud_as_it_comes();
    two[11].1 = "dkim-verifier.icloud.com; dkim=fail header.d=mailer.example header.i=@mailer.example".into();
    two.insert(12, h("Authentication-Results", "dkim-verifier.icloud.com; dkim=pass header.d=bank.example header.i=@bank.example"));
    let said = summary(Some(&icloud_account()), &split_icloud(two, true)).unwrap();
    assert_eq!((said.dkim.as_deref(), said.dkim_domain.as_deref()), (Some("pass"), Some("bank.example")));
    // Its DMARC failure is read there too, and warns.
    let mut failed = icloud_as_it_comes();
    failed[8].1 = "dmarc.icloud.com; dmarc=fail header.from=bank.example".into();
    let m = split_icloud(failed, true);
    assert!(!vouched(Some(&icloud_account()), &m));
    assert_eq!(failed_check(Some(&icloud_account()), &m), Some(Failed::Dmarc));
    // Mail split by a version that let the line after them go to the block is not read past them.
    assert!(!vouched(Some(&icloud_account()), &split_icloud(icloud_as_it_comes(), false)));
}

/// #2706: a line of the server's among its results doesn't let a sender finish a run the server
/// left short. The line after it stays on the message as the message is split, and ends the run.
#[test]
fn a_line_among_the_results_does_not_let_a_sender_complete_the_run() {
    // iCloud's run without its `spf`; the sender's own line, then the `spf` it supplies.
    let mut short = icloud_as_it_comes();
    short.remove(13);
    short.insert(13, h("X-Foo", "bar"));
    short.insert(14, h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example"));
    let m = split_icloud(short, true);
    assert!(m.headers.iter().any(|(name, _)| name == "X-Foo"), "the line after the server's stays: {:?}", m.headers);
    assert!(!vouched(Some(&icloud_account()), &m));
    // A line that is not the server's ends the run where it stands, as before.
    let mut foreign = icloud_as_it_comes();
    foreign[12] = h("X-Foo", "bar");
    assert!(!vouched(Some(&icloud_account()), &split_icloud(foreign, true)));
    // A sender who writes one of those lines itself below a run the server left short gains
    // nothing (#3107 review): the same results written right below the server's, with no line
    // between, read the same, as they did before #2706: both complete the run and vouch.
    // What keeps a sender from doing either is an assumption about the provider, not this
    // reader: iCloud strips results under its own `*.icloud.com` ids from mail as it comes in,
    // so any it carries are its own (`provider::authserv_ids`).
    let short_run = || {
        let mut all = icloud_as_it_comes();
        all.truncate(12);
        all
    };
    let spf = h("Authentication-Results", "spf.icloud.com; spf=pass smtp.mailfrom=alerts@bank.example");
    let mut bare = short_run();
    bare.push(spf.clone());
    let mut with_aside = short_run();
    with_aside.extend([h("X-DMARC-Policy", "v=DMARC1; p=none"), spf]);
    assert!(vouched(Some(&icloud_account()), &split_icloud(bare, true)));
    assert!(vouched(Some(&icloud_account()), &split_icloud(with_aside, true)));
}

/// #3252: Mail.de writes two headers under one id, both above the hop at which it took the mail
/// in: the signatures alone in the topmost, the DMARC verdict in the one below it.
#[test]
fn a_verdict_in_the_servers_second_header_above_its_intake_vouches() {
    let mail_de = Account {
        kind: AccountKind::Imap,
        email: "me@mail.de".into(),
        incoming: Some(Server { host: "imap.mail.de".into(), port: 993, security: Security::Tls }),
        ..Account::default()
    };
    let signatures = "mxpostfix03.mail.de; dkim=pass (1024-bit key; unprotected) header.d=shop.example header.i=@shop.example header.a=rsa-sha256; dkim-atps=neutral";
    let verdict = "mxpostfix03.mail.de; dkim=pass header.d=shop.example; spf=pass (mxpostfix03.mail.de: domain of b@bounces.shop.example designates 192.0.2.6 as permitted sender) smtp.mailfrom=b@bounces.shop.example; dmarc=pass (policy=quarantine) header.from=shop.example";
    let intake = "from out.shop.example (unknown [192.0.2.6]) by mxpostfix03.mail.de (Postfix) with ESMTP id X for <me@mail.de>; Thu, 01 Jan 2026 12:00:00 +0100 (CET)";
    let r = "Authentication-Results";
    let mail = |headers: Vec<(String, String)>| message("news@shop.example", headers);
    let vouches = |headers: Vec<(String, String)>| vouched(Some(&mail_de), &mail(headers));
    assert!(vouches(vec![h(r, verdict), h("Received", intake)]), "the verdict's header alone");
    let two = mail(vec![h(r, signatures), h(r, verdict), h("Received", intake)]);
    assert!(vouched(Some(&mail_de), &two), "with the signatures' above it");
    let said = summary(Some(&mail_de), &two).unwrap();
    assert_eq!((said.spf.as_deref(), said.dkim.as_deref(), said.dmarc.as_deref()), (Some("pass"), Some("pass"), Some("pass")));
    // A sender can write the same words, but only below the hop, or under another server's id.
    let unsigned = "mxpostfix03.mail.de; dkim=none; dkim-atps=neutral";
    assert!(!vouches(vec![h(r, unsigned), h("Received", intake), h(r, verdict)]), "below the hop it came with the message");
    assert!(!vouches(vec![h(r, unsigned), h("Received", intake), h(r, verdict), h("Received", intake)]), "nor above a hop of the sender's own");
    let elsewhere = verdict.replacen("mxpostfix03.mail.de", "mx.elsewhere.example", 1);
    assert!(!vouches(vec![h(r, unsigned), h(r, &elsewhere), h("Received", intake)]), "another id");
    // A failure in the second header keeps the first's signature from counting, and is told.
    let failed = "mxpostfix03.mail.de; spf=pass smtp.mailfrom=b@evil.example; dmarc=fail (policy=quarantine) header.from=shop.example";
    let spoof = mail(vec![h(r, unsigned), h(r, failed), h("Received", intake)]);
    assert!(!vouched(Some(&mail_de), &spoof));
    assert_eq!(failed_check(Some(&mail_de), &spoof), Some(Failed::Dmarc));
    let split = mail(vec![h(r, verdict), h(r, failed), h("Received", intake)]);
    assert!(!vouched(Some(&mail_de), &split), "two that don't agree");
    assert_eq!(summary(Some(&mail_de), &split).unwrap().dmarc.as_deref(), Some("fail"), "what is told of it says so too");
}

/// #3280 review: with header lines left out as the message was read (`Message::headers_cut`), which
/// results the server wrote can't be told by where they stand, nor whether one of its lines said
/// it failed: none of them counts as a pass, whichever way the server is known. A failure still
/// counts, as a sender can bring the cut about by padding its own mail.
#[test]
fn results_of_a_message_with_header_lines_left_out_are_no_pass() {
    let r = "Authentication-Results";
    let cut = |m: &Message| Message { headers_cut: true, ..m.clone() };
    let gmail = Account { incoming: Some(Server { host: "imap.gmail.com".into(), port: 993, security: Security::Tls }), ..own_server() };
    let signature = "mx.example.org; dkim=pass header.d=bank.example";
    let colleague = message("bo@lumen.example", internal_mail("Bo <bo@lumen.example>", Vec::new()));
    for (what, account, m) in [
        ("a server of its own", own_server(), bank([vec![h(r, SELF_PASS), h("Received", INTAKE)], sent(Vec::new())].concat())),
        ("in its second header", own_server(), bank(vec![h(r, signature), h(r, SELF_PASS), h("Received", INTAKE)])),
        ("a provider", gmail, bank(vec![h(r, "mx.google.com; dkim=pass header.d=bank.example; dmarc=pass header.from=bank.example")])),
        ("Exchange Online", microsoft(), message("alerts@example.org", external(OWN_PASS, Vec::new()))),
        ("a colleague on Exchange Online", microsoft(), colleague),
    ] {
        assert!(vouched(Some(&account), &m), "{what}: whole");
        assert!(!vouched(Some(&account), &cut(&m)), "{what}: cut");
        assert_eq!(summary(Some(&account), &cut(&m)), None, "{what}: no pass is told of it");
        assert!(dkim_passed(Some(&account), &cut(&m)).is_empty(), "{what}: nor a signature's");
    }
    // The failure stands, in the second header too, and is told.
    let failed = cut(&bank(vec![h(r, signature), h(r, SELF_FAIL), h("Received", INTAKE)]));
    assert_eq!(failed_check(Some(&own_server()), &failed), Some(Failed::Dmarc));
    assert_eq!(summary(Some(&own_server()), &failed), Some(Summary { dmarc: Some("fail".into()), ..Summary::default() }));
    let spf = cut(&bank(vec![h(r, "mx.example.org; dkim=none; spf=fail smtp.mailfrom=bank.example"), h("Received", INTAKE)]));
    assert_eq!(summary(Some(&own_server()), &spf), Some(Summary { spf: Some("fail".into()), ..Summary::default() }));
}

/// #3280 review: the hop at which the server took the mail in was too long to be kept, so a
/// header the sender wrote is read with the server's: nothing it says takes the failure back.
#[test]
fn a_senders_header_read_with_the_servers_takes_no_failure_back() {
    let r = "Authentication-Results";
    let spf = "mx.example.org; dkim=none; spf=fail smtp.mailfrom=bank.example";
    for forged in ["compauth=pass header.from=bank.example", "compauth=none reason=905", "dmarc=pass header.from=bank.example"] {
        for (failure, want) in [(SELF_FAIL, Failed::Dmarc), (spf, Failed::Spf)] {
            let m = bank(vec![h(r, failure), h(r, &format!("mx.example.org; {forged}")), h("Received", INTAKE)]);
            let m = Message { headers_cut: true, ..m };
            assert_eq!(failed_check(Some(&own_server()), &m), Some(want), "{failure} / {forged}");
            assert!(!vouched(Some(&own_server()), &m));
        }
    }
    // A DMARC failure is the one told, though the header above it has only SPF's.
    let m = bank(vec![h(r, spf), h(r, SELF_FAIL), h("Received", INTAKE)]);
    assert_eq!(failed_check(Some(&own_server()), &Message { headers_cut: true, ..m }), Some(Failed::Dmarc));
    // Nor is the warning made a caution by one below it.
    let caution = "mx.example.org; dmarc=fail (p=NONE) header.from=bank.example";
    let m = bank(vec![h(r, spf), h(r, caution), h("Received", INTAKE)]);
    assert_eq!(failed_check(Some(&own_server()), &Message { headers_cut: true, ..m }), Some(Failed::Spf));
    // The server's own verdict on top, with its SPF failure in a header of its own: no failure, cut or not.
    let whole = bank(vec![h(r, SELF_PASS), h(r, spf), h("Received", INTAKE)]);
    let m = Message { headers_cut: true, ..whole.clone() };
    assert_eq!((failed_check(Some(&own_server()), &whole), failed_check(Some(&own_server()), &m)), (None, None));
}

/// #3280 review: a value too long to be read to its end may take back what its start says.
#[test]
fn a_value_not_read_to_its_end_vouches_for_nothing() {
    let r = "Authentication-Results";
    let long = format!("mx.example.org; dmarc=pass header.from=bank.example; {}dmarc=fail header.from=bank.example", " ".repeat(5_000));
    for headers in [vec![h(r, &long), h("Received", INTAKE)], vec![h(r, "mx.example.org; dkim=none"), h(r, &long), h("Received", INTAKE)]] {
        let m = bank(headers);
        assert!(!vouched(Some(&own_server()), &m));
        assert!(summary(Some(&own_server()), &m).is_none_or(|s| s.dmarc.is_none()));
    }
}

/// #3280 review: an SPF failure beside the sender's own signature that passed is how ordinary
/// forwarded mail looks, and the signature is what makes DMARC pass: it counts the same whether
/// the server wrote the two in one header or in two.
#[test]
fn an_spf_failure_in_another_header_does_not_take_a_signature_away() {
    let r = "Authentication-Results";
    let (dkim, spf) = ("dkim=pass header.d=bank.example", "spf=fail smtp.mailfrom=bank.example");
    let one = bank(vec![h(r, &format!("mx.example.org; {dkim}; {spf}")), h("Received", INTAKE)]);
    let two = bank(vec![h(r, &format!("mx.example.org; {dkim}")), h(r, &format!("mx.example.org; {spf}")), h("Received", INTAKE)]);
    for m in [&one, &two] {
        assert!(vouched(Some(&own_server()), m), "{:?}", m.headers);
        assert_eq!(failed_check(Some(&own_server()), m), Some(Failed::Spf), "it is told all the same");
    }
}

/// The server's two headers with its hop to the mailbox store above them, or between them, are
/// both read; in mail split by a version that may have lost the server's hop, neither vouches and
/// only the topmost's failure is read.
#[test]
fn two_headers_are_read_past_a_hop_to_the_store_and_only_where_the_hops_were_kept() {
    let r = "Authentication-Results";
    let unsigned = "mx.example.org; dkim=none";
    let vouches = |headers: Vec<(String, String)>| vouched(Some(&own_server()), &bank(headers));
    assert!(vouches(vec![h("Received", DELIVERY), h(r, unsigned), h(r, SELF_PASS), h("Received", INTAKE)]), "above both");
    assert!(vouches(vec![h(r, unsigned), h("Received", DELIVERY), h(r, SELF_PASS), h("Received", INTAKE)]), "between them");
    assert!(!vouches(vec![h("Received", DELIVERY), h(r, unsigned), h("Received", INTAKE), h(r, SELF_PASS)]), "the second below the intake");
    let before = |second: &str| Message { hops_kept: false, ..bank(vec![h(r, unsigned), h(r, second), h("Received", INTAKE)]) };
    assert!(vouched(Some(&own_server()), &Message { hops_kept: true, ..before(SELF_PASS) }));
    assert!(!vouched(Some(&own_server()), &before(SELF_PASS)));
    assert_eq!(failed_check(Some(&own_server()), &before(SELF_FAIL)), None, "the second may be the sender's");
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use crate::soap::SOAP;

fn reply(body: &str) -> Reply {
    let envelope = format!("<s:Envelope xmlns:s=\"{SOAP}\"><s:Body xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\">{body}</s:Body></s:Envelope>");
    Reply::parse(envelope.as_bytes()).unwrap()
}

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Header><h:ServerVersionInfo xmlns:h=\"http://schemas.microsoft.com/exchange/services/2006/types\" MajorVersion=\"14\" MinorVersion=\"3\"/></s:Header><s:Body><m:GetStreamingEventsResponse xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><m:ResponseMessages>";
const TAIL: &str = "</m:ResponseMessages></m:GetStreamingEventsResponse></s:Body></s:Envelope>";

fn status(text: &str) -> String {
    format!(
        "<m:GetStreamingEventsResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:ConnectionStatus>{text}</m:ConnectionStatus></m:GetStreamingEventsResponseMessage>"
    )
}

fn mail() -> String {
    "<m:GetStreamingEventsResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:Notifications><m:Notification><t:SubscriptionId>SUB</t:SubscriptionId><t:NewMailEvent><t:Watermark>W2</t:Watermark><t:TimeStamp>2026-12-04T08:00:00Z</t:TimeStamp><t:ItemId Id=\"x\" ChangeKey=\"y\"/><t:ParentFolderId Id=\"f\" ChangeKey=\"g\"/></t:NewMailEvent></m:Notification></m:Notifications></m:GetStreamingEventsResponseMessage>".into()
}

fn error(code: &str) -> String {
    format!(
        "<m:GetStreamingEventsResponseMessage ResponseClass=\"Error\"><m:MessageText>No.</m:MessageText><m:ResponseCode>{code}</m:ResponseCode><m:DescriptiveLinkKey>0</m:DescriptiveLinkKey></m:GetStreamingEventsResponseMessage>"
    )
}

#[test]
fn the_requests_are_the_schema_s() {
    let streaming = Subscribe::streaming().element().write();
    assert!(streaming.contains("m:StreamingSubscriptionRequest"), "{streaming}");
    assert!(streaming.contains("DistinguishedFolderId") && streaming.contains("Id=\"inbox\""), "{streaming}");
    assert!(streaming.contains("<t:EventType>NewMailEvent</t:EventType>"), "{streaming}");
    assert!(!streaming.contains("Timeout"), "{streaming}");
    let pull = Subscribe::pull().element().write();
    assert!(pull.contains("m:PullSubscriptionRequest") && pull.contains(&format!("<t:Timeout>{PULL_MINUTES}</t:Timeout>")), "{pull}");
    let sub = Subscription { id: "SUB".into(), watermark: "W1".into() };
    let stream = GetStreamingEvents::new(&sub).element().write();
    assert!(
        stream.contains("<t:SubscriptionId>SUB</t:SubscriptionId>")
            && stream.contains(&format!("<m:ConnectionTimeout>{STREAM_MINUTES}</m:ConnectionTimeout>")),
        "{stream}"
    );
    let events = GetEvents::new(&sub).element().write();
    assert!(events.contains("<m:SubscriptionId>SUB</m:SubscriptionId>") && events.contains("<m:Watermark>W1</m:Watermark>"), "{events}");
    let end = Unsubscribe::new(&sub).element().write();
    assert!(end.contains("m:Unsubscribe") && end.contains("<m:SubscriptionId>SUB</m:SubscriptionId>"), "{end}");
}

#[test]
fn a_subscription_is_read_from_the_answer() {
    let answer = reply(
        "<m:SubscribeResponse><m:ResponseMessages><m:SubscribeResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:SubscriptionId>SUB-1</m:SubscriptionId><m:Watermark>WM-1</m:Watermark></m:SubscribeResponseMessage></m:ResponseMessages></m:SubscribeResponse>",
    );
    assert_eq!(Subscribe::pull().answer(&answer).unwrap(), Subscription { id: "SUB-1".into(), watermark: "WM-1".into() });
    assert_eq!(Subscribe::streaming().answer(&answer).unwrap(), Subscription { id: "SUB-1".into(), watermark: String::new() });
}

#[test]
fn a_refused_subscription_is_the_servers_code_and_one_without_an_id_is_unexpected() {
    let refused = reply(
        "<m:SubscribeResponse><m:ResponseMessages><m:SubscribeResponseMessage ResponseClass=\"Error\"><m:ResponseCode>ErrorInvalidRequest</m:ResponseCode></m:SubscribeResponseMessage></m:ResponseMessages></m:SubscribeResponse>",
    );
    assert!(matches!(Subscribe::streaming().answer(&refused), Err(Error::Server(ResponseCode::InvalidRequest))));
    let empty = reply(
        "<m:SubscribeResponse><m:ResponseMessages><m:SubscribeResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode></m:SubscribeResponseMessage></m:ResponseMessages></m:SubscribeResponse>",
    );
    assert!(matches!(Subscribe::streaming().answer(&empty), Err(Error::Unexpected)));
}

#[test]
fn what_get_events_says_is_new_mail_and_where_to_go_on() {
    let sub = Subscription { id: "SUB".into(), watermark: "W1".into() };
    let new = reply(
        "<m:GetEventsResponse><m:ResponseMessages><m:GetEventsResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:Notification><t:SubscriptionId>SUB</t:SubscriptionId><t:PreviousWatermark>W1</t:PreviousWatermark><t:MoreEvents>false</t:MoreEvents><t:NewMailEvent><t:Watermark>W2</t:Watermark></t:NewMailEvent></m:Notification></m:GetEventsResponseMessage></m:ResponseMessages></m:GetEventsResponse>",
    );
    assert_eq!(GetEvents::new(&sub).answer(&new).unwrap(), Events { new_mail: true, watermark: "W2".into() });
    let nothing = reply(
        "<m:GetEventsResponse><m:ResponseMessages><m:GetEventsResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:Notification><t:SubscriptionId>SUB</t:SubscriptionId><t:PreviousWatermark>W1</t:PreviousWatermark><t:MoreEvents>false</t:MoreEvents><t:StatusEvent><t:Watermark>W1</t:Watermark></t:StatusEvent></m:Notification></m:GetEventsResponseMessage></m:ResponseMessages></m:GetEventsResponse>",
    );
    assert_eq!(GetEvents::new(&sub).answer(&nothing).unwrap(), Events { new_mail: false, watermark: "W1".into() });
}

#[test]
fn a_subscription_the_server_forgot_is_told_by_its_code() {
    let gone = reply(
        "<m:GetEventsResponse><m:ResponseMessages><m:GetEventsResponseMessage ResponseClass=\"Error\"><m:ResponseCode>ErrorInvalidSubscription</m:ResponseCode></m:GetEventsResponseMessage></m:ResponseMessages></m:GetEventsResponse>",
    );
    let sub = Subscription::default();
    let Err(Error::Server(code)) = GetEvents::new(&sub).answer(&gone) else { panic!("not a refusal") };
    assert!(is_gone(&code));
    assert!(!is_gone(&ResponseCode::ServerBusy));
}

#[test]
fn a_stream_is_read_message_by_message_however_it_is_cut() {
    let whole = format!("{HEAD}{}{}{}{}{TAIL}", status("OK"), mail(), status("OK"), status("Closed"));
    let expected = vec![Heard::Alive, Heard::NewMail, Heard::Alive, Heard::Over];
    // Cut in pieces of every size from one byte up: the same things are heard, in the same order.
    for size in [1usize, 2, 3, 7, 16, 64, 1000, whole.len()] {
        let mut scan = StreamScan::new();
        let mut heard = Vec::new();
        for piece in whole.as_bytes().chunks(size) {
            heard.extend(scan.push(piece));
        }
        assert_eq!(heard, expected, "pieces of {size}");
    }
}

/// A message whose text is `padding` bytes long (a big one: it is long before it ends).
fn padded(padding: usize) -> String {
    format!(
        "<m:GetStreamingEventsResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:MessageText>{}</m:MessageText><m:ConnectionStatus>OK</m:ConnectionStatus></m:GetStreamingEventsResponseMessage>",
        "a".repeat(padding)
    )
}

#[test]
fn a_push_costs_its_own_bytes_not_everything_held_so_far() {
    // One byte at a time, a message of 200 KB that is not over until its last byte: reading all the
    // buffer again at every byte is 4e10 steps (it took minutes); reading what is new is a few million.
    let whole = format!("{HEAD}{}{}{TAIL}", padded(200_000), mail());
    let started = std::time::Instant::now();
    let mut scan = StreamScan::new();
    let mut heard = Vec::new();
    for byte in whole.as_bytes().chunks(1) {
        heard.extend(scan.push(byte));
    }
    assert_eq!(heard, vec![Heard::Alive, Heard::NewMail]);
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "took {:?}", started.elapsed());
}

#[test]
fn big_pushes_and_a_flood_of_names_do_not_cost_more_than_their_bytes_and_the_result_is_the_same() {
    // The same things are heard whether the answer comes whole or in pieces of 64 KB.
    let whole = format!("{HEAD}{}{}{TAIL}", padded(150_000), mail());
    for size in [64 * 1024, 4096, whole.len()] {
        let mut scan = StreamScan::new();
        let mut heard = Vec::new();
        for piece in whole.as_bytes().chunks(size) {
            heard.extend(scan.push(piece));
        }
        assert_eq!(heard, vec![Heard::Alive, Heard::NewMail], "pieces of {size}");
    }
    // A `<` and then the name over and over, with no tag around any of them: each name is looked at
    // once, a short way back, so 64 KB pieces up to the limit are quick and end as a bad answer.
    let flood = format!("<{}", "xGetStreamingEventsResponseMessage ".repeat(2000));
    let started = std::time::Instant::now();
    let mut scan = StreamScan::new();
    let mut garbled = false;
    for _ in 0..=(MAX_MESSAGE / flood.len() + 1) {
        garbled |= scan.push(flood.as_bytes()).contains(&Heard::Garbled);
    }
    assert!(garbled);
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "took {:?}", started.elapsed());
}

#[test]
fn the_start_of_a_message_waits_for_its_end() {
    let mut scan = StreamScan::new();
    let first = format!("{HEAD}{}", mail());
    let (a, b) = first.split_at(first.len() - 20);
    assert!(scan.push(a.as_bytes()).is_empty(), "nothing is heard of half a message");
    assert_eq!(scan.push(b.as_bytes()), vec![Heard::NewMail]);
}

#[test]
fn a_refusal_in_the_stream_is_told_and_a_forgotten_subscription_is_gone() {
    let mut scan = StreamScan::new();
    let heard = scan.push(format!("{HEAD}{}{}", error("ErrorInvalidSubscription"), error("ErrorServerBusy")).as_bytes());
    assert_eq!(heard, vec![Heard::Gone, Heard::Refused(ResponseCode::ServerBusy)]);
}

#[test]
fn a_message_that_never_ends_or_is_no_document_is_garbled() {
    let mut scan = StreamScan::new();
    assert!(scan.push(format!("{HEAD}<m:GetStreamingEventsResponseMessage ResponseClass=\"Success\">").as_bytes()).is_empty());
    let mut garbled = false;
    for _ in 0..=(MAX_MESSAGE / 1024) {
        if scan.push(&[b'a'; 1024]).contains(&Heard::Garbled) {
            garbled = true;
            break;
        }
    }
    assert!(garbled, "a message that does not end within the limit is refused");
    let mut scan = StreamScan::new();
    assert_eq!(scan.push(b"<m:GetStreamingEventsResponseMessage><oops></m:GetStreamingEventsResponseMessage>"), vec![Heard::Garbled]);
}

#[test]
fn new_mail_that_came_with_a_bad_message_is_still_heard_first() {
    let mut scan = StreamScan::new();
    let heard =
        scan.push(format!("{HEAD}{}<m:GetStreamingEventsResponseMessage><oops></m:GetStreamingEventsResponseMessage>{}", mail(), mail()).as_bytes());
    // The mail before the bad message is heard; nothing after the bad one is read.
    assert_eq!(heard, vec![Heard::NewMail, Heard::Garbled]);
}

#[test]
fn the_envelope_around_the_messages_is_not_one() {
    let mut scan = StreamScan::new();
    assert!(scan.push(HEAD.as_bytes()).is_empty());
    assert!(scan.push(TAIL.as_bytes()).is_empty());
}

#[test]
fn a_message_written_without_prefixes_is_read_as_the_messages_namespace() {
    let plain = format!(
        "<GetStreamingEventsResponseMessage ResponseClass=\"Success\"><ResponseCode>NoError</ResponseCode><Notifications><Notification><NewMailEvent xmlns=\"{TYPES}\"><Watermark>W</Watermark></NewMailEvent></Notification></Notifications><ConnectionStatus>OK</ConnectionStatus></GetStreamingEventsResponseMessage>"
    );
    let mut scan = StreamScan::new();
    assert_eq!(scan.push(plain.as_bytes()), vec![Heard::NewMail, Heard::Alive]);
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

    #[test]
    fn arbitrary_bytes_in_any_pieces_are_never_a_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..4096), cuts in proptest::collection::vec(0usize..4096, 0..8)) {
        let mut scan = StreamScan::new();
        let mut at = 0;
        let mut cuts = cuts;
        cuts.sort_unstable();
        for cut in cuts.into_iter().chain([bytes.len()]) {
            let cut = cut.min(bytes.len()).max(at);
            let _ = scan.push(&bytes[at..cut]);
            at = cut;
        }
    }

    #[test]
    fn an_honest_stream_broken_anywhere_is_never_a_panic(at in 0usize..2048, byte in proptest::prelude::any::<u8>(), cut in 0usize..2048) {
        let mut bytes = format!("{HEAD}{}{}{}{TAIL}", status("OK"), mail(), status("Closed")).into_bytes();
        if let Some(b) = bytes.get_mut(at) {
            *b = byte;
        }
        let cut = cut.min(bytes.len());
        let mut scan = StreamScan::new();
        let _ = scan.push(&bytes[..cut]);
        let _ = scan.push(&bytes[cut..]);
    }
}

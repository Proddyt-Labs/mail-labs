// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stand-in as a server that schedules (RFC 6638): it says so, takes nothing from an attendee
//! but the attendee's own answer, and counts the answers it would send to organizers.

use super::{DAV_HEADER, StandIn, State, error_body};
use crate::document;
use crate::http::HttpResponse;

/// An answer the server would have sent to a meeting's organizer (an iTIP `REPLY`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The resource it is about.
    pub name: String,
    /// `ACCEPTED`, `TENTATIVE` or `DECLINED`.
    pub partstat: String,
    /// The day of a series it is for (`RECURRENCE-ID`), or none.
    pub day: Option<String>,
}

impl StandIn {
    /// Says `calendar-auto-schedule` in its `DAV` header from now on, and acts on it; or not.
    pub fn set_scheduling(&self, on: bool) {
        self.lock().scheduling = on;
    }
    /// The mail addresses it schedules for (its `calendar-user-address-set`): the user name at first.
    pub fn set_addresses(&self, addresses: &[&str]) {
        self.lock().addresses = addresses.iter().map(|a| (*a).to_owned()).collect();
    }
    /// The calendar `name` belongs to a colleague from now on, who shares it with the user.
    pub fn set_colleagues(&self, name: &str) {
        self.lock().colleagues.push(name.to_owned());
    }
    /// What it writes on the `ORGANIZER` of a meeting once an answer went (`SCHEDULE-STATUS`, RFC 6638
    /// section 7.3): `5.1`, say, when it couldn't be delivered.
    pub fn set_schedule_status(&self, status: Option<&str>) {
        self.lock().schedule_status = status.map(str::to_owned);
    }
    /// The answers it would have sent, in order.
    pub fn replies(&self) -> Vec<Reply> {
        self.lock().replies.clone()
    }
}

/// The `DAV` header of an `OPTIONS` answer.
pub(super) fn classes(s: &State) -> String {
    if s.scheduling { format!("{DAV_HEADER}, calendar-schedule, calendar-auto-schedule") } else { DAV_HEADER.into() }
}

/// The principal of the colleague, and the address the server schedules for there.
const COLLEAGUE: &str = "/dav/principals/cy/";
const COLLEAGUES_ADDRESS: &str = "cy@example.org";

/// Whose the calendar `name` is, when it isn't the user's.
pub(super) fn owner(s: &State, name: &str) -> Option<String> {
    s.colleagues.iter().any(|c| c == name).then(|| COLLEAGUE.to_owned())
}

/// A `calendar-user-address-set`: the principal's own address first, as servers have it.
pub(super) fn address_set(s: &State) -> String {
    let mailto = s.addresses.iter().map(|a| format!("<d:href>mailto:{}</d:href>", super::escape(a)));
    std::iter::once("<d:href>/dav/principals/owner/</d:href>".to_owned()).chain(mailto).collect()
}

/// The answer to a `PROPFIND` of the colleague's principal; `None` for any other address.
pub(super) fn colleague(s: &State, path: &str) -> Option<HttpResponse> {
    (s.scheduling && path.trim_end_matches('/') == COLLEAGUE.trim_end_matches('/')).then(|| {
        let set = format!("<c:calendar-user-address-set><d:href>mailto:{COLLEAGUES_ADDRESS}</d:href></c:calendar-user-address-set>");
        let found = format!("<d:propstat><d:prop>{set}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>");
        super::multistatus(&format!("<d:response><d:href>{COLLEAGUE}</d:href>{found}</d:response>"), "")
    })
}

/// A line of a document taken apart as it is written: names in upper case, parameters cut outside quotes.
#[derive(Clone, PartialEq, Eq)]
struct Prop {
    /// How many events began before it.
    event: usize,
    /// Where it is in the document.
    span: std::ops::Range<usize>,
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(n, _)| n == name).map(|(_, value)| value.trim_matches('"'))
    }
    /// Whether it is somebody with one of `addresses`.
    fn is(&self, addresses: &[String]) -> bool {
        let mailto = self.value.get(..7).filter(|s| s.eq_ignore_ascii_case("mailto:")).and_then(|_| self.value.get(7..));
        [mailto, self.param("EMAIL")].into_iter().flatten().any(|who| addresses.iter().any(|a| a.eq_ignore_ascii_case(who)))
    }
    /// What it says but for the parameter `name`.
    fn without(&self, name: &str) -> (&str, Vec<&(String, String)>, &str) {
        (&self.name, self.params.iter().filter(|(n, _)| n != name).collect(), &self.value)
    }
}

/// The document's lines, read as the client's own editor reads them ([`document::lines`]).
fn props(doc: &str) -> Option<Vec<Prop>> {
    let mut event = 0;
    let mut out = Vec::new();
    for line in document::lines(doc).ok()?.into_iter().filter(|line| !line.text.is_empty()) {
        let (head, value) = document::parts(&line.text).ok()?;
        let mut quoted = false;
        let mut head = head.split(|c: char| {
            quoted ^= c == '"';
            c == ';' && !quoted
        });
        let name = head.next()?.to_ascii_uppercase();
        let params = head.map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(n, v)| (n.to_ascii_uppercase(), v.to_owned())).collect();
        event += usize::from(name == "BEGIN" && value.eq_ignore_ascii_case("VEVENT"));
        out.push(Prop { event, span: line.span, name, params, value: value.to_owned() });
    }
    Some(out)
}

/// What a `PUT` over a meeting somebody else organizes comes to: `None` goes on, with the answers
/// it makes the server send noted (none when nobody invited is the calendar's owner: it is then a
/// document like any other, section 3.1); a change of anything but the owner's own answer is refused
/// (`allowed-attendee-scheduling-object-change`, RFC 6638 section 3.2.4.4).
pub(super) fn put(s: &mut State, index: usize, name: &str, data: &mut String) -> Option<HttpResponse> {
    if !s.scheduling {
        return None;
    }
    let old = s.colls.get(index)?.members.get(name)?.body.clone();
    let theirs = s.colls.get(index).is_some_and(|c| s.colleagues.contains(&c.name));
    let addresses = if theirs { vec![COLLEAGUES_ADDRESS.to_owned()] } else { s.addresses.clone() };
    let refused = || Some(error_body(403, "c:allowed-attendee-scheduling-object-change"));
    let before = props(&old)?;
    let Some(after) = props(data.as_str()) else { return refused() };
    let organizers = || before.iter().filter(|p| p.name == "ORGANIZER");
    if !organizers().any(|p| !p.is(&addresses)) || !before.iter().any(|p| p.name == "ATTENDEE" && p.is(&addresses)) {
        return None;
    }
    if before.len() != after.len() {
        return refused();
    }
    let mut replies = Vec::new();
    for (was, is) in before.iter().zip(&after) {
        if was.without("") == is.without("") {
            continue;
        }
        if was.name != "ATTENDEE" || !was.is(&addresses) || was.without("PARTSTAT") != is.without("PARTSTAT") {
            return refused();
        }
        let day = after.iter().find(|p| p.event == is.event && p.name == "RECURRENCE-ID").map(|p| p.value.clone());
        replies.push(Reply { name: name.into(), partstat: is.param("PARTSTAT").unwrap_or_default().into(), day });
    }
    if organizers().all(|p| p.param("SCHEDULE-AGENT").is_none_or(|agent| agent.eq_ignore_ascii_case("SERVER"))) {
        if let Some(status) = s.schedule_status.as_ref().filter(|_| !replies.is_empty()) {
            for p in after.iter().rev().filter(|p| p.name == "ORGANIZER") {
                let (name, params, value) = p.without("SCHEDULE-STATUS");
                let params: String = params.iter().map(|(n, v)| format!(";{n}={v}")).collect();
                data.replace_range(p.span.clone(), &format!("{name};SCHEDULE-STATUS=\"{status}\"{params}:{value}\r\n"));
            }
        }
        s.replies.extend(replies);
    }
    None
}

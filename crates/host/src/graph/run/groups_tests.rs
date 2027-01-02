// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calendars of Microsoft 365 groups in a calendar job (#2353), played against the stand-in
//! for Microsoft Graph with renewals that ask nobody: a group's address is found to be one where a
//! person's is asked, and only then is a token for groups asked for; the group's calendar comes
//! with the list, with its id, and its events remind nobody; a known group is read at the group
//! and never at its address; without the permission it waits, said as such. A member with a token
//! that may change groups changes its events, which go up after the rest of the job's changes and
//! before the group's calendar comes down (#2353); without that token (an administrator's
//! consent, or a step of the sign-in the organisation asks for), not a member, or while that
//! can't be asked, the calendar is read-only and its changes wait in the mailbox, as those of any
//! calendar whose rights shrank do; one the group refuses is denied. Nothing here leaves this
//! machine; every address is invented.

use std::cell::Cell;

use mailcraft_engine::Session;
use mailcraft_engine::sync_driver::CalendarPlan;
use mailcraft_model::remote::{CalendarAsk, EventChangeKind, EventFields, EventOp, EventResult, EventTime, EventsUpload, OpenedWhy, opened_id};
use mailcraft_model::sync::Tokens;
use mailcraft_model::{Account, AccountKind, Id, OAuth, OpenedCalendar, Rights};
use mailcraft_net::NetError;
use mailcraft_net::graph::standin::{Access, StandIn, TOKEN};
use mailcraft_net::oauth::{Endpoints, GraphTokens};
use serde_json::json;

use super::groups::RenewGroups;
use crate::calendar_job::{CalendarAuth, CalendarJobs, CalendarPolled, take_answer};
use crate::graph::{GraphRequest, GraphResult, graph_in_with};

const OWNER: &str = "ada@example.org";
const TEAM: &str = "team@example.org";

fn granted() -> Result<GraphTokens, NetError> {
    let tokens = Tokens {
        access: TOKEN.into(),
        refresh: "ref-2".into(),
        expires_at: mailcraft_time::now() + 3_600,
        email: OWNER.into(),
        ..Default::default()
    };
    Ok(GraphTokens { tokens, extras_missing: false, covers_favorites: false })
}

fn not_consented() -> Result<GraphTokens, NetError> {
    Err(NetError::ConsentNeeded("AADSTS65001".into()))
}

fn stand_in() -> StandIn {
    let server = StandIn::start().unwrap();
    server.state().owner = OWNER.into();
    server
}

fn request(opened: Vec<OpenedCalendar>, directory: bool, asks: Vec<CalendarAsk>) -> GraphRequest {
    let account = Account { id: 4, kind: AccountKind::Microsoft, email: OWNER.into(), opened_calendars: opened, ..Default::default() };
    let now = mailcraft_time::now();
    GraphRequest {
        account,
        oauth: OAuth { client_id: "app".into(), ..Default::default() },
        refresh: "refresh".into(),
        access: TOKEN.into(),
        outbox: Vec::new(),
        directory,
        calendar: Some((now - 86_400, now + 7 * 86_400)),
        changes: None,
        asks,
        settings: false,
        favorites: false,
        favorites_scopes: false,
        mail: None,
        mail_pieces: None,
        cancel: Default::default(),
        signer: None,
        contacts: None,
    }
}

fn opened(address: &str, group: &str) -> OpenedCalendar {
    OpenedCalendar { address: address.into(), name: address.into(), ticked: true, group: group.into(), ..Default::default() }
}

/// What the stand-in was asked at `path` (joined with `/`, without the version).
fn asked_at(server: &StandIn, start: &str) -> usize {
    server.state().requests.iter().filter(|asked| asked.path.get(1..).is_some_and(|rest| rest.join("/").starts_with(start))).count()
}

fn group_calendar(result: &GraphResult) -> Option<mailcraft_model::remote::RemoteCalendar> {
    result.calendars.as_ref()?.calendars.iter().find(|calendar| calendar.id == opened_id(TEAM)).cloned()
}

#[test]
fn a_groups_address_opened_for_the_first_time_is_read_at_the_group_with_its_own_token() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    server.state().add_group_event(TEAM, "Sam: Off", mailcraft_time::now() + 3_600);
    let groups_asked = Cell::new(0);
    let renew_groups = |_: &OAuth, _: &str, write: bool| {
        groups_asked.set(groups_asked.get() + 1);
        assert!(write, "with the list, one that may change groups is asked for first");
        granted()
    };
    let result = graph_in_with(request(vec![opened(TEAM, "")], true, Vec::new()), "UTC", &|_, _| granted(), &renew_groups);
    assert_eq!(groups_asked.get(), 1, "a token for groups is asked for once");
    let calendar = group_calendar(&result).expect("the group's calendar is in the list");
    // A member, with a token that may change groups: hers to change (#2353).
    assert_eq!((calendar.rights, calendar.group_id.as_str(), calendar.name.as_str()), (Rights::Edit, id.as_str(), "Team"));
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(result.calendars.as_ref().unwrap().refused.is_empty(), "no refusal stays for it");
    let events: Vec<_> = result.more_events.iter().filter(|download| download.calendar == opened_id(TEAM)).flat_map(|d| d.events.iter()).collect();
    assert_eq!(events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Sam: Off"]);
    assert!(events.iter().all(|event| event.reminder_minutes.is_none()));
    // Asked at the address once (that is how it is found to be a group's), then at the group.
    assert_eq!(asked_at(&server, &format!("users/{TEAM}")), 1);
    assert!(asked_at(&server, &format!("groups/{id}/calendar/calendarView")) >= 1);
}

#[test]
fn without_the_permission_to_read_groups_the_groups_calendar_waits_and_nothing_of_it_is_asked() {
    let server = stand_in();
    let _route = server.route();
    server.state().add_group(TEAM, "Team", true);
    let result = graph_in_with(request(vec![opened(TEAM, "")], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _, _| not_consented());
    let refused = &result.calendars.as_ref().unwrap().refused;
    assert_eq!(refused.len(), 1);
    assert_eq!((refused[0].address.as_str(), refused[0].why), (TEAM, OpenedWhy::GroupPermission));
    assert!(group_calendar(&result).is_none());
    assert_eq!(asked_at(&server, "groups"), 0);
}

#[test]
fn a_known_group_is_read_at_the_group_and_never_at_its_address() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    server.state().add_group_event(TEAM, "Sam: Off", mailcraft_time::now() + 3_600);
    // (A job that isn't the list's: the ticked group's calendar is asked for by the mailbox.)
    let asks = vec![CalendarAsk { calendar: opened_id(TEAM), series: Vec::new() }];
    let people_asked = Cell::new(0);
    let renew_people = |_: &OAuth, _: &str| {
        people_asked.set(people_asked.get() + 1);
        granted()
    };
    let result = graph_in_with(request(vec![opened(TEAM, &id)], false, asks), "UTC", &renew_people, &|_, _, _| granted());
    assert_eq!(people_asked.get(), 0, "no token for other people's calendars: there are none");
    assert_eq!(asked_at(&server, "users"), 0, "never at the group's address");
    assert!(result.more_events.iter().any(|download| download.calendar == opened_id(TEAM) && !download.events.is_empty()));
}

#[test]
fn a_distribution_lists_address_stays_refused_as_a_group_without_a_calendar() {
    let server = stand_in();
    let _route = server.route();
    server.state().add_group("list@example.org", "List", false);
    let result = graph_in_with(request(vec![opened("list@example.org", "")], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _, _| granted());
    let refused = &result.calendars.as_ref().unwrap().refused;
    assert_eq!(refused.iter().map(|r| r.why).collect::<Vec<_>>(), [OpenedWhy::IsGroup]);
    assert_eq!(asked_at(&server, "groups/"), 0, "no group's calendar is asked for");
}

#[test]
fn people_alone_ask_for_no_token_to_read_groups() {
    let server = stand_in();
    let _route = server.route();
    server.state().add_person("lee@example.org", "Lee", Access::Read);
    let never = |_: &OAuth, _: &str, _: bool| -> Result<GraphTokens, NetError> { panic!("no token to read groups is wanted") };
    let result = graph_in_with(request(vec![opened("lee@example.org", "")], true, Vec::new()), "UTC", &|_, _| granted(), &never);
    assert!(result.calendars.as_ref().unwrap().calendars.iter().any(|calendar| calendar.id == opened_id("lee@example.org")));
}

#[test]
fn a_known_group_that_isnt_ticked_asks_for_no_token_outside_the_list() {
    let server = stand_in();
    let _route = server.route();
    let never = |_: &OAuth, _: &str, _: bool| -> Result<GraphTokens, NetError> { panic!("no token to read groups is wanted") };
    graph_in_with(request(vec![opened(TEAM, "00000000-0000-4000-8000-000000000001")], false, Vec::new()), "UTC", &|_, _| granted(), &never);
}

#[test]
fn a_refused_token_for_groups_leaves_the_jobs_own_and_the_group_waits_unread() {
    let server = stand_in();
    let _route = server.route();
    server.state().add_group(TEAM, "Team", true);
    let other = || granted().map(|got| GraphTokens { tokens: Tokens { access: "not-the-stand-ins".into(), ..got.tokens }, ..got });
    let result = graph_in_with(request(vec![opened(TEAM, "")], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _, _| other());
    assert!(!result.token_refused, "the job's own token stands");
    let refused = &result.calendars.as_ref().unwrap().refused;
    assert_eq!(refused.iter().map(|r| r.why).collect::<Vec<_>>(), [OpenedWhy::Unreachable], "not said to be a group without a calendar");
}

#[test]
fn the_groups_renewed_refresh_token_goes_back_without_their_access_token() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let asks = vec![CalendarAsk { calendar: opened_id(TEAM), series: Vec::new() }];
    let renewed = || granted().map(|got| GraphTokens { tokens: Tokens { refresh: "ref-groups".into(), ..got.tokens }, ..got });
    // A job that used the token it was handed: the groups' refresh token alone comes back.
    let result = graph_in_with(request(vec![opened(TEAM, &id)], false, asks.clone()), "UTC", &|_, _| granted(), &|_, _, _| renewed());
    let tokens = result.tokens.expect("the newest refresh token comes back");
    assert_eq!((tokens.refresh.as_str(), tokens.access.as_str()), ("ref-groups", ""), "never the groups' access token as the job's");
    // A job that got tokens of its own keeps them, with the groups' newer refresh token.
    let own = || granted().map(|got| GraphTokens { tokens: Tokens { expires_at: 7, ..got.tokens }, ..got });
    let people = opened("lee@example.org", "");
    server.state().add_person("lee@example.org", "Lee", Access::Read);
    let result = graph_in_with(request(vec![people, opened(TEAM, &id)], true, asks), "UTC", &|_, _| own(), &|_, _, _| renewed());
    let tokens = result.tokens.expect("the job's own tokens");
    assert_eq!((tokens.refresh.as_str(), tokens.expires_at), ("ref-groups", 7));
}

#[test]
fn an_address_found_to_be_a_groups_is_not_said_to_have_no_calendar_when_it_was_never_looked_up() {
    let mut request = request(Vec::new(), true, Vec::new());
    let ask = super::groups::GroupsAsk::take(&mut request, "UTC");
    let refused = vec![mailcraft_model::remote::OpenedRefusal { address: TEAM.into(), why: OpenedWhy::IsGroup }];
    let mut out = GraphResult {
        calendars: Some(mailcraft_model::remote::CalendarsDownload { refused, ..Default::default() }),
        token_refused: true,
        ..Default::default()
    };
    let never = |_: &OAuth, _: &str, _: bool| -> Result<GraphTokens, NetError> { panic!("no token to read groups is wanted") };
    assert!(super::groups::read_groups(&mut out, ask, &never).is_none());
    let refused = &out.calendars.unwrap().refused;
    assert_eq!(refused.iter().map(|r| r.why).collect::<Vec<_>>(), [OpenedWhy::Unreachable]);
}

#[test]
fn an_opened_groups_calendar_comes_down_before_the_accounts_own_when_they_fill_the_cap() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    server.state().add_group_event(TEAM, "Sam: Off", mailcraft_time::now() + 3_600);
    // As many calendars of the account's own as may come down in one job, each with an event.
    for n in 0..20 {
        let calendar = server.state().add_calendar(&format!("Rota {n}"), true, false);
        server.state().add_event(&calendar, "Shift", mailcraft_time::now() + 7_200);
    }
    let result = graph_in_with(request(vec![opened(TEAM, &id)], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _, _| granted());
    assert!(result.more_events.iter().any(|download| download.calendar == opened_id(TEAM) && !download.events.is_empty()));
    assert_eq!(result.more_events.len(), 20, "within the same cap");
    // Room is kept before the account's own come down: no more than the cap are fetched at all.
    let fetched: std::collections::HashSet<String> = server
        .state()
        .requests
        .iter()
        .filter(|asked| asked.path.last().is_some_and(|last| last == "calendarView") && asked.path.join("/") != "v1.0/me/calendarView")
        .map(|asked| asked.path.join("/"))
        .collect();
    assert_eq!(fetched.len(), 20, "{fetched:?}");
}

/// A change of the group's calendar, made here: an appointment an hour from now.
fn new_event(title: &str) -> EventOp {
    let start = mailcraft_time::now() + 3_600;
    EventOp {
        kind: EventChangeKind::Create,
        event: 9,
        token: "0f3c1d2e-aaaa-4bbb-8ccc-000000000009".into(),
        calendar: opened_id(TEAM),
        fields: EventFields { title: Some(title.into()), time: Some(EventTime { start, end: start + 3_600, all_day: false }), ..Default::default() },
        ..Default::default()
    }
}

fn with_changes(mut ask: GraphRequest, ops: Vec<EventOp>) -> GraphRequest {
    ask.changes = Some(EventsUpload { account: 4, email: OWNER.into(), ops, ..Default::default() });
    ask
}

#[test]
fn a_change_to_a_groups_calendar_goes_up_at_the_group_before_it_comes_down() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let asks = vec![CalendarAsk { calendar: opened_id(TEAM), series: Vec::new() }];
    let ask = with_changes(request(vec![opened(TEAM, &id)], false, asks), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, write| if write { granted() } else { not_consented() });
    let outcomes = &result.uploaded.as_ref().expect("the change was answered").outcomes;
    assert_eq!(outcomes.iter().map(|o| o.result).collect::<Vec<_>>(), [EventResult::Done], "{outcomes:?}");
    let posted: Vec<String> = server.state().requests.iter().filter(|a| a.method == "POST").map(|a| a.path.join("/")).collect();
    // Whether the owner is in the group, asked before anything is written to it.
    assert_eq!(posted, ["v1.0/me/checkMemberGroups".to_string(), format!("v1.0/groups/{id}/events")]);
    // What came down is what the group has after it.
    let events: Vec<_> = result.more_events.iter().filter(|download| download.calendar == opened_id(TEAM)).flat_map(|d| d.events.iter()).collect();
    assert_eq!(events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Rota"]);
}

/// What a job answered of the changes it was given, in order.
fn results(result: &GraphResult) -> Vec<EventResult> {
    result.uploaded.as_ref().map(|uploaded| uploaded.outcomes.iter().map(|o| o.result).collect()).unwrap_or_default()
}

/// A session's calendar job with the list of calendars and whatever changes wait for `account`,
/// played against the stand-in with `renew_groups` and taken in by the engine at `at`
/// (milliseconds) as a window does. What the job answered.
fn run_job(s: &mut Session, account: Id, renew_groups: RenewGroups<'_>, at: f64) -> GraphResult {
    let now = s.now();
    let changes = mailcraft_engine::cmd::remote::event_upload(s, account).ok().filter(|upload| !upload.ops.is_empty());
    let plan = CalendarPlan {
        account,
        push: changes.is_some(),
        changes,
        directory: true,
        settings: false,
        window: (now - 86_400, now + 7 * 86_400),
        around: false,
    };
    let auth = CalendarAuth {
        oauth: OAuth { client_id: "app".into(), ..Default::default() },
        refresh: "refresh".into(),
        access: TOKEN.into(),
        favorites: false,
    };
    let mut jobs = CalendarJobs::default();
    let started = jobs.start(s, &plan, auth, at, |request| {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = tx.send(graph_in_with(request, "UTC", &|_, _| granted(), renew_groups));
        Some(rx)
    });
    assert!(started);
    let CalendarPolled::Answer(answer) = jobs.poll(s) else { panic!("the job answered") };
    take_answer(s, &answer, !answer.result.errors.is_empty(), at + 1_000.0);
    answer.result
}

/// The changes of a group's calendar that can't be sent now wait in the mailbox (#2353), as those
/// of any calendar whose rights shrank: a job lists the group's calendar as one its member may
/// change, three changes are made of it here (an appointment made, one of the group's renamed,
/// another deleted), `meanwhile` changes the server, and a job whose token for groups comes from
/// `renew_groups` takes the changes up. Each is still waiting afterwards, nothing of them went up,
/// and the calendar is as the owner left it: nothing moved to a calendar of this computer's own,
/// put back or brought back. The session, the account, the group's calendar and what the job
/// answered.
fn changes_wait(meanwhile: impl FnOnce(&StandIn), renew_groups: RenewGroups<'_>) -> (Session, Id, Id, GraphResult) {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let now = mailcraft_time::now();
    server.state().add_group_event(TEAM, "Rota", now + 3_600);
    server.state().add_group_event(TEAM, "Drill", now + 7_200);
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), now, 0);
    let added = s.run("account.add", &json!({"email": OWNER, "kind": "microsoft", "tenant": "organizations"})).unwrap();
    let account = added["id"].as_u64().unwrap();
    s.run("calendar.openShared", &json!({"address": TEAM})).unwrap();
    run_job(&mut s, account, &|_, _, _| granted(), 1_000.0);
    let team = s.mailbox.calendars.iter().find(|c| c.name == "Team").map(|c| c.id).expect("the group's calendar is listed");
    assert!(s.mailbox.calendar(team).is_some_and(|c| c.can_edit()), "its member may change it");
    let titled = |s: &Session, title: &str| s.mailbox.events.values().find(|e| e.title == title).map(|e| (e.id, e.calendar));
    let (rota, drill) = (titled(&s, "Rota").expect("the group's events came down").0, titled(&s, "Drill").expect("both").0);
    s.run("calendar.new", &json!({"title": "Sam: Off", "start": "2030-01-15T09:00", "calendar": team})).unwrap();
    s.run("calendar.edit", &json!({"id": rota, "title": "Rota (late)"})).unwrap();
    s.run("calendar.delete", &json!({"id": drill})).unwrap();
    let kinds = |s: &Session| s.mailbox.event_changes.iter().map(|change| change.kind).collect::<Vec<_>>();
    let waiting = kinds(&s);
    assert_eq!(waiting.len(), 3, "{waiting:?}");
    meanwhile(&server);
    let before = server.state().requests.len();
    let result = run_job(&mut s, account, renew_groups, 10_000.0);
    assert_eq!(results(&result).len(), 3, "each said why: {:?}", result.uploaded);
    assert!(!results(&result).contains(&EventResult::Refused), "none given up: {:?}", result.uploaded);
    let written: Vec<String> =
        server.state().requests.iter().skip(before).filter(|a| a.method != "GET").map(|a| format!("{} {}", a.method, a.path.join("/"))).collect();
    assert!(written.iter().all(|line| !line.contains(&format!("groups/{id}"))), "nothing of them went up: {written:?}");
    assert_eq!(kinds(&s), waiting, "every change still waits");
    assert_eq!(titled(&s, "Sam: Off").map(|(_, calendar)| calendar), Some(team), "not moved off the group's calendar");
    assert_eq!(titled(&s, "Rota (late)").map(|(_, calendar)| calendar), Some(team), "kept as changed, where it was");
    assert!(titled(&s, "Rota").is_none(), "not put back");
    assert!(titled(&s, "Drill").is_none(), "not brought back");
    (s, account, team, result)
}

/// The group's calendar is read only now, and the mailbox holds its three changes for want of
/// rights, to be sent when it may be changed again.
fn held_for_rights(s: &Session, account: Id, team: Id) {
    assert!(s.mailbox.calendar(team).is_some_and(|c| !c.can_edit()), "read only for now");
    assert_eq!(mailcraft_engine::cmd::remote::held_for_rights(&s.mailbox, account), [(team, "Team".to_string(), 3)]);
}

#[test]
fn without_the_permission_to_change_groups_the_calendar_is_read_only_and_its_changes_wait() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let asked = std::cell::RefCell::new(Vec::new());
    let renew_groups = |_: &OAuth, _: &str, write: bool| {
        asked.borrow_mut().push(write);
        if write { not_consented() } else { granted() }
    };
    let ask = with_changes(request(vec![opened(TEAM, &id)], true, Vec::new()), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &renew_groups);
    assert_eq!(*asked.borrow(), [true, false], "to change, then to read");
    assert_eq!(group_calendar(&result).map(|calendar| calendar.rights), Some(Rights::Read));
    // Failed, not refused: the administrator may allow it yet, and a refusal would be given up.
    let outcomes = &result.uploaded.as_ref().expect("the change was answered").outcomes;
    assert_eq!(results(&result), [EventResult::Failed]);
    assert!(outcomes[0].error.contains("Group.ReadWrite.All"), "{}", outcomes[0].error);
    assert!(server.state().requests.iter().all(|a| a.method == "GET"), "nothing was written");
    assert_eq!(asked_at(&server, "me/checkMemberGroups"), 0, "membership tells nothing without the permission");
    assert!(result.errors.is_empty(), "a refusal of consent is no passing failure: {:?}", result.errors);
    // Taken in: the changes wait, held for want of rights.
    let (s, account, team, _) = changes_wait(|_| {}, &|_, _, write| if write { not_consented() } else { granted() });
    held_for_rights(&s, account, team);
    // Nor reading groups allowed: they wait all the same, said why, and are tried again later.
    let ask = with_changes(request(vec![opened(TEAM, &id)], false, Vec::new()), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| not_consented());
    assert_eq!(results(&result), [EventResult::Failed]);
    let (s, _, _, _) = changes_wait(|_| {}, &|_, _, _| not_consented());
    assert!(s.mailbox.event_changes.iter().all(|change| change.retry_at > s.now() && change.error.contains("Group.ReadWrite.All")));
}

/// A refusal of the token endpoint for a step of the sign-in the organisation asks for (a second
/// factor, Conditional Access), as Microsoft words it.
const STEP_UP: &str = r#"{"error":"interaction_required","error_description":"AADSTS50076: Due to a configuration change made by your administrator, or because you moved to a new location, you must use multi-factor authentication to access '00000003-0000-0000-c000-000000000000'.","error_codes":[50076],"suberror":"basic_action"}"#;

/// A token endpoint on this machine that answers one request with `400` and `body`: the endpoints
/// that ask it, and, joined, the request it was sent.
fn token_endpoint_refusing(body: &'static str) -> (Endpoints, std::thread::JoinHandle<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        // (The whole request: its head, then as many body bytes as it says.)
        let mut seen: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            let text = String::from_utf8_lossy(&seen).into_owned();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                    .unwrap_or(0);
                if seen.len() >= end + 4 + length {
                    break;
                }
            }
            match conn.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => seen.extend_from_slice(&chunk[..n]),
            }
        }
        let reply = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        conn.write_all(reply.as_bytes()).unwrap();
        String::from_utf8_lossy(&seen).into_owned()
    });
    let endpoints = Endpoints {
        authorize: "http://127.0.0.1:9/authorize".into(),
        token: format!("http://127.0.0.1:{port}/token"),
        scope: String::new(),
        consent: String::new(),
        fewer: String::new(),
        lesser: String::new(),
    };
    (endpoints, server)
}

#[test]
fn a_step_of_the_sign_in_the_organisation_asks_for_leaves_a_groups_changes_waiting() {
    let (endpoints, endpoint) = token_endpoint_refusing(STEP_UP);
    // The token that may change groups is asked of the token endpoint, which wants a second
    // factor first; the one that reads them is had.
    let renew_groups = |oauth: &OAuth, refresh: &str, write: bool| match write {
        true => mailcraft_net::oauth::refresh_graph_group_calendars_at(&endpoints, oauth, refresh, true),
        false => granted(),
    };
    let (s, account, team, result) = changes_wait(|_| {}, &renew_groups);
    assert!(endpoint.join().unwrap().contains("Group.ReadWrite.All"), "the token that may change groups was asked for");
    assert_eq!(results(&result), [EventResult::Failed; 3]);
    held_for_rights(&s, account, team);
}

#[test]
fn a_groups_calendar_is_read_only_to_somebody_who_isnt_a_member_and_their_changes_wait() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    if let Some(group) = server.state().person(TEAM) {
        group.member = false;
    }
    let result = graph_in_with(request(vec![opened(TEAM, &id)], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _, _| granted());
    assert_eq!(group_calendar(&result).map(|calendar| calendar.rights), Some(Rights::Read));
    assert_eq!(asked_at(&server, "me/checkMemberGroups"), 1);
    // And a change to it waits without being sent: he may be made a member yet.
    let ask = with_changes(request(vec![opened(TEAM, &id)], false, Vec::new()), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| granted());
    assert_eq!(results(&result), [EventResult::Failed]);
    assert_eq!(asked_at(&server, &format!("groups/{id}/events")), 0);
    // Taken in, by somebody who was a member when he made them: they wait, held for want of rights.
    let no_longer = |server: &StandIn| {
        if let Some(group) = server.state().person(TEAM) {
            group.member = false;
        }
    };
    let (s, account, team, _) = changes_wait(no_longer, &|_, _, _| granted());
    held_for_rights(&s, account, team);
}

#[test]
fn a_change_the_group_refuses_is_denied_not_refused() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    // (Graph's 403 to a member with a token that may change groups: the mailbox keeps it once.)
    server.state().groups_read_only = true;
    let ask = with_changes(request(vec![opened(TEAM, &id)], false, Vec::new()), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| granted());
    assert_eq!(results(&result), [EventResult::Denied]);
}

#[test]
fn a_groups_changes_wait_unanswered_when_the_jobs_own_sign_in_lacks_consent() {
    let mut request = with_changes(request(vec![opened(TEAM, "00000000-0000-4000-8000-000000000001")], true, Vec::new()), vec![new_event("Rota")]);
    let ask = super::groups::GroupsAsk::take(&mut request, "UTC");
    let mut out = GraphResult { consent_needed: true, ..Default::default() };
    let never = |_: &OAuth, _: &str, _: bool| -> Result<GraphTokens, NetError> { panic!("no token for groups is wanted") };
    assert!(super::groups::read_groups(&mut out, ask, &never).is_none());
    assert!(results(&out).is_empty(), "neither sent nor answered: {:?}", out.uploaded);
}

#[test]
fn a_job_with_changes_to_its_own_calendar_and_a_groups_sends_each_where_it_belongs() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let own = EventOp { calendar: String::new(), token: "0f3c1d2e-aaaa-4bbb-8ccc-000000000019".into(), event: 8, ..new_event("Dentist") };
    // A job that brings nothing down: the changes go up all the same.
    let ask = with_changes(GraphRequest { calendar: None, ..request(vec![opened(TEAM, &id)], false, Vec::new()) }, vec![own, new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| granted());
    let outcomes = &result.uploaded.as_ref().expect("both were answered").outcomes;
    let done: Vec<(u64, EventResult)> = outcomes.iter().map(|o| (o.op.event, o.result)).collect();
    assert_eq!(done, [(8, EventResult::Done), (9, EventResult::Done)], "{outcomes:?}");
    assert_eq!(asked_at(&server, &format!("groups/{id}/events")), 1);
    assert_eq!(asked_at(&server, "me/events"), 1);
}

/// A reminder dismissed here (#2860) stays with the job's own changes when a group's are taken off
/// them, also when nothing else of the owner's own calendar goes up.
#[test]
fn a_dismissal_beside_a_groups_change_goes_to_the_owners_own_event() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let main = server.state().main_calendar();
    let own = server.state().add_event(&main, "Dentist", mailcraft_time::now() + 3_600);
    let mut ask = with_changes(GraphRequest { calendar: None, ..request(vec![opened(TEAM, &id)], false, Vec::new()) }, vec![new_event("Rota")]);
    let dismissal =
        mailcraft_model::remote_reminders::ReminderAction { account: 4, remote: own.clone(), at: mailcraft_time::now(), ..Default::default() };
    ask.changes.as_mut().unwrap().reminders.push(dismissal);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| granted());
    let uploaded = result.uploaded.as_ref().expect("both were answered");
    assert_eq!(uploaded.reminders.iter().map(|o| o.result).collect::<Vec<_>>(), [EventResult::Done], "{:?}", uploaded.reminders);
    assert_eq!(results(&result), [EventResult::Done]);
    assert_eq!(server.state().reminders, [format!("dismiss:{own}")]);
    assert_eq!(asked_at(&server, &format!("groups/{id}/events")), 1);
}

/// CodeRabbit on #2863: when Graph asks for a pause at a reminder, a group's change waits for the
/// next job as well, unanswered: nothing of the group is asked after it.
/// A job with a change to a group's calendar and a dismissal that Graph answers by asking for a
/// pause, with the list of calendars or without: what came of it, which tokens were asked for the
/// groups (to change them or not), and how often membership was asked. The change is never sent
/// nor answered.
fn paused_at_a_reminder(directory: bool, answer: &dyn Fn() -> Result<GraphTokens, NetError>) -> (GraphResult, Vec<bool>, usize) {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let main = server.state().main_calendar();
    let own = server.state().add_event(&main, "Dentist", mailcraft_time::now() + 3_600);
    server.state().fail_next.push(("POST /v1.0/me/events/*/dismissReminder".into(), 429, "TooManyRequests".into()));
    let ask = request(vec![opened(TEAM, &id)], directory, Vec::new());
    let mut ask = with_changes(GraphRequest { calendar: ask.calendar.filter(|_| directory), ..ask }, vec![new_event("Rota")]);
    let dismissal =
        mailcraft_model::remote_reminders::ReminderAction { account: 4, remote: own.clone(), at: mailcraft_time::now(), ..Default::default() };
    ask.changes.as_mut().unwrap().reminders.push(dismissal);
    let renewals = std::cell::RefCell::new(Vec::new());
    let renew_groups = |_: &OAuth, _: &str, write: bool| {
        renewals.borrow_mut().push(write);
        answer()
    };
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &renew_groups);
    let uploaded = result.uploaded.as_ref().expect("the reminder was answered");
    assert_eq!(uploaded.reminders.iter().map(|o| o.result).collect::<Vec<_>>(), [EventResult::Failed], "{:?}", uploaded.reminders);
    assert!(uploaded.paused && uploaded.outcomes.is_empty(), "the group's change waits, unanswered: {:?}", uploaded.outcomes);
    let sent = |a: &&mailcraft_net::graph::standin::Asked| a.method != "GET" && a.path.join("/").contains(&format!("groups/{id}"));
    assert_eq!(server.state().requests.iter().filter(sent).count(), 0, "nothing of it went up");
    let members = asked_at(&server, "me/checkMemberGroups");
    (result, renewals.into_inner(), members)
}

#[test]
fn a_pause_asked_for_at_a_reminder_holds_a_groups_change_too() {
    // Nothing of the groups to read: nothing is asked for their sake, not even a token.
    let (_, renewals, members) = paused_at_a_reminder(false, &granted);
    assert_eq!((renewals, members), (Vec::new(), 0));
    // With the list, the groups are read as the job's own calendars are, and the change waits.
    let (result, _, _) = paused_at_a_reminder(true, &granted);
    assert!(group_calendar(&result).is_some(), "the group's calendar is on the list");
    // Neither reading nor changing groups allowed: that says nothing of a change nobody sent.
    let (result, renewals, members) = paused_at_a_reminder(true, &not_consented);
    assert_eq!((renewals, members), (vec![true, false], 0));
    let refused = &result.calendars.as_ref().unwrap().refused;
    assert_eq!(refused.iter().map(|r| r.why).collect::<Vec<_>>(), [OpenedWhy::GroupPermission]);
}

#[test]
fn a_change_to_a_groups_calendar_waits_when_membership_couldnt_be_asked() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    server.state().fail_next.push(("POST".into(), 503, "ServiceUnavailable".into()));
    let ask = with_changes(request(vec![opened(TEAM, &id)], false, Vec::new()), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| granted());
    assert!(result.errors.is_empty(), "said once, by the change held: {:?}", result.errors);
    assert_eq!(results(&result), [EventResult::Failed]);
    assert_eq!(asked_at(&server, &format!("groups/{id}/events")), 0);
    // Taken in: they wait, held while the calendar is read only for now.
    let unasked = |server: &StandIn| server.state().fail_next.push(("POST /v1.0/me/checkMemberGroups".into(), 503, "ServiceUnavailable".into()));
    let (s, account, team, _) = changes_wait(unasked, &|_, _, _| granted());
    held_for_rights(&s, account, team);
}

#[test]
fn a_token_to_change_groups_that_cant_be_had_now_leaves_reading_and_the_changes_wait() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let renew_groups = |_: &OAuth, _: &str, write: bool| if write { Err(NetError::Config("no answer".into())) } else { granted() };
    let ask = with_changes(request(vec![opened(TEAM, &id)], true, Vec::new()), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &renew_groups);
    assert_eq!(group_calendar(&result).map(|calendar| calendar.rights), Some(Rights::Read), "read, and not to be changed now");
    assert!(result.errors.iter().any(|e| e.contains("change groups' calendars just now")), "{:?}", result.errors);
    assert!(result.uploaded.is_none_or(|u| u.outcomes.is_empty()), "the change is neither sent nor answered");
    assert!(server.state().requests.iter().all(|a| a.method == "GET"));
}

#[test]
fn a_token_to_change_groups_that_cant_be_had_now_and_none_to_read_them_leaves_the_changes_waiting() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let renew_groups = |_: &OAuth, _: &str, write: bool| if write { Err(NetError::Config("no answer".into())) } else { not_consented() };
    let ask = with_changes(request(vec![opened(TEAM, &id)], true, Vec::new()), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &renew_groups);
    // No reading groups allowed says nothing of whether changing them is: tried again later.
    let refused = &result.calendars.as_ref().unwrap().refused;
    assert_eq!(refused.iter().map(|r| r.why).collect::<Vec<_>>(), [OpenedWhy::Unreachable]);
    assert!(result.uploaded.is_none_or(|u| u.outcomes.is_empty()), "the change is neither sent nor answered");
}

/// A job with the list of calendars and a change to each of two groups' calendars, the first of
/// which Graph answers with `status`: what the job said of each change (by its event: 9 is the
/// first group's, 7 the second's), how often the second group's events were written to, and the
/// groups' calendars it listed.
fn two_groups_the_first_answered(status: u16) -> (Vec<(u64, EventResult)>, usize, Vec<String>) {
    const CREW: &str = "crew@example.org";
    let server = stand_in();
    let _route = server.route();
    let team = server.state().add_group(TEAM, "Team", true);
    let crew = server.state().add_group(CREW, "Crew", true);
    server.state().fail_next.push((format!("POST /v1.0/groups/{team}/events"), status, "ServiceUnavailable".into()));
    let other = EventOp { calendar: opened_id(CREW), token: "0f3c1d2e-aaaa-4bbb-8ccc-000000000029".into(), event: 7, ..new_event("Drill") };
    let ask = with_changes(request(vec![opened(TEAM, &team), opened(CREW, &crew)], true, Vec::new()), vec![new_event("Rota"), other]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| granted());
    let said = result.uploaded.iter().flat_map(|uploaded| &uploaded.outcomes).map(|o| (o.op.event, o.result)).collect();
    let listed = result.calendars.iter().flat_map(|list| &list.calendars).filter(|c| !c.group_id.is_empty()).map(|c| c.name.clone()).collect();
    (said, asked_at(&server, &format!("groups/{crew}/events")), listed)
}

#[test]
fn a_change_that_fails_in_one_groups_calendar_holds_up_no_other_groups() {
    let (said, written, listed) = two_groups_the_first_answered(500);
    assert_eq!(said, [(9, EventResult::Failed), (7, EventResult::Done)]);
    assert_eq!(written, 1, "the second group's change went up");
    assert_eq!(listed, ["Team", "Crew"], "and both calendars came down");
}

#[test]
fn a_busy_server_or_a_refused_token_leaves_the_next_groups_changes_unsent() {
    for (status, first) in [(503, vec![(9, EventResult::Failed)]), (429, vec![(9, EventResult::Failed)]), (401, Vec::new())] {
        let (said, written, listed) = two_groups_the_first_answered(status);
        assert_eq!(said, first, "{status}");
        assert_eq!(written, 0, "{status}: the next group's change waits");
        assert!(listed.is_empty(), "{status}: nothing more is asked of the groups: {listed:?}");
    }
}

#[test]
fn an_answer_queued_for_a_groups_calendar_is_refused_and_never_sent() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    let answer = EventOp {
        kind: EventChangeKind::Respond,
        event: 7,
        remote: "e-planning".into(),
        response: mailcraft_model::Response::Accepted,
        calendar: opened_id(TEAM),
        ..Default::default()
    };
    let ask = with_changes(request(vec![opened(TEAM, &id)], false, Vec::new()), vec![answer, new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| granted());
    let outcomes = &result.uploaded.as_ref().expect("both were answered").outcomes;
    let done: Vec<(u64, EventResult)> = outcomes.iter().map(|o| (o.op.event, o.result)).collect();
    assert_eq!(done, [(7, EventResult::Refused), (9, EventResult::Done)], "{outcomes:?}");
    assert!(outcomes[0].error.contains("takes no answers"), "{}", outcomes[0].error);
    let answered = ["accept", "tentativelyAccept", "decline"];
    let sent: Vec<String> =
        server.state().requests.iter().map(|a| a.path.join("/")).filter(|path| answered.iter().any(|a| path.ends_with(a))).collect();
    assert!(sent.is_empty(), "{sent:?}");
}

#[test]
fn a_membership_that_couldnt_be_asked_in_a_job_with_the_list_says_so() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    server.state().fail_next.push(("POST /v1.0/me/checkMemberGroups".into(), 503, "ServiceUnavailable".into()));
    let result = graph_in_with(request(vec![opened(TEAM, &id)], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _, _| granted());
    assert_eq!(group_calendar(&result).map(|calendar| calendar.rights), Some(Rights::Read), "read only for now");
    assert!(result.errors.iter().any(|e| e.contains("member of the group couldn't be asked")), "{:?}", result.errors);
}

#[test]
fn a_groups_calendar_is_asked_nothing_more_after_graph_asks_for_a_pause() {
    let server = stand_in();
    let _route = server.route();
    let id = server.state().add_group(TEAM, "Team", true);
    server.state().fail_next.push((format!("POST /v1.0/groups/{id}/events"), 429, "TooManyRequests".into()));
    let ask = with_changes(request(vec![opened(TEAM, &id)], true, Vec::new()), vec![new_event("Rota")]);
    let result = graph_in_with(ask, "UTC", &|_, _| granted(), &|_, _, _| granted());
    let outcomes = &result.uploaded.as_ref().expect("the change was answered").outcomes;
    assert_eq!(outcomes.iter().map(|o| o.result).collect::<Vec<_>>(), [EventResult::Failed], "{outcomes:?}");
    let asked: Vec<String> = server.state().requests.iter().map(|a| format!("{} {}", a.method, a.path.join("/"))).collect();
    let paused = asked.iter().position(|a| *a == format!("POST v1.0/groups/{id}/events")).expect("the change went up");
    let after: Vec<&String> = asked.iter().skip(paused + 1).filter(|a| a.contains("/groups/")).collect();
    assert!(after.is_empty(), "nothing of the group after the pause: {after:?}");
    // Still on the list, read at the next job.
    assert!(group_calendar(&result).is_none());
    let refused = &result.calendars.as_ref().expect("the list came").refused;
    assert_eq!(refused.iter().map(|r| (r.address.as_str(), r.why)).collect::<Vec<_>>(), [(TEAM, OpenedWhy::Unreachable)]);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calendars of Microsoft 365 groups in a calendar job (#2353), played against the stand-in
//! for Microsoft Graph with renewals that ask nobody: a group's address is found to be one where a
//! person's is asked, and only then is a token that may read groups asked for; the group's calendar
//! comes with the list, read-only, with its id, and its events remind nobody; a known group is read
//! at the group and never at its address; without the permission it waits, said as such. Nothing
//! here leaves this machine; every address is invented.

use std::cell::Cell;

use mailcraft_model::remote::{CalendarAsk, OpenedWhy, opened_id};
use mailcraft_model::sync::Tokens;
use mailcraft_model::{Account, AccountKind, OAuth, OpenedCalendar, Rights};
use mailcraft_net::NetError;
use mailcraft_net::graph::standin::{Access, StandIn, TOKEN};
use mailcraft_net::oauth::GraphTokens;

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
    let renew_groups = |_: &OAuth, _: &str| {
        groups_asked.set(groups_asked.get() + 1);
        granted()
    };
    let result = graph_in_with(request(vec![opened(TEAM, "")], true, Vec::new()), "UTC", &|_, _| granted(), &renew_groups);
    assert_eq!(groups_asked.get(), 1, "a token that may read groups is asked for once");
    let calendar = group_calendar(&result).expect("the group's calendar is in the list");
    assert_eq!((calendar.rights, calendar.group_id.as_str(), calendar.name.as_str()), (Rights::Read, id.as_str(), "Team"));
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
    let result = graph_in_with(request(vec![opened(TEAM, "")], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _| not_consented());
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
    let result = graph_in_with(request(vec![opened(TEAM, &id)], false, asks), "UTC", &renew_people, &|_, _| granted());
    assert_eq!(people_asked.get(), 0, "no token for other people's calendars: there are none");
    assert_eq!(asked_at(&server, "users"), 0, "never at the group's address");
    assert!(result.more_events.iter().any(|download| download.calendar == opened_id(TEAM) && !download.events.is_empty()));
}

#[test]
fn a_distribution_lists_address_stays_refused_as_a_group_without_a_calendar() {
    let server = stand_in();
    let _route = server.route();
    server.state().add_group("list@example.org", "List", false);
    let result = graph_in_with(request(vec![opened("list@example.org", "")], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _| granted());
    let refused = &result.calendars.as_ref().unwrap().refused;
    assert_eq!(refused.iter().map(|r| r.why).collect::<Vec<_>>(), [OpenedWhy::IsGroup]);
    assert_eq!(asked_at(&server, "groups/"), 0, "no group's calendar is asked for");
}

#[test]
fn people_alone_ask_for_no_token_to_read_groups() {
    let server = stand_in();
    let _route = server.route();
    server.state().add_person("lee@example.org", "Lee", Access::Read);
    let never = |_: &OAuth, _: &str| -> Result<GraphTokens, NetError> { panic!("no token to read groups is wanted") };
    let result = graph_in_with(request(vec![opened("lee@example.org", "")], true, Vec::new()), "UTC", &|_, _| granted(), &never);
    assert!(result.calendars.as_ref().unwrap().calendars.iter().any(|calendar| calendar.id == opened_id("lee@example.org")));
}

#[test]
fn a_known_group_that_isnt_ticked_asks_for_no_token_outside_the_list() {
    let server = stand_in();
    let _route = server.route();
    let never = |_: &OAuth, _: &str| -> Result<GraphTokens, NetError> { panic!("no token to read groups is wanted") };
    graph_in_with(request(vec![opened(TEAM, "00000000-0000-4000-8000-000000000001")], false, Vec::new()), "UTC", &|_, _| granted(), &never);
}

#[test]
fn a_refused_token_for_groups_leaves_the_jobs_own_and_the_group_waits_unread() {
    let server = stand_in();
    let _route = server.route();
    server.state().add_group(TEAM, "Team", true);
    let other = || granted().map(|got| GraphTokens { tokens: Tokens { access: "not-the-stand-ins".into(), ..got.tokens }, ..got });
    let result = graph_in_with(request(vec![opened(TEAM, "")], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _| other());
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
    let result = graph_in_with(request(vec![opened(TEAM, &id)], false, asks.clone()), "UTC", &|_, _| granted(), &|_, _| renewed());
    let tokens = result.tokens.expect("the newest refresh token comes back");
    assert_eq!((tokens.refresh.as_str(), tokens.access.as_str()), ("ref-groups", ""), "never the groups' access token as the job's");
    // A job that got tokens of its own keeps them, with the groups' newer refresh token.
    let own = || granted().map(|got| GraphTokens { tokens: Tokens { expires_at: 7, ..got.tokens }, ..got });
    let people = opened("lee@example.org", "");
    server.state().add_person("lee@example.org", "Lee", Access::Read);
    let result = graph_in_with(request(vec![people, opened(TEAM, &id)], true, asks), "UTC", &|_, _| own(), &|_, _| renewed());
    let tokens = result.tokens.expect("the job's own tokens");
    assert_eq!((tokens.refresh.as_str(), tokens.expires_at), ("ref-groups", 7));
}

#[test]
fn an_address_found_to_be_a_groups_is_not_said_to_have_no_calendar_when_it_was_never_looked_up() {
    let mut request = request(Vec::new(), true, Vec::new());
    let ask = super::groups::GroupsAsk::take(&mut request);
    let refused = vec![mailcraft_model::remote::OpenedRefusal { address: TEAM.into(), why: OpenedWhy::IsGroup }];
    let mut out = GraphResult {
        calendars: Some(mailcraft_model::remote::CalendarsDownload { refused, ..Default::default() }),
        token_refused: true,
        ..Default::default()
    };
    let never = |_: &OAuth, _: &str| -> Result<GraphTokens, NetError> { panic!("no token to read groups is wanted") };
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
    let result = graph_in_with(request(vec![opened(TEAM, &id)], true, Vec::new()), "UTC", &|_, _| granted(), &|_, _| granted());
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

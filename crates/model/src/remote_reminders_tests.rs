// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A reminder's Dismiss and Snooze for its server (#2860): what is kept of one, and how it is cut
//! to size.

use proptest::prelude::*;

use super::*;

const NOW: Timestamp = 1_800_000_000;

fn dismissed(remote: &str) -> ReminderAction {
    ReminderAction { account: 3, remote: remote.into(), at: NOW, ..Default::default() }
}

#[test]
fn an_action_goes_through_a_mailbox_file_as_it_was() {
    let snoozed = ReminderAction {
        account: 3,
        action: ReminderDo::Snooze,
        series: "AAMkSeries=".into(),
        occurrence: NOW + 3_600,
        start: NOW + 5_400,
        until: NOW + 600,
        at: NOW,
        failures: 2,
        retry_at: NOW + 60,
        error: "busy".into(),
        ..Default::default()
    };
    let text = serde_json::to_string(&snoozed).unwrap();
    assert!(text.contains(r#""action":"snooze""#), "{text}");
    assert_eq!(serde_json::from_str::<ReminderAction>(&text).unwrap(), snoozed);
    // A dismissal says no more than it has.
    let text = serde_json::to_string(&dismissed("AAMkEvent=")).unwrap();
    assert_eq!(text, r#"{"account":3,"action":"dismiss","remote":"AAMkEvent=","at":1800000000}"#);
    // An answer, likewise.
    let outcome = ReminderOutcome { action: dismissed("AAMkEvent="), result: EventResult::Gone, status: 404, ..Default::default() };
    let text = serde_json::to_string(&outcome).unwrap();
    assert_eq!(serde_json::from_str::<ReminderOutcome>(&text).unwrap(), outcome);
}

#[test]
fn which_reminder_an_action_is_about() {
    let one = dismissed("AAMkEvent=");
    assert!(one.names_one() && !one.of_occurrence());
    let day = ReminderAction { account: 3, series: "AAMkSeries=".into(), occurrence: NOW, ..Default::default() };
    assert!(day.names_one() && day.of_occurrence());
    // A series without the time of its occurrence names no reminder, nor does nothing at all.
    assert!(!ReminderAction { occurrence: 0, ..day.clone() }.names_one());
    assert!(!ReminderAction::default().names_one());
    // The same reminder, whatever was done with it; the same action only when that is the same too.
    let snoozed = ReminderAction { action: ReminderDo::Snooze, until: NOW + 300, ..one.clone() };
    assert!(one.same_reminder(&snoozed) && !one.same_action(&snoozed));
    assert!(snoozed.same_action(&ReminderAction { failures: 3, ..snoozed.clone() }));
    let moved = ReminderAction { start: NOW + 3_600, ..one.clone() };
    assert!(one.same_reminder(&moved) && !one.same_action(&moved), "for another start");
    assert!(!one.same_reminder(&ReminderAction { account: 4, ..one.clone() }));
    assert!(!day.same_reminder(&ReminderAction { occurrence: NOW + 86_400, ..day.clone() }));
    // An occurrence the server named for itself since is the one known by its series till then.
    let named = ReminderAction { remote: "AAMkSeries-1=".into(), ..day.clone() };
    assert!(named.names_one() && !named.of_occurrence());
    assert!(named.same_reminder(&day) && day.same_reminder(&named) && named.same_reminder(&dismissed("AAMkSeries-1=")));
    assert!(!named.same_reminder(&one) && !named.same_reminder(&ReminderAction { account: 4, ..day.clone() }));
    // Two that name no reminder are not about the same one.
    assert!(!ReminderAction::default().same_reminder(&ReminderAction::default()));
}

/// CodeRabbit on #2863: what a mailbox file has is cut to size when it is read, so that a server's
/// answer, about the action as it was sent, is known for the one that waits.
#[test]
fn what_a_file_has_waiting_is_cut_to_size() {
    let mut mb = crate::Mailbox::with_local_account("Ann", "ann@example.org");
    mb.repair();
    mb.reminder_actions = vec![dismissed(" AAMkEvent= "), dismissed("AAMk Event\r\n"), dismissed("AAMkOther=")];
    assert!(mb.repair().iter().any(|said| said.contains("reminders waiting for their server")));
    assert_eq!(mb.reminder_actions, [dismissed("AAMkEvent="), dismissed("AAMkOther=")]);
    assert!(mb.repair().is_empty(), "and stays as it is");
    mb.reminder_actions = (0..MAX_REMINDER_ACTIONS + 5).map(|n| dismissed(&format!("AAMkEvent-{n}="))).collect();
    mb.repair();
    assert_eq!((mb.reminder_actions.len(), mb.reminder_actions[0].remote.as_str()), (MAX_REMINDER_ACTIONS, "AAMkEvent-5="), "the oldest give way");
}

#[test]
fn an_action_with_nothing_left_to_say_is_stale() {
    let one = dismissed("AAMkEvent=");
    assert!(!one.stale(NOW + 60));
    assert!(one.stale(NOW + MAX_REMINDER_AGE + 1), "two weeks on");
    assert!(ReminderAction { failures: MAX_REMINDER_TRIES, ..one.clone() }.stale(NOW));
    let snoozed = ReminderAction { action: ReminderDo::Snooze, until: NOW + 300, ..one };
    assert!(!snoozed.stale(NOW + 299));
    assert!(snoozed.stale(NOW + 300), "its time came: Outlook raises it again by itself");
}

#[test]
fn tidy_cuts_what_came_from_outside_to_size() {
    let mut odd = ReminderAction {
        account: 3,
        action: ReminderDo::Dismiss,
        remote: "AAMk Event\r\nX-Header: 1".into(),
        series: format!("AAMk{}", "x".repeat(5_000)),
        occurrence: NOW,
        until: NOW + 99,
        at: NOW,
        error: format!("no\n{}", "x".repeat(2_000)),
        ..Default::default()
    };
    odd.tidy();
    assert!(odd.remote.is_empty() && odd.series.is_empty() && odd.occurrence == 0, "{odd:?}");
    assert_eq!(odd.until, 0, "a Dismiss has no time to come again");
    assert!(!odd.error.contains('\n') && odd.error.chars().count() <= 300);
    // A Snooze is a week at most.
    let mut long = ReminderAction { action: ReminderDo::Snooze, until: NOW + 30 * 86_400, ..dismissed("AAMkEvent=") };
    long.tidy();
    assert_eq!(long.until, NOW + MAX_SNOOZE);
    let mut negative = ReminderAction { action: ReminderDo::Snooze, until: -5, ..dismissed("AAMkEvent=") };
    negative.tidy();
    assert_eq!(negative.until, 0);
}

proptest! {
    /// Whatever a file or a host says, tidying never panics and a second time changes nothing.
    #[test]
    fn tidy_is_safe_and_settles(
        remote in ".{0,80}",
        series in ".{0,80}",
        occurrence in any::<i64>(),
        start in any::<i64>(),
        until in any::<i64>(),
        at in any::<i64>(),
        snooze in any::<bool>(),
        error in ".{0,400}",
    ) {
        let action = if snooze { ReminderDo::Snooze } else { ReminderDo::Dismiss };
        let mut a = ReminderAction { account: 1, action, remote, series, occurrence, start, until, at, error, ..Default::default() };
        a.tidy();
        let once = a.clone();
        a.tidy();
        prop_assert_eq!(a.clone(), once);
        let _ = (a.names_one(), a.stale(at), a.of_occurrence());
    }
}

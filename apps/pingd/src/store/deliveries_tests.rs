use super::channels::{self, Service};
use super::settings::{self, NtfyLogin, Settings};
use super::support_tests::*;
use super::{checks, deliveries, projects};
use crate::checks::Event;
use crate::checks::events::ReportKind;

fn queue(home: &Home, check: i64, event: Event, now: i64) {
    deliveries::queue(&home.conn, check, &[event], now).unwrap();
}

fn with_check() -> (Home, i64, i64) {
    let mut home = home();
    let channel = add_channel(&mut home.conn, home.project, "phone");
    let check = add_check(&mut home.conn, home.project, "backup");
    (home, check, channel)
}

#[test]
fn an_event_waits_once_for_every_enabled_channel() {
    let (mut home, check, channel) = with_check();
    let push = add_channel_of(&mut home.conn, home.project, ("push", Service::Pushover));
    queue(&home, check, Event::Failed, NOW);
    for (service, wanted) in [(Service::Ntfy, channel), (Service::Pushover, push)] {
        let waiting = deliveries::waiting(&home.conn, service).unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(
            (waiting[0].check_id, waiting[0].channel_id),
            (check, wanted)
        );
    }
}

#[test]
fn a_channel_that_is_switched_off_gets_nothing() {
    let (mut home, check, _) = with_check();
    channels::enable_only(&mut home.conn, check, &[]).unwrap();
    queue(&home, check, Event::Late, NOW);
    assert_eq!(count(&home.conn, "deliveries"), 0);
}

#[test]
fn a_letter_has_all_that_is_needed_to_send_it() {
    let (home, check, channel) = with_check();
    let saved = Settings {
        ntfy_url: Some("https://ntfy.example".to_owned()),
        ntfy_login: NtfyLogin::Token("token".to_owned()),
        ..Settings::default()
    };
    settings::save(&home.conn, &saved).unwrap();
    queue(&home, check, Event::RanLong, NOW);
    let waiting = deliveries::waiting(&home.conn, Service::Ntfy).unwrap();
    let letter = deliveries::letter(&home.conn, waiting[0].id)
        .unwrap()
        .unwrap();
    assert_eq!((letter.check_id, letter.at), (check, NOW));
    assert_eq!(letter.event, Event::RanLong);
    assert_eq!(
        (letter.project.as_str(), letter.check.as_str()),
        ("Home", "backup")
    );
    assert_eq!(letter.channel.id, channel);
    assert_eq!(letter.settings, saved);
    deliveries::delete(&home.conn, letter.id).unwrap();
    assert_eq!(deliveries::letter(&home.conn, letter.id).unwrap(), None);
    assert!(
        deliveries::waiting(&home.conn, Service::Ntfy)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_third_event_replaces_the_two_waiting_ones() {
    let (home, check, _) = with_check();
    queue(&home, check, Event::Late, NOW);
    queue(&home, check, Event::Recovered, NOW + 1);
    let two = waiting_events(&home.conn, Service::Ntfy);
    assert_eq!(two.len(), 2);
    queue(&home, check, Event::Failed, NOW + 2);
    let one = waiting_events(&home.conn, Service::Ntfy);
    assert_eq!(one, [(two[0].0, Event::Failed, NOW + 2)]);
    queue(&home, check, Event::Recovered, NOW + 3);
    let events: Vec<Event> = waiting_events(&home.conn, Service::Ntfy)
        .iter()
        .map(|row| row.1)
        .collect();
    assert_eq!(events, [Event::Failed, Event::Recovered]);
}

#[test]
fn a_replaced_message_is_no_longer_refused() {
    let (home, check, _) = with_check();
    queue(&home, check, Event::Late, NOW);
    queue(&home, check, Event::Recovered, NOW + 1);
    let older = waiting_events(&home.conn, Service::Ntfy)[0].0;
    deliveries::refuse(&home.conn, older, NOW).unwrap();
    assert!(waiting_events(&home.conn, Service::Ntfy).is_empty());
    queue(&home, check, Event::Failed, NOW + 2);
    let waiting = waiting_events(&home.conn, Service::Ntfy);
    assert_eq!(waiting, [(older, Event::Failed, NOW + 2)]);
}

#[test]
fn the_limit_of_two_is_per_pair_of_check_and_channel() {
    let (mut home, check, _) = with_check();
    add_channel(&mut home.conn, home.project, "second");
    let other = add_check(&mut home.conn, home.project, "photos");
    for queued in [check, other] {
        queue(&home, queued, Event::Late, NOW);
        queue(&home, queued, Event::Recovered, NOW);
    }
    assert_eq!(count(&home.conn, "deliveries"), 8);
}

#[test]
fn waiting_messages_come_oldest_first() {
    let (mut home, check, _) = with_check();
    let other = add_check(&mut home.conn, home.project, "photos");
    queue(&home, other, Event::Late, NOW);
    queue(&home, check, Event::Late, NOW + 1);
    let order: Vec<i64> = deliveries::waiting(&home.conn, Service::Ntfy)
        .unwrap()
        .iter()
        .map(|row| row.check_id)
        .collect();
    assert_eq!(order, [other, check]);
}

#[test]
fn nothing_is_queued_for_a_disabled_owner_and_enabling_sends_nothing_old() {
    let (mut home, check, _) = with_check();
    disable(&home.conn, home.user);
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    assert!(times(&home.conn, check).alerted);
    assert_eq!(count(&home.conn, "deliveries"), 0);
    home.conn
        .execute("UPDATE users SET disabled_at = NULL", [])
        .unwrap();
    report(&mut home.conn, check, ReportKind::Fail, NOW + 1);
    assert_eq!(count(&home.conn, "deliveries"), 0);
}

#[test]
fn an_event_skipped_for_a_disabled_owner_drops_the_waiting_messages() {
    let (mut home, check, _) = with_check();
    let other = add_check(&mut home.conn, home.project, "photos");
    queue(&home, check, Event::Late, NOW);
    queue(&home, other, Event::Late, NOW);
    disable(&home.conn, home.user);
    queue(&home, check, Event::Recovered, NOW + 1);
    let waiting = deliveries::waiting(&home.conn, Service::Ntfy).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].check_id, other);
}

#[test]
fn waiting_messages_of_disabled_owners_are_deleted() {
    let (mut home, check, _) = with_check();
    let other = add_user(&home.conn, "bob");
    let project = add_project(&mut home.conn, other, "Work");
    add_channel(&mut home.conn, project, "phone");
    let kept = add_check(&mut home.conn, project, "kept");
    queue(&home, check, Event::Late, NOW);
    queue(&home, kept, Event::Late, NOW);
    disable(&home.conn, home.user);
    deliveries::delete_for_disabled_users(&home.conn).unwrap();
    let waiting = deliveries::waiting(&home.conn, Service::Ntfy).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].check_id, kept);
    assert_eq!(
        projects::overviews(&home.conn, other, NOW).unwrap().len(),
        1
    );
}

#[test]
fn a_restart_moves_no_waiting_message_past_now() {
    for moved in [0, 3_600] {
        let mut home = home();
        add_channel(&mut home.conn, home.project, "phone");
        let check = add_check(&mut home.conn, home.project, "backup");
        queue(&home, check, Event::Late, NOW + 100);
        checks::restart(&mut home.conn, NOW, moved).unwrap();
        let waiting = waiting_events(&home.conn, Service::Ntfy);
        assert_eq!(waiting[0].2, NOW, "{moved}");
    }
}

#[test]
fn old_messages_are_deleted_and_their_channels_are_named() {
    let mut home = home();
    add_channel(&mut home.conn, home.project, "spare");
    let channel = add_channel(&mut home.conn, home.project, "phone");
    let old = add_check(&mut home.conn, home.project, "old");
    let young = add_check(&mut home.conn, home.project, "young");
    for check in [old, young] {
        channels::enable_only(&mut home.conn, check, &[channel]).unwrap();
    }
    queue(&home, old, Event::Late, NOW);
    queue(&home, young, Event::Late, NOW + 100);
    let mut given_up = deliveries::delete_older(&home.conn, NOW + 50).unwrap();
    given_up.dedup();
    assert_eq!(given_up, [channel]);
    let waiting = deliveries::waiting(&home.conn, Service::Ntfy).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].check_id, young);
}

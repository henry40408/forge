use super::channels::{self, Channel, MAX_PER_PROJECT, NewChannel, Problem, Service};
use super::support_tests::*;
use super::{Saved, deliveries};
use crate::checks::Event;
use ui::Lang;

fn new(project: i64, name: &str) -> NewChannel<'_> {
    NewChannel {
        project_id: project,
        name,
        service: Service::Pushover,
        target: "key",
        lang: Lang::ZhHant,
        enable_everywhere: false,
    }
}

#[test]
fn an_added_channel_is_found_by_its_owner_only() {
    let mut home = home();
    let other = add_user(&home.conn, "bob");
    let added = id(channels::add(&mut home.conn, &new(home.project, "phone")).unwrap());
    let found = channels::find(&home.conn, home.user, added).unwrap();
    let wanted = Channel {
        id: added,
        project_id: home.project,
        name: "phone".to_owned(),
        service: Service::Pushover,
        target: "key".to_owned(),
        lang: Lang::ZhHant,
        problem: None,
    };
    assert_eq!(found, Some(wanted));
    assert_eq!(channels::find(&home.conn, other, added).unwrap(), None);
}

#[test]
fn a_name_is_unique_per_project() {
    let mut home = home();
    let second = add_project(&mut home.conn, home.user, "Work");
    add_channel(&mut home.conn, home.project, "phone");
    assert_eq!(
        channels::add(&mut home.conn, &new(home.project, "phone")).unwrap(),
        Saved::NameTaken
    );
    add_channel(&mut home.conn, home.project, "Phone");
    add_channel(&mut home.conn, second, "phone");
}

#[test]
fn a_project_can_have_10_channels() {
    let mut home = home();
    assert_eq!(MAX_PER_PROJECT, 10);
    let ids: Vec<i64> = (0..10)
        .map(|number| add_channel(&mut home.conn, home.project, &format!("c{number}")))
        .collect();
    assert_eq!(
        channels::add(&mut home.conn, &new(home.project, "one more")).unwrap(),
        Saved::TooMany
    );
    channels::delete(&home.conn, ids[0]).unwrap();
    add_channel(&mut home.conn, home.project, "one more");
}

#[test]
fn a_new_channel_is_turned_on_for_existing_checks_only_when_asked() {
    let mut home = home();
    let second = add_project(&mut home.conn, home.user, "Work");
    let check = add_check(&mut home.conn, home.project, "backup");
    let elsewhere = add_check(&mut home.conn, second, "backup");
    let off = id(channels::add(&mut home.conn, &new(home.project, "off")).unwrap());
    let on = add_channel(&mut home.conn, home.project, "on");
    assert_eq!(channels::enabled(&home.conn, check).unwrap(), [on]);
    assert!(channels::enabled(&home.conn, elsewhere).unwrap().is_empty());
    assert_ne!(on, off);
}

#[test]
fn a_new_check_has_every_channel_of_its_project_turned_on() {
    let mut home = home();
    let second = add_project(&mut home.conn, home.user, "Work");
    let first = add_channel(&mut home.conn, home.project, "a");
    let other = add_channel(&mut home.conn, home.project, "b");
    add_channel(&mut home.conn, second, "c");
    let check = add_check(&mut home.conn, home.project, "backup");
    let mut enabled = channels::enabled(&home.conn, check).unwrap();
    enabled.sort_unstable();
    assert_eq!(enabled, [first, other]);
}

#[test]
fn switching_a_channel_off_deletes_its_waiting_messages_for_that_check() {
    let mut home = home();
    let first = add_channel(&mut home.conn, home.project, "a");
    let second = add_channel(&mut home.conn, home.project, "b");
    let check = add_check(&mut home.conn, home.project, "backup");
    let other = add_check(&mut home.conn, home.project, "photos");
    for queued in [check, other] {
        deliveries::queue(&home.conn, queued, &[Event::Late], NOW).unwrap();
    }
    channels::enable_only(&mut home.conn, check, &[second]).unwrap();
    assert_eq!(channels::enabled(&home.conn, check).unwrap(), [second]);
    let mut waiting: Vec<(i64, i64)> = deliveries::waiting(&home.conn, Service::Ntfy)
        .unwrap()
        .into_iter()
        .map(|row| (row.check_id, row.channel_id))
        .collect();
    waiting.sort_unstable();
    assert_eq!(waiting, [(check, second), (other, first), (other, second)]);
    channels::enable_only(&mut home.conn, check, &[]).unwrap();
    assert!(channels::enabled(&home.conn, check).unwrap().is_empty());
}

#[test]
fn rows_count_the_checks_and_the_waiting_messages_of_each_channel() {
    let mut home = home();
    let channel = add_channel(&mut home.conn, home.project, "phone");
    let first = add_check(&mut home.conn, home.project, "a");
    add_check(&mut home.conn, home.project, "b");
    deliveries::queue(&home.conn, first, &[Event::Late], NOW).unwrap();
    channels::set_problem(&home.conn, channel, Some(Problem::Status(502)), NOW).unwrap();
    let rows = channels::rows(&home.conn, home.project).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].checks, rows[0].waiting), (2, 1));
    assert_eq!(rows[0].channel.problem, Some(Problem::Status(502)));
    channels::set_problem(&home.conn, channel, None, NOW).unwrap();
    let rows = channels::rows(&home.conn, home.project).unwrap();
    assert_eq!(rows[0].channel.problem, None);
}

#[test]
fn deleting_a_channel_deletes_its_links_and_waiting_messages() {
    let mut home = home();
    let channel = add_channel(&mut home.conn, home.project, "phone");
    let check = add_check(&mut home.conn, home.project, "backup");
    deliveries::queue(&home.conn, check, &[Event::Late], NOW).unwrap();
    channels::delete(&home.conn, channel).unwrap();
    for table in ["channels", "check_channels", "deliveries"] {
        assert_eq!(count(&home.conn, table), 0, "{table}");
    }
}

#[test]
fn every_problem_has_the_code_of_the_contract() {
    let codes = [
        (Problem::NoAnswer, 1),
        (Problem::Certificate, 2),
        (Problem::GaveUp, 3),
        (Problem::Status(503), 1503),
        (Problem::Refused(429), 2429),
    ];
    for (problem, code) in codes {
        assert_eq!(problem.code(), code);
        assert_eq!(Problem::from_code(code), Some(problem));
    }
    assert_eq!(Problem::from_code(0), None);
}

#[test]
fn saving_the_channels_keeps_the_last_send_of_those_that_stay_on() {
    let mut home = home();
    let kept = add_channel(&mut home.conn, home.project, "kept");
    let toggled = add_channel(&mut home.conn, home.project, "toggled");
    let check = add_check(&mut home.conn, home.project, "backup");
    home.conn
        .execute("UPDATE check_channels SET sent_at = ?1", [NOW])
        .unwrap();
    channels::enable_only(&mut home.conn, check, &[kept]).unwrap();
    channels::enable_only(&mut home.conn, check, &[kept, toggled]).unwrap();
    let sent = deliveries::sent_after(&home.conn, Service::Ntfy, 0).unwrap();
    let channels: Vec<i64> = sent.iter().map(|pair| pair.channel_id).collect();
    assert_eq!(channels, [kept]);
}

#[test]
fn a_channel_of_another_project_cannot_be_turned_on() {
    let mut home = home();
    let other = add_user(&home.conn, "bob");
    let elsewhere = add_project(&mut home.conn, other, "Work");
    let foreign = add_channel(&mut home.conn, elsewhere, "phone");
    let check = add_check(&mut home.conn, home.project, "backup");
    channels::enable_only(&mut home.conn, check, &[foreign]).unwrap();
    assert!(channels::enabled(&home.conn, check).unwrap().is_empty());
}

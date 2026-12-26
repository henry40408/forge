use super::channels::{self, Problem, Service};
use super::projects::{self, Health, MAX_PER_USER, Overview, Tally};
use super::support_tests::*;
use super::{Saved, checks, deliveries};
use crate::checks::Event;
use crate::checks::events::ReportKind;
use crate::checks::status::Status;

#[test]
fn a_project_is_found_only_by_its_owner() {
    let mut home = home();
    let other = add_user(&home.conn, "bob");
    let found = projects::find(&home.conn, home.user, home.project)
        .unwrap()
        .unwrap();
    assert_eq!((found.id, found.name.as_str()), (home.project, "Home"));
    assert_eq!(
        projects::find(&home.conn, other, home.project).unwrap(),
        None
    );
    assert_eq!(projects::overviews(&home.conn, other, NOW).unwrap(), []);
    add_project(&mut home.conn, other, "Home");
}

#[test]
fn a_name_is_unique_per_user_and_compared_exactly() {
    let mut home = home();
    assert_eq!(
        projects::add(&mut home.conn, home.user, "Home").unwrap(),
        Saved::NameTaken
    );
    add_project(&mut home.conn, home.user, "home");
    let second = add_project(&mut home.conn, home.user, "Work");
    assert_eq!(
        projects::rename(&mut home.conn, second, "Home").unwrap(),
        Saved::NameTaken
    );
    assert_eq!(
        projects::rename(&mut home.conn, second, "Work").unwrap(),
        Saved::Id(second)
    );
    assert_eq!(
        projects::rename(&mut home.conn, second, "Lab").unwrap(),
        Saved::Id(second)
    );
    let found = projects::find(&home.conn, home.user, second).unwrap();
    assert_eq!(found.unwrap().name, "Lab");
    assert_eq!(
        projects::rename(&mut home.conn, second + 100, "x").unwrap(),
        Saved::Gone
    );
}

#[test]
fn a_user_can_have_20_projects() {
    let mut home = home();
    assert_eq!(MAX_PER_USER, 20);
    for number in 1..20 {
        add_project(&mut home.conn, home.user, &format!("p{number}"));
    }
    assert_eq!(
        projects::add(&mut home.conn, home.user, "one more").unwrap(),
        Saved::TooMany
    );
    let other = add_user(&home.conn, "bob");
    add_project(&mut home.conn, other, "p");
    projects::delete(&home.conn, home.project).unwrap();
    add_project(&mut home.conn, home.user, "one more");
}

#[test]
fn deleting_a_project_deletes_everything_in_it() {
    let mut home = home();
    add_channel(&mut home.conn, home.project, "phone");
    let check = add_check(&mut home.conn, home.project, "backup");
    done(&mut home.conn, check, NOW);
    deliveries::queue(&home.conn, check, &[Event::Late], NOW).unwrap();
    projects::delete(&home.conn, home.project).unwrap();
    for table in [
        "projects",
        "checks",
        "channels",
        "check_channels",
        "deliveries",
    ] {
        assert_eq!(count(&home.conn, table), 0, "{table}");
    }
    assert_eq!(checks::find(&home.conn, home.user, check).unwrap(), None);
}

#[test]
fn projects_with_bad_checks_come_first_then_by_name() {
    let mut home = home();
    for name in ["Zoo", "Attic"] {
        add_project(&mut home.conn, home.user, name);
    }
    let cellar = add_project(&mut home.conn, home.user, "Cellar");
    let check = add_check(&mut home.conn, cellar, "pump");
    report(&mut home.conn, check, ReportKind::Fail, NOW);
    let names: Vec<String> = projects::overviews(&home.conn, home.user, NOW)
        .unwrap()
        .into_iter()
        .map(|overview| overview.project.name)
        .collect();
    assert_eq!(names, ["Cellar", "Attic", "Home", "Zoo"]);
}

fn overview(home: &Home, now: i64) -> Overview {
    projects::overviews(&home.conn, home.user, now)
        .unwrap()
        .remove(0)
}

#[test]
fn an_overview_tallies_its_checks_at_the_given_moment() {
    let mut home = home();
    let late = add_check(&mut home.conn, home.project, "late");
    let failed = add_check(&mut home.conn, home.project, "failed");
    let paused = add_check(&mut home.conn, home.project, "paused");
    add_check(&mut home.conn, home.project, "new");
    done(&mut home.conn, late, NOW);
    report(&mut home.conn, failed, ReportKind::Fail, NOW);
    report(&mut home.conn, paused, ReportKind::Fail, NOW);
    pause(&mut home.conn, paused, NOW);
    let before = overview(&home, DEADLINE - 1);
    let tally = Tally {
        bad: 1,
        normal: 1,
        not_reported: 1,
        paused: 1,
    };
    assert_eq!(before.tally, tally);
    assert_eq!(before.tally.total(), 4);
    assert_eq!(before.health(), Health::Problems(1));
    let after = overview(&home, DEADLINE);
    let tally = Tally {
        bad: 2,
        normal: 0,
        ..tally
    };
    assert_eq!(after.tally, tally);
    assert_eq!(after.health(), Health::Problems(2));
}

#[test]
fn an_overview_lists_its_bad_checks_by_name_with_their_status() {
    let mut home = home();
    let late = add_check(&mut home.conn, home.project, "late");
    let failed = add_check(&mut home.conn, home.project, "failed");
    add_check(&mut home.conn, home.project, "new");
    done(&mut home.conn, late, NOW);
    report(&mut home.conn, failed, ReportKind::Fail, NOW);
    let bad: Vec<(i64, Status)> = overview(&home, DEADLINE)
        .bad
        .iter()
        .map(|bad| (bad.check.id, bad.status))
        .collect();
    assert_eq!(bad, [(failed, Status::Failed), (late, Status::Late)]);
}

#[test]
fn an_overview_without_problems_says_what_the_checks_have_reported() {
    let mut home = home();
    assert_eq!(overview(&home, NOW).health(), Health::NoChecks);
    let first = add_check(&mut home.conn, home.project, "first");
    let second = add_check(&mut home.conn, home.project, "second");
    assert_eq!(overview(&home, NOW).health(), Health::NotReported);
    pause(&mut home.conn, first, NOW);
    assert_eq!(overview(&home, NOW).health(), Health::NotReported);
    pause(&mut home.conn, second, NOW);
    assert_eq!(overview(&home, NOW).health(), Health::AllPaused);
    let third = add_check(&mut home.conn, home.project, "third");
    done(&mut home.conn, third, NOW);
    assert_eq!(overview(&home, NOW).health(), Health::Normal);
}

#[test]
fn a_running_check_counts_as_reported() {
    let mut home = home();
    let check = add_check(&mut home.conn, home.project, "job");
    report(&mut home.conn, check, ReportKind::Start, NOW);
    assert_eq!(overview(&home, NOW).health(), Health::Normal);
}

#[test]
fn an_overview_tells_of_a_channel_that_cannot_send() {
    let mut home = home();
    let channel = add_channel(&mut home.conn, home.project, "phone");
    let check = add_check(&mut home.conn, home.project, "backup");
    let quiet = overview(&home, NOW);
    assert_eq!((quiet.undelivered, quiet.has_problem), (0, false));
    channels::set_problem(&home.conn, channel, Some(Problem::NoAnswer), NOW).unwrap();
    assert!(overview(&home, NOW).has_problem);
    deliveries::queue(&home.conn, check, &[Event::Late], NOW).unwrap();
    assert_eq!(overview(&home, NOW).undelivered, 1);
    assert_eq!(
        deliveries::waiting(&home.conn, Service::Ntfy)
            .unwrap()
            .len(),
        1
    );
}

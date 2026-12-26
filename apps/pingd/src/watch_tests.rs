use crate::checks::{Event, Plan};
use crate::notify::Notifier;
use crate::store::channels::{self, Problem, Service};
use crate::store::support_tests::*;
use crate::store::{checks, deliveries, projects};
use crate::watch::{Alarm, Stepped, Watch, step};
use rusqlite::Connection;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(1);
const SETTLE: Duration = Duration::from_millis(100);
const TWO_DAYS: i64 = 172_800;

struct Running {
    db: Arc<Mutex<Connection>>,
    hands: Hands,
    alarm: Alarm,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Running {
    async fn start(conn: Connection) -> Running {
        let db = Arc::new(Mutex::new(conn));
        let hands = Hands::new();
        let clock = hands.clock();
        let alarm = Alarm::default();
        let watch = Watch {
            db: Arc::clone(&db),
            alarm: alarm.clone(),
            notifier: Notifier::new(Arc::clone(&db), clock.clone()),
            clock,
        };
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(watch.run(stopped));
        sleep(SETTLE).await;
        Running {
            db,
            hands,
            alarm,
            stop,
            task,
        }
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap()
    }

    async fn until(&self, what: &str, done: impl Fn(&Connection) -> bool) {
        let waiting = async {
            while !done(&self.conn()) {
                sleep(Duration::from_millis(10)).await;
            }
        };
        assert!(timeout(PATIENCE, waiting).await.is_ok(), "{what}");
    }

    async fn stop(self) {
        self.stop.send_replace(true);
        timeout(PATIENCE, self.task)
            .await
            .expect("watch stops")
            .unwrap();
    }
}

fn with_check(every: i64, grace: i64) -> (Home, i64, i64) {
    let mut home = home();
    let channel = add_channel(&mut home.conn, home.project, "phone");
    let plan = Plan {
        grace,
        ..plan(every)
    };
    let check = id(checks::add(&mut home.conn, home.project, "backup", &plan).unwrap());
    done(&mut home.conn, check, NOW);
    (home, check, channel)
}

#[tokio::test]
async fn an_overdue_check_is_noticed_and_its_message_queued() {
    let (home, check, _) = with_check(3_600, 600);
    let running = Running::start(home.conn).await;
    assert_eq!(count(&running.conn(), "deliveries"), 0);
    running.hands.pass(4_200);
    running.alarm.wake();
    running
        .until("a queued message", |conn| count(conn, "deliveries") == 1)
        .await;
    assert!(times(&running.conn(), check).alerted);
    assert_eq!(
        waiting_events(&running.conn(), Service::Ntfy)[0].1,
        Event::Late
    );
    running.stop().await;
}

#[tokio::test]
async fn a_clock_that_jumps_forward_gives_a_new_grace_time() {
    let (home, check, _) = with_check(3_600, 600);
    let running = Running::start(home.conn).await;
    let now = NOW + TWO_DAYS;
    running.hands.jump(TWO_DAYS);
    running.alarm.wake();
    running
        .until("a new deadline", |conn| {
            times(conn, check).deadline_at == Some(now + 600)
        })
        .await;
    assert_eq!(count(&running.conn(), "deliveries"), 0);
    assert!(!times(&running.conn(), check).alerted);
    running.stop().await;
}

#[tokio::test]
async fn a_clock_that_jumps_back_moves_stored_moments_to_now() {
    let (home, check, _) = with_check(3_600, 600);
    let running = Running::start(home.conn).await;
    let now = NOW - TWO_DAYS;
    running.hands.jump(-TWO_DAYS);
    running.alarm.wake();
    running
        .until("moved moments", |conn| {
            let times = times(conn, check);
            times.ended_at == Some(now) && times.deadline_at == Some(now + 4_200)
        })
        .await;
    running.stop().await;
}

#[tokio::test]
async fn a_message_that_waited_24_hours_is_given_up() {
    let (mut home, check, channel) = with_check(3_600, 600);
    let other = add_check(&mut home.conn, home.project, "photos");
    deliveries::queue(&home.conn, check, &[Event::Late], NOW - 86_401).unwrap();
    deliveries::queue(&home.conn, other, &[Event::Late], NOW - 86_000).unwrap();
    let user = home.user;
    let running = Running::start(home.conn).await;
    running
        .until("the channel to give up", |conn| {
            channels::find(conn, user, channel)
                .unwrap()
                .unwrap()
                .problem
                == Some(Problem::GaveUp)
        })
        .await;
    assert_eq!(count(&running.conn(), "deliveries"), 1);
    running.stop().await;
}

#[tokio::test]
async fn waiting_messages_of_a_disabled_owner_are_deleted() {
    let (home, check, _) = with_check(3_600, 600);
    deliveries::queue(&home.conn, check, &[Event::Late], NOW).unwrap();
    disable(&home.conn, home.user);
    let running = Running::start(home.conn).await;
    running
        .until("no waiting message", |conn| count(conn, "deliveries") == 0)
        .await;
    running.stop().await;
}

#[tokio::test]
async fn orphaned_reports_are_removed_at_startup_and_after_a_delete() {
    let (mut home, _, _) = with_check(3_600, 600);
    let gone = add_check(&mut home.conn, home.project, "photos");
    for number in 0..120 {
        insert_report(&home.conn, gone, number);
    }
    checks::delete(&home.conn, gone).unwrap();
    assert_eq!(count(&home.conn, "reports"), 121);
    let project = home.project;
    let running = Running::start(home.conn).await;
    running
        .until("startup removal", |conn| count(conn, "reports") == 1)
        .await;
    projects::delete(&running.conn(), project).unwrap();
    running.alarm.wake();
    running
        .until("removal after a delete", |conn| count(conn, "reports") == 0)
        .await;
    running.stop().await;
}

#[test]
fn a_step_tells_how_long_until_the_next_deadline() {
    let (mut home, _, _) = with_check(3_600, 600);
    let hands = Hands::new();
    let clock = hands.clock();
    hands.pass(200);
    let stepped = step(&mut home.conn, &clock).unwrap();
    assert_eq!(
        stepped,
        Stepped {
            queued: false,
            until_deadline: Some(4_000)
        }
    );
}

#[test]
fn a_step_queues_what_became_overdue_and_then_waits_for_nothing() {
    let (mut home, _, _) = with_check(3_600, 600);
    let hands = Hands::new();
    let clock = hands.clock();
    hands.pass(4_200);
    let stepped = step(&mut home.conn, &clock).unwrap();
    assert_eq!(
        stepped,
        Stepped {
            queued: true,
            until_deadline: None
        }
    );
    assert_eq!(count(&home.conn, "deliveries"), 1);
}

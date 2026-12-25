use super::fetch::{FetchError, Fetched, Fetcher};
use super::parse::parse;
use crate::dns::resolve::Dns;
use crate::dns::rules::ListRules;
use crate::state::lock_db;
use crate::store::lists::{self, Content, List};
use rusqlite::Connection;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{OwnedMutexGuard, Semaphore};

pub const MAX_LISTS: usize = 20;
pub const MAX_RULES_TOGETHER: usize = 3_000_000;

const CHECK_EVERY: Duration = Duration::from_secs(60);
const AFTER_SUCCESS: i64 = 86_400;
const AFTER_FAILURE: i64 = 3_600;

#[derive(Debug, PartialEq, Eq)]
pub enum AddError {
    Busy,
    AlreadyAdded,
    TooManyLists,
    Fetch(FetchError),
    Database,
}

type Turn = OwnedMutexGuard<()>;

#[derive(Clone)]
pub struct Refresher {
    store: Arc<Store>,
    fetcher: Fetcher,
    download: Arc<tokio::sync::Mutex<()>>,
    waiting_page: Arc<Semaphore>,
}

struct Store {
    db: Arc<Mutex<Connection>>,
    dns: Arc<Dns>,
    clock: fn() -> i64,
}

struct Download {
    bytes: Vec<u8>,
    etag: Option<String>,
}

struct Built {
    rules: ListRules,
    count: usize,
    skipped: usize,
}

impl Refresher {
    pub fn new(
        db: Arc<Mutex<Connection>>,
        dns: Arc<Dns>,
        fetcher: Fetcher,
        clock: fn() -> i64,
    ) -> Self {
        Refresher {
            store: Arc::new(Store { db, dns, clock }),
            fetcher,
            download: Arc::default(),
            waiting_page: Arc::new(Semaphore::new(1)),
        }
    }

    pub async fn add(&self, name: &str, url: &str) -> Result<i64, AddError> {
        let turn = self.page_turn().await?;
        let (name, url) = (name.to_owned(), url.to_owned());
        let new_url = url.clone();
        self.blocking(move |store| store.check_room(&new_url))
            .await?;
        let download = match self.fetcher.get(&url, None).await {
            Ok(Fetched::Body { bytes, etag }) => Download { bytes, etag },
            Ok(Fetched::Unchanged) => return Err(AddError::Fetch(FetchError::Status(304))),
            Err(error) => return Err(AddError::Fetch(error)),
        };
        self.blocking(move |store| {
            let _turn = turn;
            store.insert(&name, &url, &download)
        })
        .await
    }

    pub async fn update(&self, id: i64) -> Result<bool, AddError> {
        let turn = self.page_turn().await?;
        let Some(list) = self.blocking(move |store| store.find(id)).await? else {
            return Ok(false);
        };
        self.refresh(turn, list).await
    }

    pub async fn delete(&self, id: i64) -> Result<Option<String>, AddError> {
        self.blocking(move |store| store.delete(id)).await
    }

    pub async fn run_daily(self) {
        loop {
            self.update_due().await;
            tokio::time::sleep(CHECK_EVERY).await;
        }
    }

    async fn update_due(&self) {
        let Ok(all) = self.blocking(|store| store.all()).await else {
            return;
        };
        let now = (self.store.clock)();
        for list in all.iter().filter(|list| is_due(list, now)) {
            let id = list.id;
            if let Err(error) = self.update_if_due(id).await {
                forge_log::log!("cannot update list {id}: {error:?}");
            }
        }
    }

    async fn update_if_due(&self, id: i64) -> Result<(), AddError> {
        let turn = self.daily_turn().await;
        let found = self.blocking(move |store| store.find(id)).await?;
        let now = (self.store.clock)();
        let Some(list) = found.filter(|list| is_due(list, now)) else {
            return Ok(());
        };
        self.refresh(turn, list).await?;
        Ok(())
    }

    async fn page_turn(&self) -> Result<Turn, AddError> {
        if let Ok(turn) = self.download.clone().try_lock_owned() {
            return Ok(turn);
        }
        let _seat = self
            .waiting_page
            .try_acquire()
            .map_err(|_| AddError::Busy)?;
        Ok(self.download.clone().lock_owned().await)
    }

    async fn daily_turn(&self) -> Turn {
        loop {
            let turn = self.download.clone().lock_owned().await;
            if self.waiting_page.available_permits() > 0 {
                return turn;
            }
        }
    }

    async fn refresh(&self, turn: Turn, list: List) -> Result<bool, AddError> {
        let fetched = self.fetcher.get(&list.url, list.etag.as_deref()).await;
        self.blocking(move |store| {
            let _turn = turn;
            match fetched {
                Ok(Fetched::Unchanged) => store.mark_unchanged(list.id),
                Ok(Fetched::Body { bytes, etag }) => {
                    store.replace(&list, &Download { bytes, etag })
                }
                Err(error) => Err(store.fail(list.id, error)),
            }
        })
        .await
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Store) -> Result<T, AddError> + Send + 'static,
    ) -> Result<T, AddError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || work(&store))
            .await
            .unwrap_or(Err(AddError::Database))
    }
}

impl Store {
    fn all(&self) -> Result<Vec<List>, AddError> {
        lists::all(&lock_db(&self.db)).map_err(database)
    }

    fn find(&self, id: i64) -> Result<Option<List>, AddError> {
        Ok(self.all()?.into_iter().find(|list| list.id == id))
    }

    fn check_room(&self, url: &str) -> Result<(), AddError> {
        let all = self.all()?;
        if all.iter().any(|list| list.url == url) {
            return Err(AddError::AlreadyAdded);
        }
        if all.len() >= MAX_LISTS {
            return Err(AddError::TooManyLists);
        }
        Ok(())
    }

    fn build(&self, id: i64, name: &str, body: &[u8]) -> Result<Built, FetchError> {
        let parsed = parse(body).map_err(FetchError::Content)?;
        let rules = self.dns.rules();
        Ok(Built {
            rules: ListRules::build(rules.keys(), id, name, &parsed.rules),
            count: parsed.rules.len(),
            skipped: parsed.skipped,
        })
    }

    fn content<'a>(&self, download: &'a Download, built: &Built) -> Content<'a> {
        Content {
            body: &download.bytes,
            etag: download.etag.as_deref(),
            rules: built.count as i64,
            skipped: built.skipped as i64,
            now: (self.clock)(),
        }
    }

    fn insert(&self, name: &str, url: &str, download: &Download) -> Result<i64, AddError> {
        let mut built = self
            .build(0, name, &download.bytes)
            .map_err(AddError::Fetch)?;
        let content = self.content(download, &built);
        let mut conn = lock_db(&self.db);
        let all = lists::all(&conn).map_err(database)?;
        if !fits(&all, built.count) {
            return Err(AddError::Fetch(FetchError::TooManyRulesTogether));
        }
        let id = lists::add(&mut conn, name, url, &content).map_err(database)?;
        built.rules.id = id;
        self.dns.set_rules(self.dns.rules().with_list(built.rules));
        Ok(id)
    }

    fn replace(&self, list: &List, download: &Download) -> Result<bool, AddError> {
        let built = self
            .build(list.id, &list.name, &download.bytes)
            .map_err(|error| self.fail(list.id, error))?;
        let content = self.content(download, &built);
        let mut conn = lock_db(&self.db);
        let mut others = lists::all(&conn).map_err(database)?;
        others.retain(|other| other.id != list.id);
        if !fits(&others, built.count) {
            drop(conn);
            return Err(self.fail(list.id, FetchError::TooManyRulesTogether));
        }
        if !lists::store_content(&mut conn, list.id, &content).map_err(database)? {
            return Ok(false);
        }
        self.dns.set_rules(self.dns.rules().with_list(built.rules));
        Ok(true)
    }

    fn mark_unchanged(&self, id: i64) -> Result<bool, AddError> {
        lists::mark_unchanged(&lock_db(&self.db), id, (self.clock)()).map_err(database)?;
        Ok(true)
    }

    fn fail(&self, id: i64, error: FetchError) -> AddError {
        match lists::mark_failed(&lock_db(&self.db), id, (self.clock)()) {
            Ok(()) => AddError::Fetch(error),
            Err(error) => database(error),
        }
    }

    fn delete(&self, id: i64) -> Result<Option<String>, AddError> {
        let conn = lock_db(&self.db);
        let name = lists::delete(&conn, id).map_err(database)?;
        if name.is_some() {
            self.dns.set_rules(self.dns.rules().without_list(id));
        }
        Ok(name)
    }
}

fn fits(others: &[List], count: usize) -> bool {
    let used: i64 = others.iter().map(|list| list.rules).sum();
    used as usize + count <= MAX_RULES_TOGETHER
}

fn is_due(list: &List, now: i64) -> bool {
    if list.failed {
        return now >= list.attempted_at + AFTER_FAILURE;
    }
    now >= list.fetched_at + AFTER_SUCCESS
}

fn database(error: rusqlite::Error) -> AddError {
    forge_log::log!("list database error: {error}");
    AddError::Database
}

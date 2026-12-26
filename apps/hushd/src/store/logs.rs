mod insert;
mod overview;
mod own;
mod page;
mod retention;

use crate::logs::Outcome;

pub use insert::insert;
pub use overview::{last_query, overview};
pub use page::page;
pub use retention::{delete_older, delete_orphans, delete_unused_texts};

pub const PAGE: usize = 50;

const UNREGISTERED: i64 = 0;
const OWN_DOMAIN: i64 = 1;
const LISTS: i64 = 2;
const NO_REPLY: i64 = 3;
const TOO_MANY_QUESTIONS: i64 = 4;
const CACHE: i64 = 5;
const UPSTREAM: i64 = 6;
const OUTCOMES: [Outcome; 3] = [Outcome::Allowed, Outcome::Blocked, Outcome::Failed];

pub struct Viewable {
    pub user_id: i64,
    pub is_admin: bool,
}

#[derive(Default)]
pub struct Filter {
    pub text: String,
    pub outcome: Option<Outcome>,
    pub before: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredReason {
    OwnDomain(String),
    Lists(Vec<String>),
    NoReply,
    TooManyQuestions,
    Cache,
    Upstream,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: i64,
    pub at: i64,
    pub device: String,
    pub name: String,
    pub outcome: Outcome,
    pub reason: Option<StoredReason>,
}

pub struct Page {
    pub rows: Vec<Row>,
    pub has_more: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Overview {
    pub queries: i64,
    pub blocked: i64,
    pub from_cache: i64,
    pub from_upstream: i64,
    pub blocked_names: Vec<(String, i64)>,
    pub devices: Vec<(String, i64)>,
}

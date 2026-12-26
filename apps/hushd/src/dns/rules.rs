use super::name::Name;
use crate::lists::parse::{Action, Reach, Rule};
use std::collections::HashSet;
use std::hash::{BuildHasher, BuildHasherDefault, Hasher, RandomState};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Keys {
    exact: RandomState,
    subtree: RandomState,
}

impl Keys {
    fn hash(&self, reach: Reach, wire: &[u8]) -> u64 {
        match reach {
            Reach::Exact => self.exact.hash_one(wire),
            Reach::Subtree => self.subtree.hash_one(wire),
        }
    }
}

#[derive(Default)]
struct PassThrough(u64);

impl Hasher for PassThrough {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, _: &[u8]) {
        unreachable!("only u64 hashes are stored")
    }

    fn write_u64(&mut self, hash: u64) {
        self.0 = hash;
    }
}

type Set = HashSet<u64, BuildHasherDefault<PassThrough>>;

#[derive(Default)]
struct Sets {
    allow: Set,
    block: Set,
}

impl Sets {
    fn with_capacity(allow: usize, block: usize) -> Self {
        Sets {
            allow: Set::with_capacity_and_hasher(allow, BuildHasherDefault::default()),
            block: Set::with_capacity_and_hasher(block, BuildHasherDefault::default()),
        }
    }

    fn insert(&mut self, action: Action, hash: u64) {
        match action {
            Action::Allow => self.allow.insert(hash),
            Action::Block => self.block.insert(hash),
        };
    }
}

struct Candidates<'a> {
    exact: u64,
    subtrees: Vec<(&'a [u8], u64)>,
}

impl<'a> Candidates<'a> {
    fn of(keys: &Keys, name: &'a Name) -> Self {
        Candidates {
            exact: keys.hash(Reach::Exact, name.as_wire()),
            subtrees: name
                .self_and_parents()
                .map(|wire| (wire, keys.hash(Reach::Subtree, wire)))
                .collect(),
        }
    }

    fn is_in(&self, set: &Set) -> bool {
        set.contains(&self.exact) || self.subtrees.iter().any(|(_, hash)| set.contains(hash))
    }

    fn closest_in(&self, set: &Set) -> Option<Name> {
        let (wire, _) = self.subtrees.iter().find(|(_, hash)| set.contains(hash))?;
        Name::from_wire(wire)
    }
}

pub struct ListRules {
    pub id: i64,
    pub name: Arc<str>,
    sets: Sets,
}

impl ListRules {
    pub fn build(keys: &Keys, id: i64, name: &str, rules: &[Rule]) -> Self {
        let allow = rules.iter().filter(|r| r.action == Action::Allow).count();
        let mut sets = Sets::with_capacity(allow, rules.len() - allow);
        for rule in rules {
            sets.insert(rule.action, keys.hash(rule.reach, rule.name.as_wire()));
        }
        ListRules {
            id,
            name: name.into(),
            sets,
        }
    }

    pub fn len(&self) -> usize {
        self.sets.allow.len() + self.sets.block.len()
    }
}

#[derive(Clone)]
pub struct Rules {
    keys: Keys,
    lists: Vec<Arc<ListRules>>,
    own: Arc<Sets>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    AllowedByOwn(Name),
    AllowedByList,
    BlockedByOwn(Name),
    BlockedByLists(Arc<[Arc<str>]>),
}

impl Verdict {
    pub fn is_blocked(&self) -> bool {
        matches!(self, Verdict::BlockedByOwn(_) | Verdict::BlockedByLists(_))
    }
}

impl Rules {
    pub fn new(keys: Keys) -> Self {
        Rules {
            keys,
            lists: Vec::new(),
            own: Arc::default(),
        }
    }

    pub fn keys(&self) -> &Keys {
        &self.keys
    }

    pub fn with_list(&self, list: ListRules) -> Self {
        let mut next = self.without_list(list.id);
        let position = next.lists.partition_point(|other| other.id < list.id);
        next.lists.insert(position, Arc::new(list));
        next
    }

    pub fn without_list(&self, id: i64) -> Self {
        let mut next = self.clone();
        next.lists.retain(|list| list.id != id);
        next
    }

    pub fn with_own(&self, own: &[(Name, Action)]) -> Self {
        let mut sets = Sets::default();
        for (name, action) in own {
            sets.insert(*action, self.keys.hash(Reach::Subtree, name.as_wire()));
        }
        Rules {
            own: Arc::new(sets),
            ..self.clone()
        }
    }

    pub fn judge(&self, name: &Name) -> Verdict {
        let candidates = Candidates::of(&self.keys, name);
        if let Some(domain) = candidates.closest_in(&self.own.allow) {
            return Verdict::AllowedByOwn(domain);
        }
        if let Some(domain) = candidates.closest_in(&self.own.block) {
            return Verdict::BlockedByOwn(domain);
        }
        if self.lists.iter().any(|l| candidates.is_in(&l.sets.allow)) {
            return Verdict::AllowedByList;
        }
        self.judge_blocklists(&candidates)
    }

    fn judge_blocklists(&self, candidates: &Candidates) -> Verdict {
        let names: Vec<Arc<str>> = self
            .lists
            .iter()
            .filter(|list| candidates.is_in(&list.sets.block))
            .map(|list| list.name.clone())
            .collect();
        if names.is_empty() {
            return Verdict::Pass;
        }
        Verdict::BlockedByLists(names.into())
    }
}

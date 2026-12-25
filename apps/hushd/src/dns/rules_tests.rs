use super::name::Name;
use super::rules::{Keys, ListRules, Rules, Verdict};
use crate::lists::parse::{Action, Reach, Rule};
use std::sync::Arc;

fn name(text: &str) -> Name {
    Name::from_text(text).unwrap()
}

fn rule(action: Action, reach: Reach, text: &str) -> Rule {
    Rule {
        name: name(text),
        reach,
        action,
    }
}

fn block(text: &str) -> Rule {
    rule(Action::Block, Reach::Subtree, text)
}

fn allow(text: &str) -> Rule {
    rule(Action::Allow, Reach::Subtree, text)
}

fn with_list(rules: &Rules, id: i64, list: &str, entries: &[Rule]) -> Rules {
    rules.with_list(ListRules::build(rules.keys(), id, list, entries))
}

fn one_list(entries: &[Rule]) -> Rules {
    with_list(&Rules::new(Keys::default()), 1, "one", entries)
}

fn own(rules: &Rules, entries: &[(&str, Action)]) -> Rules {
    let entries: Vec<(Name, Action)> = entries
        .iter()
        .map(|(text, action)| (name(text), *action))
        .collect();
    rules.with_own(&entries)
}

fn judge(rules: &Rules, text: &str) -> Verdict {
    rules.judge(&name(text))
}

fn blocked_by(lists: &[&str]) -> Verdict {
    let names: Vec<Arc<str>> = lists.iter().map(|list| Arc::from(*list)).collect();
    Verdict::BlockedByLists(names.into())
}

#[test]
fn a_name_without_a_rule_passes() {
    assert_eq!(
        judge(&Rules::new(Keys::default()), "a.example"),
        Verdict::Pass
    );
    assert_eq!(
        judge(&one_list(&[block("b.example")]), "a.example"),
        Verdict::Pass
    );
}

#[test]
fn an_exact_rule_matches_only_that_name() {
    let rules = one_list(&[rule(Action::Block, Reach::Exact, "a.example")]);
    assert_eq!(judge(&rules, "a.example"), blocked_by(&["one"]));
    assert_eq!(judge(&rules, "www.a.example"), Verdict::Pass);
    assert_eq!(judge(&rules, "example"), Verdict::Pass);
}

#[test]
fn a_subtree_rule_matches_the_name_and_everything_under_it() {
    let rules = one_list(&[block("a.example")]);
    assert_eq!(judge(&rules, "a.example"), blocked_by(&["one"]));
    assert_eq!(judge(&rules, "x.y.a.example"), blocked_by(&["one"]));
    assert_eq!(judge(&rules, "example"), Verdict::Pass);
    assert_eq!(judge(&rules, "ba.example"), Verdict::Pass);
}

#[test]
fn an_exact_allow_does_not_reach_subdomains() {
    let rules = one_list(&[
        block("a.example"),
        rule(Action::Allow, Reach::Exact, "a.example"),
    ]);
    assert_eq!(judge(&rules, "a.example"), Verdict::AllowedByList);
    assert_eq!(judge(&rules, "x.a.example"), blocked_by(&["one"]));
}

#[test]
fn an_own_blocked_domain_covers_its_subdomains() {
    let rules = own(
        &Rules::new(Keys::default()),
        &[("a.example", Action::Block)],
    );
    let expected = Verdict::BlockedByOwn(name("a.example"));
    assert_eq!(judge(&rules, "a.example"), expected);
    assert_eq!(judge(&rules, "x.a.example"), expected);
}

#[test]
fn an_own_allowed_domain_covers_its_subdomains() {
    let rules = own(
        &one_list(&[block("example")]),
        &[("a.example", Action::Allow)],
    );
    let expected = Verdict::AllowedByOwn(name("a.example"));
    assert_eq!(judge(&rules, "a.example"), expected);
    assert_eq!(judge(&rules, "x.a.example"), expected);
}

#[test]
fn an_own_allow_comes_before_an_own_block() {
    let rules = own(
        &Rules::new(Keys::default()),
        &[("a.example", Action::Allow), ("x.a.example", Action::Block)],
    );
    assert_eq!(
        judge(&rules, "x.a.example"),
        Verdict::AllowedByOwn(name("a.example"))
    );
}

#[test]
fn an_own_block_comes_before_a_list_allow() {
    let rules = own(
        &one_list(&[allow("a.example")]),
        &[("a.example", Action::Block)],
    );
    assert_eq!(
        judge(&rules, "a.example"),
        Verdict::BlockedByOwn(name("a.example"))
    );
}

#[test]
fn a_list_allow_comes_before_a_list_block_of_any_list() {
    let rules = one_list(&[block("x.a.example")]);
    let rules = with_list(&rules, 2, "two", &[allow("a.example")]);
    assert_eq!(judge(&rules, "x.a.example"), Verdict::AllowedByList);
}

#[test]
fn a_block_names_every_matching_list_in_id_order() {
    let rules = Rules::new(Keys::default());
    let rules = with_list(&rules, 3, "three", &[block("a.example")]);
    let rules = with_list(&rules, 1, "one", &[block("example")]);
    let rules = with_list(&rules, 2, "two", &[block("b.example")]);
    assert_eq!(judge(&rules, "a.example"), blocked_by(&["one", "three"]));
}

#[test]
fn a_list_with_the_same_id_is_replaced() {
    let rules = one_list(&[block("a.example")]);
    let rules = with_list(&rules, 2, "two", &[block("c.example")]);
    let rules = with_list(&rules, 1, "new", &[block("b.example"), block("c.example")]);
    assert_eq!(judge(&rules, "a.example"), Verdict::Pass);
    assert_eq!(judge(&rules, "b.example"), blocked_by(&["new"]));
    assert_eq!(judge(&rules, "c.example"), blocked_by(&["new", "two"]));
}

#[test]
fn a_removed_list_no_longer_judges() {
    let rules = one_list(&[block("a.example")]);
    let rules = with_list(&rules, 2, "two", &[block("a.example")]);
    let rules = rules.without_list(1);
    assert_eq!(judge(&rules, "a.example"), blocked_by(&["two"]));
    assert_eq!(judge(&rules.without_list(2), "a.example"), Verdict::Pass);
}

#[test]
fn new_own_domains_replace_the_old_ones_and_keep_the_lists() {
    let rules = own(
        &one_list(&[block("l.example")]),
        &[("a.example", Action::Block)],
    );
    let rules = own(&rules, &[("b.example", Action::Block)]);
    assert_eq!(judge(&rules, "a.example"), Verdict::Pass);
    assert!(judge(&rules, "b.example").is_blocked());
    assert_eq!(judge(&rules, "l.example"), blocked_by(&["one"]));
}

#[test]
fn changing_lists_keeps_the_own_domains() {
    let rules = own(
        &Rules::new(Keys::default()),
        &[("a.example", Action::Block)],
    );
    let rules = with_list(&rules, 1, "one", &[block("b.example")]);
    assert!(judge(&rules, "a.example").is_blocked());
    assert!(judge(&rules.without_list(1), "a.example").is_blocked());
}

#[test]
fn building_new_rules_leaves_the_old_ones_unchanged() {
    let old = one_list(&[block("a.example")]);
    let new = own(&old.without_list(1), &[("b.example", Action::Block)]);
    assert!(judge(&old, "a.example").is_blocked());
    assert!(!judge(&old, "b.example").is_blocked());
    assert!(!judge(&new, "a.example").is_blocked());
}

#[test]
fn only_block_verdicts_count_as_blocked() {
    assert!(Verdict::BlockedByOwn(name("a.example")).is_blocked());
    assert!(blocked_by(&["one"]).is_blocked());
    assert!(!Verdict::Pass.is_blocked());
    assert!(!Verdict::AllowedByList.is_blocked());
    assert!(!Verdict::AllowedByOwn(name("a.example")).is_blocked());
}

#[test]
fn a_list_counts_its_rules() {
    let rules = [block("a.example"), allow("b.example")];
    let list = ListRules::build(&Keys::default(), 1, "one", &rules);
    assert_eq!(list.len(), 2);
}

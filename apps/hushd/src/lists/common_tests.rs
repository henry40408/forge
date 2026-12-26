use super::common::{COMMON, CommonList};
use ui::Lang;

fn entry(name: &str) -> &'static CommonList {
    COMMON
        .iter()
        .find(|list| list.name == name)
        .unwrap_or_else(|| panic!("{name} is missing"))
}

#[test]
fn the_common_lists_are_the_five_of_the_mockup_in_order() {
    let found: Vec<(&str, &str)> = COMMON.iter().map(|list| (list.name, list.url)).collect();
    assert_eq!(
        found,
        [
            ("OISD small", "https://small.oisd.nl"),
            (
                "HaGeZi Multi Normal",
                "https://raw.githubusercontent.com/hagezi/dns-blocklists/main/adblock/multi.txt"
            ),
            (
                "AdGuard DNS filter",
                "https://adguardteam.github.io/AdGuardSDNSFilter/Filters/filter.txt"
            ),
            (
                "StevenBlack hosts",
                "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts"
            ),
            (
                "HaGeZi Threat Intelligence mini",
                "https://raw.githubusercontent.com/hagezi/dns-blocklists/main/adblock/tif.mini.txt"
            ),
        ]
    );
}

#[test]
fn every_common_list_has_the_approved_text_in_both_languages() {
    let texts = [
        (
            "OISD small",
            "Blocks the most common ads and few sites by mistake. Good to start with.",
            "擋最常見的廣告，盡量不誤擋。適合第一次使用。",
        ),
        (
            "HaGeZi Multi Normal",
            "Blocks ads and tracking. More complete than OISD small.",
            "廣告和追蹤都擋，比 OISD small 完整。",
        ),
        (
            "AdGuard DNS filter",
            "The DNS list from AdGuard. Blocks ads and tracking.",
            "AdGuard 的 DNS 清單，擋廣告和追蹤。",
        ),
        (
            "StevenBlack hosts",
            "Ads and malicious sites, in hosts format.",
            "廣告和惡意網站，hosts 格式。",
        ),
        (
            "HaGeZi Threat Intelligence mini",
            "Blocks only malicious and phishing sites. Works with any list above.",
            "只擋惡意和釣魚網站，可以和上面任何一份一起用。",
        ),
    ];
    for (name, english, chinese) in texts {
        assert_eq!(entry(name).about.get(Lang::En), english);
        assert_eq!(entry(name).about.get(Lang::ZhHant), chinese);
    }
}

#[test]
fn every_common_list_states_how_many_domains_it_has() {
    assert!(COMMON.iter().all(|list| list.domains > 0));
}

use ui::Text;

pub struct CommonList {
    pub name: &'static str,
    pub url: &'static str,
    pub about: Text,
    pub domains: u32,
}

pub const COMMON: &[CommonList] = &[
    CommonList {
        name: "OISD small",
        url: "https://small.oisd.nl",
        about: Text {
            en: "Blocks the most common ads and few sites by mistake. Good to start with.",
            zh: "擋最常見的廣告，盡量不誤擋。適合第一次使用。",
        },
        domains: 69_721,
    },
    CommonList {
        name: "HaGeZi Multi Normal",
        url: "https://raw.githubusercontent.com/hagezi/dns-blocklists/main/adblock/multi.txt",
        about: Text {
            en: "Blocks ads and tracking. More complete than OISD small.",
            zh: "廣告和追蹤都擋，比 OISD small 完整。",
        },
        domains: 198_253,
    },
    CommonList {
        name: "AdGuard DNS filter",
        url: "https://adguardteam.github.io/AdGuardSDNSFilter/Filters/filter.txt",
        about: Text {
            en: "The DNS list from AdGuard. Blocks ads and tracking.",
            zh: "AdGuard 的 DNS 清單，擋廣告和追蹤。",
        },
        domains: 208_571,
    },
    CommonList {
        name: "StevenBlack hosts",
        url: "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts",
        about: Text {
            en: "Ads and malicious sites, in hosts format.",
            zh: "廣告和惡意網站，hosts 格式。",
        },
        domains: 91_978,
    },
    CommonList {
        name: "HaGeZi Threat Intelligence mini",
        url: "https://raw.githubusercontent.com/hagezi/dns-blocklists/main/adblock/tif.mini.txt",
        about: Text {
            en: "Blocks only malicious and phishing sites. Works with any list above.",
            zh: "只擋惡意和釣魚網站，可以和上面任何一份一起用。",
        },
        domains: 124_632,
    },
];

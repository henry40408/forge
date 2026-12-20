const MAX_USER_AGENT_BYTES: usize = 512;
const UNKNOWN_BROWSER: &str = "未知瀏覽器";
const UNKNOWN_SYSTEM: &str = "未知系統";

const BROWSERS: &[(&str, &str)] = &[
    ("Edg/", "Edge"),
    ("OPR/", "Opera"),
    ("Firefox/", "Firefox"),
    ("FxiOS/", "Firefox"),
    ("CriOS/", "Chrome"),
    ("Chrome/", "Chrome"),
    ("Safari/", "Safari"),
];

const SYSTEMS: &[(&str, &str)] = &[
    ("iPad", "iPadOS"),
    ("iPhone", "iOS"),
    ("Android", "Android"),
    ("CrOS", "ChromeOS"),
    ("Macintosh", "macOS"),
    ("Windows", "Windows"),
    ("Linux", "Linux"),
];

pub(crate) fn label(user_agent: &str) -> String {
    let user_agent = &user_agent[..user_agent.floor_char_boundary(MAX_USER_AGENT_BYTES)];
    let browser = first_match(BROWSERS, user_agent);
    let system = first_match(SYSTEMS, user_agent);
    if browser.is_none() && system.is_none() {
        return String::new();
    }
    format!(
        "{} · {}",
        browser.unwrap_or(UNKNOWN_BROWSER),
        system.unwrap_or(UNKNOWN_SYSTEM)
    )
}

fn first_match(table: &[(&'static str, &'static str)], user_agent: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(marker, _)| user_agent.contains(marker))
        .map(|(_, name)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME_MAC: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
    const SAFARI_IOS: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1";
    const FIREFOX_WINDOWS: &str =
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0";
    const EDGE_WINDOWS: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
    const CHROME_ANDROID: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";
    const CHROME_IPAD: &str = "Mozilla/5.0 (iPad; CPU OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/131.0.6778.73 Mobile/15E148 Safari/604.1";

    #[test]
    fn known_user_agents_get_their_browser_and_system() {
        let vectors = [
            (CHROME_MAC, "Chrome · macOS"),
            (SAFARI_IOS, "Safari · iOS"),
            (FIREFOX_WINDOWS, "Firefox · Windows"),
            (EDGE_WINDOWS, "Edge · Windows"),
            (CHROME_ANDROID, "Chrome · Android"),
            (CHROME_IPAD, "Chrome · iPadOS"),
        ];
        for (user_agent, expected) in vectors {
            assert_eq!(label(user_agent), expected, "{user_agent}");
        }
    }

    #[test]
    fn opera_firefox_ios_chromeos_and_linux_are_recognised() {
        assert_eq!(
            label("Mozilla/5.0 (Windows NT 10.0) Chrome/131.0.0.0 Safari/537.36 OPR/116.0.0.0"),
            "Opera · Windows"
        );
        assert_eq!(
            label(
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) FxiOS/133.0 Mobile/15E148 Safari/605.1.15"
            ),
            "Firefox · iOS"
        );
        assert_eq!(
            label("Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) Chrome/131.0.0.0 Safari/537.36"),
            "Chrome · ChromeOS"
        );
        assert_eq!(
            label("Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0"),
            "Firefox · Linux"
        );
    }

    #[test]
    fn unknown_parts_use_their_own_words_when_the_other_part_is_known() {
        assert_eq!(
            label("Mozilla/5.0 (Windows NT 10.0)"),
            "未知瀏覽器 · Windows"
        );
        assert_eq!(label("Firefox/133.0"), "Firefox · 未知系統");
    }

    #[test]
    fn user_agents_with_nothing_known_give_an_empty_label() {
        assert_eq!(label("curl/8.7.1"), "");
        assert_eq!(label(""), "");
    }

    #[test]
    fn a_very_long_user_agent_is_cut_at_a_char_boundary() {
        let long = "王".repeat(10_000);
        assert_eq!(label(&long), "");
        let padded = format!("{}Firefox/133.0 Windows", "x".repeat(MAX_USER_AGENT_BYTES));
        assert_eq!(label(&padded), "");
        let split_char = format!("{}王", "x".repeat(MAX_USER_AGENT_BYTES - 1));
        assert_eq!(label(&split_char), "");
    }

    #[test]
    fn a_marker_inside_the_first_512_bytes_still_counts() {
        let padded = format!("Firefox/133.0 Windows {}", "王".repeat(10_000));
        assert_eq!(label(&padded), "Firefox · Windows");
    }

    #[test]
    fn every_label_comes_from_the_fixed_vocabulary() {
        let browsers: Vec<&str> = BROWSERS
            .iter()
            .map(|(_, name)| *name)
            .chain([UNKNOWN_BROWSER])
            .collect();
        let systems: Vec<&str> = SYSTEMS
            .iter()
            .map(|(_, name)| *name)
            .chain([UNKNOWN_SYSTEM])
            .collect();
        let agents = [
            CHROME_MAC,
            SAFARI_IOS,
            FIREFOX_WINDOWS,
            EDGE_WINDOWS,
            CHROME_ANDROID,
            CHROME_IPAD,
            "Mozilla/5.0 (Windows NT 10.0)",
            "Firefox/133.0",
            "<script>alert(1)</script> Firefox/1 Linux",
        ];
        for agent in agents {
            let text = label(agent);
            let (browser, system) = text.split_once(" · ").expect("two parts");
            assert!(browsers.contains(&browser), "{text}");
            assert!(systems.contains(&system), "{text}");
        }
    }
}

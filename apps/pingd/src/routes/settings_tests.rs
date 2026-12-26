use crate::routes::support_tests::{
    ADMIN, App, NTFY, NTFY_TOKEN, ORIGIN, PUSHOVER_TOKEN, Page, State,
};
use axum::http::StatusCode;
use ui::Lang;

const ADDRESS: &str = "/settings/address";
const NTFY_PATH: &str = "/settings/ntfy";
const PUSHOVER_PATH: &str = "/settings/pushover";
const SAVED_USER: &str = "alice_ntfy";
const SAVED_PASSWORD: &str = "pwSavedSecret89";
const OTHER_SERVER: &str = "https://other.example.com";
const KINDS: [&str; 3] = ["none", "token", "password"];
const KEPT: &str = "已儲存；留空就不變";
const PLAIN_HINT: &str = "網址是 http://，登入資料會以未加密的方式傳送。";

type Fields<'a> = Vec<(&'a str, &'a str)>;
type Columns = [Option<String>; 3];
type SignInCase<'a> = (&'a str, &'a [(&'a str, &'a str)], Columns, [&'a str; 2]);

fn signed_in(kind: &str) -> App {
    let app = seeded();
    let columns = match kind {
        "none" => "ntfy_token = NULL".to_owned(),
        "password" => format!(
            "ntfy_token = NULL, ntfy_user = '{SAVED_USER}', ntfy_password = '{SAVED_PASSWORD}'"
        ),
        _ => return app,
    };
    app.execute(&format!("UPDATE settings SET {columns}"));
    app
}

fn columns(app: &App) -> Columns {
    ["ntfy_token", "ntfy_user", "ntfy_password"].map(|column| setting(app, column))
}

fn stored(token: Option<&str>, user: Option<&str>, password: Option<&str>) -> Columns {
    [token, user, password].map(|value| value.map(str::to_owned))
}

fn saving<'a>(url: &'a str, login: &'a str, typed: &[(&'a str, &'a str)]) -> Fields<'a> {
    let mut fields = vec![("url", url), ("login", login), ("do", "save")];
    fields.extend_from_slice(typed);
    fields
}

fn switching<'a>(url: &'a str, to: &'a str, user: &'a str) -> Fields<'a> {
    vec![
        ("url", url),
        ("login", "none"),
        ("user", user),
        ("switch", to),
    ]
}

fn ntfy_form(page: &Page) -> Page {
    let (_, rest) = page.body.split_once(r#"action="/settings/ntfy""#).unwrap();
    let (form, _) = rest.split_once("</form>").unwrap();
    Page {
        status: page.status,
        headers: page.headers.clone(),
        body: form.to_owned(),
    }
}

fn assert_kind(form: &Page, kind: &str) {
    for value in KINDS {
        let button = form.tag("button", &[("name", "switch"), ("value", value)]);
        let pressed = format!(r#"aria-pressed="{}""#, value == kind);
        assert!(
            button.unwrap().contains(&pressed),
            "{value} in {}",
            form.body
        );
    }
    assert!(
        form.tag("input", &[("name", "login"), ("value", kind)])
            .is_some()
    );
}

fn assert_no_secret(page: &Page) {
    for secret in [NTFY_TOKEN, SAVED_PASSWORD, "typedSecret"] {
        page.assert_lacks(secret);
    }
}

fn assert_refused_at(page: &Page, field: &str, message: &str) {
    page.assert_rejected(message);
    assert_eq!(page.body.matches(" autofocus").count(), 1, "{}", page.body);
    page.assert_has(&format!(r#"<p role="alert" id="{field}-error">"#));
    let form = ntfy_form(page);
    let input = form.tag("input", &[("name", field)]).unwrap();
    assert!(input.contains(r#"aria-invalid="true""#), "{input}");
    assert!(input.contains(" autofocus"), "{input}");
}

fn seeded() -> App {
    let app = App::new();
    app.services();
    app
}

fn setting(app: &App, column: &str) -> Option<String> {
    app.string(&format!("SELECT {column} FROM settings"))
}

async fn save(app: &App, path: &str, fields: &[(&str, &str)], code: &str) {
    let response = app.post(ADMIN, path, fields).await;
    response.assert_redirect("/settings", &[("saved", code)]);
}

#[tokio::test]
async fn a_fresh_install_has_nothing_filled_in() {
    let app = App::new();
    let page = app.get(ADMIN, "/settings").await;
    page.assert_ok();
    page.assert_shows("所有專案共用。使用者再到自己的專案新增通知管道。");
    page.assert_shows("用在通知裡的連結和檢查的回報網址。");
    page.assert_shows("通知送到這個 ntfy server。可以是家裡網路的位址。");
    page.assert_shows("先在 pushover.net 建立一個 application");
    for path in [ADDRESS, NTFY_PATH, PUSHOVER_PATH] {
        page.assert_has(&format!(r#"action="{path}""#));
    }
    page.assert_lacks("已儲存；留空就不變");
    page.assert_lacks(r#"role="status""#);
}

#[tokio::test]
async fn saved_tokens_are_never_in_a_page() {
    let app = seeded();
    let project = app.project(ADMIN, "nas");
    app.ntfy(project, "phone");
    app.pushover(project, "push");
    let check = app.check(project, "job", State::Failed);
    let paths = [
        "/".to_owned(),
        "/settings".to_owned(),
        "/settings?saved=ntfy".to_owned(),
        "/settings?saved=pushover".to_owned(),
        format!("/projects/{project}"),
        format!("/projects/{project}/channels"),
        format!("/projects/{project}/channels?kind=pushover"),
        format!("/checks/{check}"),
    ];
    for path in paths {
        for lang in [Lang::En, Lang::ZhHant] {
            let page = app.get_in(ADMIN, &path, lang).await;
            page.assert_ok();
            page.assert_lacks(NTFY_TOKEN);
            page.assert_lacks(PUSHOVER_TOKEN);
        }
    }
    let page = app.get(ADMIN, "/settings").await;
    page.assert_has("已儲存；留空就不變");
    page.assert_has(&format!(r#"value="{ORIGIN}""#));
    page.assert_has(&format!(r#"value="{NTFY}""#));
    let fields = saving("not a url", "token", &[("token", "typedSecret")]);
    let refused = app.post(ADMIN, NTFY_PATH, &fields).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    refused.assert_lacks(NTFY_TOKEN);
    refused.assert_lacks("typedSecret");
}

#[tokio::test]
async fn the_external_address_is_saved_without_the_last_slash() {
    let app = App::new();
    for typed in ["https://pingd.example.com/", "http://192.168.1.5:8080"] {
        save(&app, ADDRESS, &[("url", typed)], "address").await;
        assert_eq!(
            setting(&app, "base_url").as_deref(),
            Some(typed.trim_end_matches('/'))
        );
    }
    let page = app.get(ADMIN, "/settings?saved=address").await;
    page.assert_shows("已儲存對外網址。");
    page.assert_has(r#"value="http://192.168.1.5:8080""#);
}

#[tokio::test]
async fn a_bad_address_is_refused_and_kept() {
    let long = format!("https://{}.example", "a".repeat(190));
    let cases = [
        "",
        "pingd.example.com",
        "ftp://pingd.example.com",
        "https://",
        "https://pingd.example.com/path",
        "https://pingd.example.com?x=1",
        "https://user:pw@pingd.example.com",
        r#"https://a"><b>"#,
        long.as_str(),
    ];
    let services = [
        (ADDRESS, "https://pingd.example.com"),
        (NTFY_PATH, "https://ntfy.sh"),
    ];
    for (path, example) in services {
        let app = seeded();
        let before = app.snapshot();
        for typed in cases {
            let page = app.post(ADMIN, path, &saving(typed, "none", &[])).await;
            page.assert_rejected(&format!("看不懂這個網址。例如 {example}，後面不加路徑。"));
            page.assert_has(&format!(r#"value="{}""#, ui::escape(typed)));
            page.assert_lacks("<b>");
        }
        assert_eq!(app.snapshot(), before);
    }
}

#[tokio::test]
async fn an_ntfy_server_on_the_home_network_is_accepted() {
    let app = App::new();
    let fields = saving("http://10.0.0.5:2586/", "none", &[]);
    save(&app, NTFY_PATH, &fields, "ntfy").await;
    assert_eq!(
        setting(&app, "ntfy_url").as_deref(),
        Some("http://10.0.0.5:2586")
    );
    assert_eq!(setting(&app, "ntfy_token"), None);
    let page = app.get(ADMIN, "/settings?saved=ntfy").await;
    page.assert_shows("已儲存 ntfy 的設定，不登入。");
}

#[tokio::test]
async fn a_saved_sign_in_replaces_the_other_and_is_named() {
    let token = [("token", "typedSecret")];
    let password = [("user", "bob"), ("password", "typedSecret")];
    let cases: [SignInCase; 3] = [
        (
            "none",
            &[],
            stored(None, None, None),
            [
                "已儲存 ntfy 的設定，不登入。",
                "ntfy settings saved, without signing in.",
            ],
        ),
        (
            "token",
            &token,
            stored(Some("typedSecret"), None, None),
            [
                "已儲存 ntfy 的設定，用 access token 登入。",
                "ntfy settings saved, signing in with an access token.",
            ],
        ),
        (
            "password",
            &password,
            stored(None, Some("bob"), Some("typedSecret")),
            [
                "已儲存 ntfy 的設定，用使用者名稱和密碼登入。",
                "ntfy settings saved, signing in with a username and password.",
            ],
        ),
    ];
    for from in KINDS {
        for (to, typed, wanted, [zh, en]) in &cases {
            let app = signed_in(from);
            save(&app, NTFY_PATH, &saving(NTFY, to, typed), "ntfy").await;
            assert_eq!(&columns(&app), wanted, "{from} to {to}");
            for (lang, text) in [(Lang::ZhHant, zh), (Lang::En, en)] {
                let page = app.get_in(ADMIN, "/settings?saved=ntfy", lang).await;
                page.assert_shows(text);
                assert_no_secret(&page);
            }
        }
    }
}

#[tokio::test]
async fn an_empty_secret_keeps_the_saved_one_for_the_same_server_and_username() {
    let spaced = format!(" {SAVED_USER} ");
    let slash = format!("{NTFY}/");
    for url in [NTFY, slash.as_str()] {
        let app = signed_in("token");
        let fields = saving(url, "token", &[("token", "")]);
        save(&app, NTFY_PATH, &fields, "ntfy").await;
        assert_eq!(columns(&app), stored(Some(NTFY_TOKEN), None, None), "{url}");

        let app = signed_in("password");
        let fields = saving(url, "password", &[("user", &spaced), ("password", "")]);
        save(&app, NTFY_PATH, &fields, "ntfy").await;
        let kept = stored(None, Some(SAVED_USER), Some(SAVED_PASSWORD));
        assert_eq!(columns(&app), kept, "{url}");
    }
}

#[tokio::test]
async fn a_missing_secret_is_asked_for_and_told_why() {
    let enter_token = ["請輸入 access token。", "Enter the access token."];
    let enter_password = ["請輸入密碼。", "Enter the password."];
    let moved_token = [
        "換了 server，請重新輸入 access token。",
        "The server changed. Enter the access token again.",
    ];
    let moved_password = [
        "換了 server，請重新輸入密碼。",
        "The server changed. Enter the password again.",
    ];
    let renamed = [
        "換了使用者名稱，請重新輸入密碼。",
        "The username changed. Enter the password again.",
    ];
    let cases = [
        ("none", NTFY, "token", "", enter_token),
        ("password", NTFY, "token", "", enter_token),
        ("none", OTHER_SERVER, "token", "", enter_token),
        ("token", OTHER_SERVER, "token", "", moved_token),
        ("token", "http://ntfy.example.com", "token", "", moved_token),
        (
            "token",
            "https://ntfy.example.com:8443",
            "token",
            "",
            moved_token,
        ),
        ("none", NTFY, "password", "bob", enter_password),
        ("token", OTHER_SERVER, "password", "bob", enter_password),
        (
            "password",
            OTHER_SERVER,
            "password",
            SAVED_USER,
            moved_password,
        ),
        ("password", OTHER_SERVER, "password", "bob", moved_password),
        ("password", NTFY, "password", "bob", renamed),
    ];
    for (saved, url, login, user, [zh, en]) in cases {
        let app = signed_in(saved);
        let before = app.snapshot();
        let typed = [("token", ""), ("user", user), ("password", "")];
        let fields = saving(url, login, &typed);
        for (lang, message) in [(Lang::ZhHant, zh), (Lang::En, en)] {
            let page = app.post_in(ADMIN, NTFY_PATH, &fields, lang).await;
            let form = ntfy_form(&page);
            assert_refused_at(&page, login, message);
            assert_kind(&form, login);
            form.assert_field("url", url);
            if login == "password" {
                form.assert_field("user", user);
            }
            assert_no_secret(&page);
            let input = form.tag("input", &[("name", login)]).unwrap();
            for kept in [KEPT, "Saved; leave empty to keep it"] {
                assert!(!input.contains(kept), "{input}");
            }
        }
        assert_eq!(app.snapshot(), before, "{saved} {url} {login} {user}");
    }
}

#[tokio::test]
async fn a_username_or_password_that_cannot_be_sent_is_refused() {
    let no_user = ["請輸入使用者名稱。", "Enter the username."];
    let bad_user = [
        "使用者名稱不能有冒號或控制字元。",
        "A username cannot have colons or control characters.",
    ];
    let bad_password = [
        "密碼不能有控制字元。",
        "A password cannot have control characters.",
    ];
    let cases = [
        ("", "typedSecret", "user", no_user),
        ("   ", "typedSecret", "user", no_user),
        ("a:b", "typedSecret", "user", bad_user),
        ("a\tb", "typedSecret", "user", bad_user),
        ("a\u{7f}b", "typedSecret", "user", bad_user),
        ("bob", "typedSecret\n2", "password", bad_password),
        ("bob", "typedSecret\u{7f}", "password", bad_password),
    ];
    for (user, password, field, [zh, en]) in cases {
        let app = signed_in("password");
        let before = app.snapshot();
        let typed = [("user", user), ("password", password)];
        let fields = saving(NTFY, "password", &typed);
        for (lang, message) in [(Lang::ZhHant, zh), (Lang::En, en)] {
            let page = app.post_in(ADMIN, NTFY_PATH, &fields, lang).await;
            assert_refused_at(&page, field, message);
            assert_no_secret(&page);
        }
        assert_eq!(app.snapshot(), before, "{user:?} {password:?}");
    }
}

#[tokio::test]
async fn only_the_first_error_is_shown() {
    let bad_url = "看不懂這個網址。";
    let cases = [
        ("x", "token", "has space", "", "", "url", bad_url),
        ("x", "password", "", "a:b", "p\n", "url", bad_url),
        (
            NTFY,
            "password",
            "",
            "a:b",
            "p\n",
            "user",
            "使用者名稱不能有冒號",
        ),
        (NTFY, "password", "", "", "", "user", "請輸入使用者名稱。"),
    ];
    for (url, login, token, user, password, field, message) in cases {
        let typed = [("token", token), ("user", user), ("password", password)];
        let fields = saving(url, login, &typed);
        let page = signed_in("none").post(ADMIN, NTFY_PATH, &fields).await;
        assert_refused_at(&page, field, message);
        assert_eq!(page.body.matches(r#"role="alert""#).count(), 1);
    }
}

#[tokio::test]
async fn the_username_is_trimmed_and_the_password_is_not() {
    let app = signed_in("none");
    let typed = [("user", "  bob 王 "), ("password", " p:a ss ")];
    save(&app, NTFY_PATH, &saving(NTFY, "password", &typed), "ntfy").await;
    let wanted = stored(None, Some("bob 王"), Some(" p:a ss "));
    assert_eq!(columns(&app), wanted);
}

#[tokio::test]
async fn a_form_without_a_known_sign_in_saves_nothing() {
    let cases: [&[(&str, &str)]; 8] = [
        &[("token", "")],
        &[("token", "typedSecret")],
        &[("token", ""), ("forget", "1")],
        &[("token", "typedSecret"), ("forget", "1")],
        &[("login", "basic"), ("do", "save")],
        &[("login", "basic"), ("switch", "token")],
        &[("switch", "password")],
        &[("login", "none"), ("switch", "basic")],
    ];
    for saved in KINDS {
        for extra in cases {
            let app = signed_in(saved);
            let before = app.snapshot();
            let mut fields = vec![("url", OTHER_SERVER)];
            fields.extend_from_slice(extra);
            let page = app.post(ADMIN, NTFY_PATH, &fields).await;
            page.assert_ok();
            let form = ntfy_form(&page);
            assert_kind(&form, saved);
            form.assert_field("url", OTHER_SERVER);
            assert_no_secret(&page);
            assert_eq!(app.snapshot(), before, "{saved} {extra:?}");
        }
    }
}

#[tokio::test]
async fn a_switch_shows_the_kind_and_saves_and_checks_nothing() {
    for saved in KINDS {
        for to in KINDS {
            let app = signed_in(saved);
            let before = app.snapshot();
            let mut fields = switching("not a url", to, "typed:user");
            fields.extend([("token", "typedSecret"), ("password", "typedSecret")]);
            for lang in [Lang::ZhHant, Lang::En] {
                let page = app.post_in(ADMIN, NTFY_PATH, &fields, lang).await;
                page.assert_ok();
                page.assert_lacks(r#"role="alert""#);
                assert_no_secret(&page);
                let form = ntfy_form(&page);
                assert_kind(&form, to);
                form.assert_field("url", "not a url");
                form.assert_field("user", "typed:user");
                assert_eq!(page.body.matches(" autofocus").count(), 1);
                let pressed = form.tag("button", &[("value", to)]).unwrap();
                assert!(pressed.contains(" autofocus"), "{pressed}");
            }
            assert_eq!(app.snapshot(), before, "{saved} to {to}");
        }
    }
}

#[tokio::test]
async fn kinds_without_a_username_field_carry_it_hidden() {
    for saved in ["none", "token"] {
        let page = signed_in(saved).get(ADMIN, "/settings").await;
        let form = ntfy_form(&page);
        let hidden = form.tag("input", &[("type", "hidden"), ("name", "user")]);
        assert!(hidden.unwrap().contains(r#" value="""#), "{}", form.body);
    }
    let app = signed_in("password");
    for to in ["none", "token"] {
        let fields = switching(NTFY, to, SAVED_USER);
        let form = ntfy_form(&app.post(ADMIN, NTFY_PATH, &fields).await);
        let hidden = form.tag("input", &[("type", "hidden"), ("name", "user")]);
        let value = format!(r#" value="{SAVED_USER}""#);
        assert!(hidden.unwrap().contains(&value), "{}", form.body);
    }
}

#[tokio::test]
async fn the_sign_in_form_shows_the_fields_of_the_saved_kind() {
    let none_help = [
        "任何人都能發送到 topic 的 server 用這個，例如沒有設定帳號的 ntfy。",
        "For servers where anyone can publish to a topic, such as an ntfy without accounts.",
    ];
    let words = [
        [">登入方式</legend>", ">Sign-in</legend>"],
        [">不登入</button>", ">None</button>"],
        [">Access token</button>", ">Access token</button>"],
        [">帳號密碼</button>", ">Username and password</button>"],
    ];
    for kind in KINDS {
        let app = signed_in(kind);
        for (index, lang) in [Lang::ZhHant, Lang::En].into_iter().enumerate() {
            let page = app.get_in(ADMIN, "/settings", lang).await;
            page.assert_lacks("autofocus");
            assert_no_secret(&page);
            let form = ntfy_form(&page);
            assert_kind(&form, kind);
            for text in words {
                form.assert_has(text[index]);
            }
            form.assert_has(r#"<fieldset class="group"><legend class="visually-hidden">"#);
            for value in KINDS {
                let button = form.tag("button", &[("value", value)]).unwrap();
                assert!(button.contains(" formnovalidate"), "{button}");
            }
            assert_eq!(form.body.contains(none_help[index]), kind == "none");
            let token = form.tag("input", &[("type", "password"), ("name", "token")]);
            let password = form.tag("input", &[("type", "password"), ("name", "password")]);
            assert_eq!(token.is_some(), kind == "token");
            assert_eq!(password.is_some(), kind == "password");
            for secret in token.into_iter().chain(password) {
                assert!(
                    secret.contains(r#"autocomplete="new-password""#),
                    "{secret}"
                );
            }
            if kind == "password" {
                form.assert_field("user", SAVED_USER);
                let user = form.tag("input", &[("name", "user")]).unwrap();
                assert!(user.contains(r#"autocomplete="off""#), "{user}");
                for label in [["使用者名稱", "密碼"], ["Username", "Password"]][index] {
                    form.assert_has(&format!("<label>{label}<input"));
                }
            }
        }
    }
}

#[tokio::test]
async fn enter_saves_because_save_is_the_first_button() {
    for kind in KINDS {
        let page = signed_in(kind).get(ADMIN, "/settings").await;
        let form = ntfy_form(&page);
        let (_, first) = form.body.split_once("<button").unwrap();
        let (first, _) = first.split_once('>').unwrap();
        for part in [
            r#"name="do""#,
            r#"value="save""#,
            r#"class="visually-hidden""#,
            r#"tabindex="-1""#,
            r#"aria-hidden="true""#,
        ] {
            assert!(first.contains(part), "{first}");
        }
    }
}

#[tokio::test]
async fn a_secret_may_be_left_empty_only_where_the_page_says_so() {
    let cases = [
        ("token", NTFY, "token", "", true),
        ("token", OTHER_SERVER, "token", "", false),
        ("token", NTFY, "password", "", false),
        ("none", NTFY, "token", "", false),
        ("password", NTFY, "password", SAVED_USER, true),
        ("password", NTFY, "password", "bob", false),
        ("password", OTHER_SERVER, "password", SAVED_USER, false),
        ("password", NTFY, "token", SAVED_USER, false),
    ];
    for (saved, url, to, user, allowed) in cases {
        let app = signed_in(saved);
        let fields = switching(url, to, user);
        let form = ntfy_form(&app.post(ADMIN, NTFY_PATH, &fields).await);
        let input = form.tag("input", &[("name", to)]).unwrap();
        assert_eq!(input.contains(KEPT), allowed, "{saved} {url} {to} {user}");
    }
}

#[tokio::test]
async fn a_sign_in_over_http_is_warned_about_below_the_fields() {
    let english = "The address uses http://, so the sign-in is sent without encryption.";
    let cases = [
        ("http://ntfy.lan", "token", true),
        ("  HTTP://ntfy.lan ", "password", true),
        ("http://ntfy.lan", "none", false),
        ("https://ntfy.lan", "token", false),
        ("https://ntfy.lan", "password", false),
    ];
    let app = signed_in("none");
    for (url, kind, warned) in cases {
        let fields = switching(url, kind, "bob");
        for (lang, hint) in [(Lang::ZhHant, PLAIN_HINT), (Lang::En, english)] {
            let page = app.post_in(ADMIN, NTFY_PATH, &fields, lang).await;
            assert_eq!(page.text().contains(hint), warned, "{url} {kind}");
        }
    }
    let fields = switching("http://ntfy.lan", "password", "bob");
    let form = ntfy_form(&app.post(ADMIN, NTFY_PATH, &fields).await);
    let field = form.body.find(r#"name="password""#).unwrap();
    let hint = form.body.find(PLAIN_HINT).unwrap();
    let save = form.body.rfind(r#"name="do""#).unwrap();
    assert!(field < hint && hint < save, "{}", form.body);

    let refused = saving("HTTP://ntfy.lan", "token", &[("token", "")]);
    let page = app.post(ADMIN, NTFY_PATH, &refused).await;
    page.assert_shows(PLAIN_HINT);
    app.execute("UPDATE settings SET ntfy_url = 'http://ntfy.lan', ntfy_token = 'tk'");
    app.get(ADMIN, "/settings").await.assert_shows(PLAIN_HINT);
}

#[tokio::test]
async fn the_pushover_token_is_kept_or_replaced() {
    let app = seeded();
    save(&app, PUSHOVER_PATH, &[("token", "")], "pushover").await;
    assert_eq!(
        setting(&app, "pushover_token").as_deref(),
        Some(PUSHOVER_TOKEN)
    );
    save(&app, PUSHOVER_PATH, &[("token", "aNewOne")], "pushover").await;
    assert_eq!(setting(&app, "pushover_token").as_deref(), Some("aNewOne"));
    let page = app.get(ADMIN, "/settings?saved=pushover").await;
    page.assert_shows("已儲存 Pushover 的設定。");
    page.assert_lacks("aNewOne");
}

#[tokio::test]
async fn saving_a_service_forgets_the_refusals_of_its_messages_only() {
    let app = seeded();
    let project = app.project(ADMIN, "nas");
    let check = app.check(project, "backup", State::New);
    for channel in [app.ntfy(project, "phone"), app.pushover(project, "push")] {
        app.execute(&format!(
            "INSERT INTO deliveries (channel_id, check_id, event, at, refused) \
             VALUES ({channel}, {check}, 3, 0, 1)"
        ));
    }
    let still_refused = "SELECT coalesce(sum(channels.kind), 0) FROM deliveries \
         JOIN channels ON channels.id = deliveries.channel_id WHERE refused = 1";
    save(&app, PUSHOVER_PATH, &[("token", "aNewOne")], "pushover").await;
    assert_eq!(app.number(still_refused), 1);
    save(&app, NTFY_PATH, &saving(NTFY, "none", &[]), "ntfy").await;
    assert_eq!(app.number(still_refused), 0);
}

#[tokio::test]
async fn pushover_needs_a_token_the_first_time() {
    let app = App::new();
    let page = app.post(ADMIN, PUSHOVER_PATH, &[("token", "")]).await;
    page.assert_rejected("請輸入 API token。");
    assert_eq!(setting(&app, "pushover_token"), None);
    let english = app
        .post_in(ADMIN, PUSHOVER_PATH, &[("token", "")], Lang::En)
        .await;
    english.assert_rejected("Enter the API token.");
}

#[tokio::test]
async fn a_token_that_cannot_be_sent_is_refused_and_not_shown() {
    let message = "token 只能用英文字母、數字和符號，最多 200 個字元。";
    let long = "t".repeat(201);
    for typed in ["has\nnewline", "tök\u{e9}n", long.as_str()] {
        let app = seeded();
        let before = app.snapshot();
        for path in [NTFY_PATH, PUSHOVER_PATH] {
            let fields = saving(NTFY, "token", &[("token", typed)]);
            let page = app.post(ADMIN, path, &fields).await;
            page.assert_rejected(message);
            page.assert_lacks(typed);
        }
        assert_eq!(app.snapshot(), before);
    }
}

#[tokio::test]
async fn a_code_that_does_not_match_the_settings_shows_nothing() {
    let empty = App::new();
    for code in ["address", "ntfy", "ntfy-token-removed", "pushover", "bogus"] {
        let page = empty.get(ADMIN, &format!("/settings?saved={code}")).await;
        page.assert_ok();
        page.assert_lacks(r#"role="status""#);
    }
    let full = seeded();
    for code in ["ntfy-token-removed", "bogus"] {
        let page = full.get(ADMIN, &format!("/settings?saved={code}")).await;
        page.assert_lacks(r#"role="status""#);
        page.assert_hides("移除原本的 access token");
    }
}

#[tokio::test]
async fn a_refused_setting_opens_at_its_form() {
    let app = seeded();
    app.get(ADMIN, "/settings").await.assert_lacks("autofocus");
    let cases = [
        (ADDRESS, "url", "x", "https://pingd.example.com"),
        (NTFY_PATH, "url", "x", "https://ntfy.sh"),
    ];
    for (path, name, typed, example) in cases {
        let fields = [(name, typed), ("login", "none")];
        let page = app.post(ADMIN, path, &fields).await;
        assert_eq!(page.body.matches(" autofocus").count(), 1, "{path}");
        let input = page.tag("input", &[("placeholder", example)]).unwrap();
        assert!(input.contains(" autofocus"), "{input}");
    }
    let fields = [("token", "has space")];
    let page = app.post(ADMIN, "/settings/pushover", &fields).await;
    assert_eq!(page.body.matches(" autofocus").count(), 1);
    let (_, form) = page
        .body
        .split_once(r#"action="/settings/pushover""#)
        .unwrap();
    assert!(form.contains(" autofocus"), "{form}");
}

#[tokio::test]
async fn a_refused_setting_is_told_at_its_field() {
    let app = seeded();
    let cases = [
        (ADDRESS, "url", vec![("url", "x")]),
        (NTFY_PATH, "url", saving("x", "none", &[])),
        (
            NTFY_PATH,
            "token",
            saving(NTFY, "token", &[("token", "has space")]),
        ),
        ("/settings/pushover", "token", vec![("token", "has space")]),
    ];
    for (path, field, fields) in cases {
        let page = app.post(ADMIN, path, &fields).await;
        assert_eq!(page.body.matches(" autofocus").count(), 1, "{path}");
        assert_eq!(page.body.matches(r#"aria-invalid="true""#).count(), 1);
        page.assert_has(&format!(r#"<p role="alert" id="{field}-error">"#));
        let input = page.tag("input", &[("aria-invalid", "true")]).unwrap();
        let name = format!(r#"name="{field}""#);
        let described = format!(r#"aria-describedby="{field}-error"#);
        assert!(input.contains(&name), "{input}");
        assert!(input.contains(&described), "{input}");
        assert!(input.contains(" autofocus"), "{input}");
    }
}

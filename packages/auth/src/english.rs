use crate::Viewer;
use crate::admin::tests::{
    action_path, add_admin_without_password, changed_during_reauth, confirmed, mistaken, user_path,
};
use crate::admin_page::{
    Done as AdminDone, PageContext, SectionAlert, UserView, Verdicts, WRONG_ADMIN_PASSWORD,
    refusal_alert, user_page,
};
use crate::authz::{AdminAction, Reauth, Refusal, TargetContext, Verdict};
use crate::password_policy::PasswordProblem;
use crate::routes::now;
use crate::routes::tests::{
    Reply, TestApp, VALID_PASSWORD, WRONG_CODE, app_with_alice, from_trusted_proxy, get_request,
    get_request_in, into_reply, login_body, password_change_body, post_request, post_request_in,
    setup_body, test_home, test_shell, with_cookie, with_remote_user,
};
use crate::routes::wait_message;
use crate::users::{OtherAdmins, User};
use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::routing::get;
use tower::ServiceExt;
use ui::{Lang, time_element};

const TEMP: &str = "k7q2xmd4ra5tw3hp";
const NEW_PASSWORD: &str = "fresh-horse-battery";
const HOUR: i64 = 3_600;
const NOW: i64 = 1_766_200_000;

fn assert_english(html: &str, texts: &[&str]) {
    assert!(
        html.contains(r#"<html lang="en">"#),
        "page is not marked English"
    );
    ui::assert_no_chinese(html);
    ui::assert_contract(html);
    for text in texts {
        assert!(html.contains(text), "missing English text: {text}");
    }
}

async fn en_get(app: &TestApp, uri: &str) -> Reply {
    app.send(get_request_in(uri, Lang::En), "").await
}

async fn en_get_as(app: &TestApp, cookie: &str, uri: &str) -> Reply {
    app.send(with_cookie(get_request_in(uri, Lang::En), cookie), "")
        .await
}

async fn en_post(app: &TestApp, uri: &str, body: &str) -> Reply {
    app.send(post_request_in(uri, Lang::En), body).await
}

async fn en_post_as(app: &TestApp, cookie: &str, uri: &str, body: &str) -> Reply {
    app.send(with_cookie(post_request_in(uri, Lang::En), cookie), body)
        .await
}

fn temp_expiry_of(app: &TestApp, name: &str) -> i64 {
    app.state
        .lock_db()
        .query_row(
            "SELECT temp_password_expires_at FROM users WHERE username = ?1",
            [name],
            |row| row.get(0),
        )
        .unwrap()
}

fn team_app() -> TestApp {
    let app = app_with_alice();
    app.add_user_with_password("bob", VALID_PASSWORD);
    app
}

fn set_password_body(new: &str, confirmation: &str) -> String {
    format!("new_password={new}&new_password_confirmation={confirmation}")
}

async fn signed_in_with_temp(app: &TestApp, name: &str) -> String {
    let reply = en_post(app, "/login", &login_body(name, TEMP)).await;
    reply.session_cookie()
}

fn person(id: i64, username: &str) -> User {
    User {
        id,
        username: username.to_owned(),
        password_hash: Some("fixture-hash".to_owned()),
        is_admin: false,
        must_change_password: false,
        temp_password_expires_at: None,
        disabled_at: None,
    }
}

fn disabled(user: User) -> User {
    User {
        disabled_at: Some(NOW),
        ..user
    }
}

fn natural_verdicts(admin: &User, target: &User, reauth: Reauth) -> Verdicts {
    Verdicts::of(&TargetContext {
        admin,
        target,
        other_admins: OtherAdmins {
            total: 0,
            with_password: 0,
        },
        reauth,
    })
}

struct Direct<'a> {
    admin: &'a User,
    target: &'a User,
    reauth: Reauth,
    verdicts: Verdicts,
    status: Option<AdminDone>,
    alert: Option<SectionAlert<'a>>,
}

impl Direct<'_> {
    fn render(self) -> String {
        let page = PageContext {
            shell: test_shell,
            viewer: Viewer {
                can_log_out: true,
                is_admin: true,
                lang: Lang::En,
            },
            reauth: self.reauth,
        };
        user_page(&UserView {
            page,
            admin: self.admin,
            target: self.target,
            verdicts: self.verdicts,
            status: self.status,
            alert: self.alert,
            now: NOW,
        })
        .0
    }
}

fn direct<'a>(admin: &'a User, target: &'a User) -> Direct<'a> {
    Direct {
        admin,
        target,
        reauth: Reauth::Password,
        verdicts: natural_verdicts(admin, target, Reauth::Password),
        status: None,
        alert: None,
    }
}

#[tokio::test]
async fn login_page_is_english() {
    let app = app_with_alice();
    let reply = en_get(&app, "/login").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_english(&reply.body, &["Sign in", "Username", "Password"]);
}

#[tokio::test]
async fn login_page_stays_chinese_for_a_zh_request() {
    let app = app_with_alice();
    let reply = app.send(get_request("/login"), "").await;
    assert!(reply.body.contains(r#"<html lang="zh-Hant">"#));
    assert!(reply.body.contains("登入"));
    assert!(!reply.body.contains("Sign in"));
}

#[tokio::test]
async fn failed_login_is_english() {
    let app = app_with_alice();
    let reply = en_post(&app, "/login", &login_body("alice", "wrong-password")).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_english(&reply.body, &["Wrong username or password"]);
}

#[tokio::test]
async fn rejected_temp_password_is_english() {
    let app = app_with_alice();
    app.add_user_with_password("bob", TEMP);
    app.set_user_flag(
        "bob",
        "must_change_password = 1, temp_password_expires_at = 1",
    );
    let reply = en_post(&app, "/login", &login_body("bob", TEMP)).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_english(
        &reply.body,
        &["The temporary password no longer works. Ask an admin for a new one."],
    );
}

#[tokio::test]
async fn setup_page_is_english() {
    let app = TestApp::awaiting_setup();
    let reply = en_get(&app, "/setup").await;
    assert_english(
        &reply.body,
        &[
            "<h1>Create the first user</h1>",
            "<label>Confirm password<input ",
            r#"<button type="submit">Create</button>"#,
        ],
    );
}

#[tokio::test]
async fn failed_setup_is_english() {
    let app = TestApp::awaiting_setup();
    let body = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, WRONG_CODE);
    let reply = en_post(&app, "/setup", &body).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_english(
        &reply.body,
        &["Could not create the user. Check every field and the setup code."],
    );
}

#[tokio::test]
async fn set_password_page_is_english() {
    let app = app_with_alice();
    app.add_user_with_password("bob", TEMP);
    app.set_user_flag(
        "bob",
        &format!(
            "must_change_password = 1, temp_password_expires_at = {}",
            now() + HOUR
        ),
    );
    let cookie = signed_in_with_temp(&app, "bob").await;
    let reply = en_get_as(&app, &cookie, "/account/set-password").await;
    assert_english(
        &reply.body,
        &[
            "<h1>Set a new password</h1>",
            r#"<button type="submit">Set password</button>"#,
            "You signed in with a temporary password. Set your own password to continue.",
            "At least 8 characters. It cannot contain your username, be a common password, or match the temporary password.",
        ],
    );
}

#[tokio::test]
async fn set_password_errors_are_english() {
    let rows = [
        (
            set_password_body(TEMP, &format!("other-{TEMP}")),
            "The new passwords do not match",
        ),
        (
            set_password_body(TEMP, TEMP),
            "The new password cannot match the temporary password",
        ),
    ];
    let app = app_with_alice();
    app.add_user_with_password("bob", TEMP);
    app.set_user_flag(
        "bob",
        &format!(
            "must_change_password = 1, temp_password_expires_at = {}",
            now() + HOUR
        ),
    );
    let cookie = signed_in_with_temp(&app, "bob").await;
    for (body, text) in rows {
        let reply = en_post_as(&app, &cookie, "/account/set-password", &body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{text}");
        assert_english(&reply.body, &[text]);
    }
}

#[tokio::test]
async fn account_page_is_english_with_one_device() {
    let app = app_with_alice();
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, "/account").await;
    assert_english(
        &reply.body,
        &[
            "Change password",
            "Current password",
            "New password",
            "Confirm new password",
            "At least 8 characters. It cannot contain your username or be a common password.",
            "Changing it signs out all other browsers.",
            "Signed-in browsers",
            "Unknown browser",
            "This browser",
            "No other browsers are signed in.",
        ],
    );
}

#[tokio::test]
async fn account_page_lists_other_devices_in_english() {
    let app = app_with_alice();
    let cookie = app.session_cookie_with_device("alice", "");
    app.session_cookie_with_device("alice", "Firefox · macOS");
    let reply = en_get_as(&app, &cookie, "/account").await;
    assert_english(
        &reply.body,
        &[
            "Unknown browser",
            "This browser",
            "Firefox · macOS",
            "Sign out",
            ": Firefox · macOS",
            "Sign out all other browsers",
        ],
    );
}

#[tokio::test]
async fn account_done_messages_are_english() {
    let rows = [
        (
            "password",
            "Password changed. All other browsers are signed out.",
        ),
        ("device", "1 browser signed out."),
        ("others", "All other browsers are signed out."),
    ];
    let app = app_with_alice();
    let cookie = app.session_cookie_for("alice");
    for (done, text) in rows {
        let reply = en_get_as(&app, &cookie, &format!("/account?done={done}")).await;
        assert_english(&reply.body, &[text]);
    }
}

#[tokio::test]
async fn account_password_errors_are_english() {
    let rows = [
        (
            password_change_body(VALID_PASSWORD, NEW_PASSWORD, "other-horse-battery"),
            "The new passwords do not match",
        ),
        (
            password_change_body(VALID_PASSWORD, "abc1234", "abc1234"),
            "The password needs at least 8 characters",
        ),
        (
            password_change_body("wrong-current-pass", NEW_PASSWORD, NEW_PASSWORD),
            "Wrong current password",
        ),
    ];
    let app = app_with_alice();
    let cookie = app.session_cookie_for("alice");
    for (body, text) in rows {
        let reply = en_post_as(&app, &cookie, "/account/password", &body).await;
        assert_english(&reply.body, &[text]);
    }
}

#[tokio::test]
async fn users_page_is_english() {
    let app = team_app();
    app.add_passwordless_user("dave");
    app.add_user_with_password("eve", VALID_PASSWORD);
    app.set_user_flag("eve", "must_change_password = 1");
    app.add_user_with_password("frank", VALID_PASSWORD);
    app.set_user_flag(
        "frank",
        "must_change_password = 1, temp_password_expires_at = 1",
    );
    app.set_user_flag("bob", &format!("disabled_at = {}", now()));
    let expires_at = now() + HOUR;
    app.add_user_with_password("gina", VALID_PASSWORD);
    app.set_user_flag(
        "gina",
        &format!("must_change_password = 1, temp_password_expires_at = {expires_at}"),
    );
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, "/account/users").await;
    assert_english(
        &reply.body,
        &[
            "Add user",
            "admin · You",
            "Disabled",
            "No password",
            "Has to set a new password",
            "Temporary password expired",
            &format!(
                "Temporary password valid until {}",
                time_element(expires_at)
            ),
        ],
    );
}

#[tokio::test]
async fn new_user_page_is_english() {
    let app = team_app();
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, "/account/users/new").await;
    assert_english(
        &reply.body,
        &[
            "Add user",
            "Username",
            "Your password",
            "Enter your password again to confirm it is you.",
            "The app creates a one-time temporary password and shows it to you once.",
            "Back to users",
        ],
    );
}

#[tokio::test]
async fn new_user_errors_are_english() {
    let rows = [
        (confirmed("username="), "Enter a username"),
        (confirmed("username=bob"), "This username is taken"),
        (mistaken("username=carol"), "Wrong password"),
    ];
    let app = team_app();
    let cookie = app.session_cookie_for("alice");
    for (body, text) in rows {
        let reply = en_post_as(&app, &cookie, "/account/users", &body).await;
        assert_english(&reply.body, &[text]);
    }
}

#[tokio::test]
async fn created_temp_password_page_is_english() {
    let app = team_app();
    let cookie = app.session_cookie_for("alice");
    let reply = en_post_as(
        &app,
        &cookie,
        "/account/users",
        &confirmed("username=carol"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_english(
        &reply.body,
        &[
            "User added",
            "carol was added.",
            "Temporary password",
            "It is shown only once and is gone when you leave this page. Give it to carol in a safe way.",
            &format!(
                "Valid until {}, for one sign-in. carol must then set a new password.",
                time_element(temp_expiry_of(&app, "carol"))
            ),
        ],
    );
}

#[tokio::test]
async fn reset_temp_password_page_is_english() {
    let app = team_app();
    let cookie = app.session_cookie_for("alice");
    let uri = format!("{}/password", user_path(&app, "bob"));
    let reply = en_post_as(&app, &cookie, &uri, &confirmed("")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_english(
        &reply.body,
        &[
            "Password reset",
            "The password of bob was reset. bob is signed out on all devices.",
            "for one sign-in. bob must then set a new password.",
        ],
    );
}

#[tokio::test]
async fn reset_without_old_password_page_is_english() {
    let app = team_app();
    app.add_passwordless_user("dave");
    let cookie = app.session_cookie_for("alice");
    let uri = format!("{}/password", user_path(&app, "dave"));
    let reply = en_post_as(&app, &cookie, &uri, &confirmed("")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_english(
        &reply.body,
        &[
            "Password reset",
            "dave has a temporary password now.",
            "for one sign-in. dave must then set a new password.",
        ],
    );
}

#[tokio::test]
async fn forbidden_page_is_english() {
    let app = team_app();
    let cookie = app.session_cookie_for("bob");
    let reply = en_get_as(&app, &cookie, "/account/users").await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_english(
        &reply.body,
        &[
            "Not allowed",
            "Only admins can manage users.",
            "Back to home",
        ],
    );
}

#[tokio::test]
async fn disabled_forward_auth_user_sees_english_page() {
    let app = TestApp::forward_auth();
    app.add_passwordless_user("alice");
    app.add_passwordless_user("bob");
    app.set_user_flag("bob", "disabled_at = 1");
    let builder = with_remote_user(from_trusted_proxy(get_request_in("/", Lang::En)), "bob");
    let reply = app.send(builder, "").await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_english(
        &reply.body,
        &[
            "Account disabled",
            "An admin disabled your account. You cannot use this app.",
            "To get it back, contact an admin.",
        ],
    );
}

#[tokio::test]
async fn normal_user_page_is_english() {
    let app = team_app();
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, &user_path(&app, "bob")).await;
    assert_english(
        &reply.body,
        &[
            "Reset password",
            "Create temporary password",
            "Make admin",
            "bob will be able to manage all users.",
            "Disable user",
            "This signs bob out on all devices and blocks new sign-ins. The data of bob is kept, and you can enable bob later.",
        ],
    );
}

#[tokio::test]
async fn disabled_user_page_is_english() {
    let app = team_app();
    let disabled_at = now() - HOUR;
    app.set_user_flag("bob", &format!("disabled_at = {disabled_at}"));
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, &user_path(&app, "bob")).await;
    assert_english(
        &reply.body,
        &[
            "Disabled",
            "Enable user",
            &format!(
                "bob was disabled on {} and cannot sign in. Once enabled, bob can sign in again.",
                time_element(disabled_at)
            ),
            "To make bob an admin, enable bob first.",
            "A reset does not enable bob.",
        ],
    );
}

#[tokio::test]
async fn admin_user_page_is_english() {
    let app = team_app();
    app.make_admin("bob");
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, &user_path(&app, "bob")).await;
    assert_english(
        &reply.body,
        &[
            "Remove admin role",
            "bob will no longer manage users.",
            "An admin cannot be disabled. To disable bob, remove the admin role first.",
        ],
    );
}

#[tokio::test]
async fn yourself_as_only_admin_page_is_english() {
    let app = app_with_alice();
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, &user_path(&app, "alice")).await;
    assert_english(
        &reply.body,
        &[
            "You are the only admin and must stay one.",
            r#"To change your own password, go to <a href="/account">Account</a>."#,
        ],
    );
}

#[tokio::test]
async fn yourself_with_admin_without_password_page_is_english() {
    let app = app_with_alice();
    add_admin_without_password(&app, "carol");
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, &user_path(&app, "alice")).await;
    assert_english(
        &reply.body,
        &[
            "No other admin has a password. You are the only admin who can sign in and must stay one.",
        ],
    );
}

#[tokio::test]
async fn yourself_with_another_admin_page_is_english() {
    let app = app_with_alice();
    app.add_user_with_password("carol", VALID_PASSWORD);
    app.make_admin("carol");
    let cookie = app.session_cookie_for("alice");
    let reply = en_get_as(&app, &cookie, &user_path(&app, "alice")).await;
    assert_english(
        &reply.body,
        &[
            "Remove admin role",
            "You will no longer manage users and will return to the home page.",
        ],
    );
}

#[tokio::test]
async fn disabled_passwordless_user_joins_its_sentences_in_english() {
    let app = TestApp::new(None);
    app.add_user_with_password("root", VALID_PASSWORD);
    app.make_admin("root");
    app.add_passwordless_user("alice");
    app.set_user_flag("alice", &format!("disabled_at = {}", now()));
    let cookie = app.session_cookie_for("root");
    let reply = en_get_as(&app, &cookie, &user_path(&app, "alice")).await;
    assert_english(
        &reply.body,
        &[
            "alice has no password. With a temporary password, alice can sign in. A reset does not enable alice.",
            "No password",
            "Disabled",
        ],
    );
}

#[test]
fn allowed_admin_sections_read_in_english() {
    let root = person(1, "root");
    let bob = disabled(person(2, "bob"));
    let rows = [
        (
            AdminAction::Reset,
            "Reset password",
            "Create a new temporary password for bob. It signs bob out on all devices, and the old password stops working.",
            "Create temporary password",
        ),
        (
            AdminAction::Promote,
            "Make admin",
            "bob will be able to manage all users.",
            "Make admin",
        ),
        (
            AdminAction::Demote,
            "Remove admin role",
            "bob will no longer manage users.",
            "Remove admin role",
        ),
        (
            AdminAction::Disable,
            "Disable user",
            "This signs bob out on all devices and blocks new sign-ins. The data of bob is kept, and you can enable bob later.",
            "Disable user",
        ),
        (
            AdminAction::Enable,
            "Enable user",
            "and cannot sign in. Once enabled, bob can sign in again.",
            "Enable user",
        ),
    ];
    for (action, heading, text, button) in rows {
        let mut page = direct(&root, &bob);
        page.verdicts = page.verdicts.with(action, Verdict::Allowed);
        let heading = format!("<h2>{heading}</h2>");
        let button = format!(r#"<button type="submit">{button}</button>"#);
        assert_english(&page.render(), &[&heading, text, &button]);
    }
}

#[test]
fn refused_admin_sections_read_in_english() {
    let root = person(1, "root");
    let bob = disabled(person(2, "bob"));
    let rows = [
        (
            AdminAction::Demote,
            Refusal::LastAdmin,
            false,
            "The only admin must stay one.",
        ),
        (
            AdminAction::Demote,
            Refusal::LastAdmin,
            true,
            "You are the only admin and must stay one.",
        ),
        (
            AdminAction::Demote,
            Refusal::NoOtherAdminCanSignIn,
            true,
            "No other admin has a password. You are the only admin who can sign in and must stay one.",
        ),
        (
            AdminAction::Disable,
            Refusal::TargetIsAdmin,
            false,
            "An admin cannot be disabled. To disable bob, remove the admin role first.",
        ),
        (
            AdminAction::Promote,
            Refusal::TargetDisabled,
            false,
            "To make bob an admin, enable bob first.",
        ),
    ];
    for (action, refusal, is_self, text) in rows {
        let admin = if is_self { bob.clone() } else { root.clone() };
        let mut page = direct(&admin, &bob);
        page.verdicts = page.verdicts.with(action, Verdict::Refused(refusal));
        assert_english(&page.render(), &[text]);
    }
}

#[test]
fn refusal_alerts_are_english() {
    let rows = [
        (
            Refusal::LastAdmin,
            "This is the only admin and must stay one.",
        ),
        (
            Refusal::NoOtherAdminCanSignIn,
            "No other admin can sign in, so this one must stay.",
        ),
        (
            Refusal::TargetIsAdmin,
            "An admin cannot be disabled. To disable bob, remove the admin role first.",
        ),
        (
            Refusal::TargetDisabled,
            "To make bob an admin, enable bob first.",
        ),
    ];
    for (refusal, text) in rows {
        assert_eq!(refusal_alert(refusal, "bob", Lang::En), text);
    }
}

#[test]
fn password_problems_are_english() {
    let rows = [
        (
            PasswordProblem::TooShort,
            "The password needs at least 8 characters",
        ),
        (
            PasswordProblem::ContainsUsername,
            "The password cannot contain the username",
        ),
        (
            PasswordProblem::Common,
            "This password is too common. Choose another one.",
        ),
    ];
    for (problem, text) in rows {
        assert_eq!(problem.message().get(Lang::En), text);
    }
}

#[test]
fn admin_done_messages_are_english() {
    let root = person(1, "root");
    let bob = person(2, "bob");
    let rows = [
        (
            AdminDone::Promoted,
            Reauth::Password,
            "bob is now an admin.",
        ),
        (
            AdminDone::Demoted,
            Reauth::Password,
            "bob is no longer an admin.",
        ),
        (
            AdminDone::Disabled,
            Reauth::Password,
            "bob is disabled and signed out on all devices.",
        ),
        (AdminDone::Disabled, Reauth::Proxy, "bob is disabled."),
        (
            AdminDone::Enabled,
            Reauth::Password,
            "bob is enabled and can sign in again.",
        ),
    ];
    for (status, reauth, text) in rows {
        let page = Direct {
            reauth,
            verdicts: natural_verdicts(&root, &bob, reauth),
            status: Some(status),
            ..direct(&root, &bob)
        };
        assert_english(&page.render(), &[text]);
    }
}

#[test]
fn wrong_admin_password_section_alert_is_english() {
    let root = person(1, "root");
    let bob = person(2, "bob");
    let page = Direct {
        alert: Some(SectionAlert {
            action: AdminAction::Promote,
            message: WRONG_ADMIN_PASSWORD.get(Lang::En),
        }),
        ..direct(&root, &bob)
    };
    assert_english(&page.render(), &["Wrong password"]);
}

#[test]
fn wait_messages_are_english() {
    let rows = [
        (5, "Too many attempts. Try again in 5 sec."),
        (120, "Too many attempts. Try again in 2 min."),
    ];
    for (seconds, text) in rows {
        assert_eq!(wait_message(seconds, Lang::En), text);
    }
}

#[tokio::test]
async fn throttled_requests_are_english() {
    let account_app = app_with_alice();
    let account_cookie = account_app.session_cookie_for("alice");
    let admin_app = team_app();
    let admin_cookie = admin_app.session_cookie_for("alice");
    let rows = [
        (
            app_with_alice(),
            String::new(),
            "/login",
            login_body("alice", "wrong-password"),
        ),
        (
            TestApp::awaiting_setup(),
            String::new(),
            "/setup",
            setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, WRONG_CODE),
        ),
        (
            account_app,
            account_cookie,
            "/account/password",
            password_change_body("wrong-current-pass", NEW_PASSWORD, NEW_PASSWORD),
        ),
        (
            admin_app,
            admin_cookie,
            "/account/users",
            mistaken("username=carol"),
        ),
    ];
    for (app, cookie, uri, body) in rows {
        en_post_as(&app, &cookie, uri, &body).await;
        let reply = en_post_as(&app, &cookie, uri, &body).await;
        assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS, "{uri}");
        assert_english(&reply.body, &["Too many attempts. Try again in 1 sec."]);
    }
}

#[tokio::test]
async fn refusal_after_post_is_english() {
    let app = app_with_alice();
    let cookie = app.session_cookie_for("alice");
    let uri = action_path(&app, "alice", "demote");
    let reply = en_post_as(&app, &cookie, &uri, &confirmed("")).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_english(&reply.body, &["This is the only admin and must stay one."]);
}

#[tokio::test]
async fn admin_lost_during_reauth_sees_english_page() {
    let app = team_app();
    let cookie = app.session_cookie_for("alice");
    let uri = action_path(&app, "bob", "password");
    let request = with_cookie(post_request_in(&uri, Lang::En), &cookie);
    let reply =
        changed_during_reauth(&app, request, &confirmed(""), || app.make_ordinary("alice")).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_english(&reply.body, &["Only admins can manage users."]);
}

#[tokio::test]
async fn name_taken_during_reauth_is_english() {
    let app = app_with_alice();
    let cookie = app.session_cookie_for("alice");
    let request = with_cookie(post_request_in("/account/users", Lang::En), &cookie);
    let reply = changed_during_reauth(&app, request, &confirmed("username=carol"), || {
        app.add_passwordless_user("carol")
    })
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_english(&reply.body, &["This username is taken"]);
}

#[tokio::test]
async fn disabled_page_from_the_extractor_is_english() {
    let app = TestApp::forward_auth();
    app.add_passwordless_user("alice");
    app.add_passwordless_user("bob");
    app.set_user_flag("bob", "disabled_at = 1");
    let ungated = Router::new()
        .route("/", get(test_home))
        .with_state(app.state.clone());
    let request = with_remote_user(from_trusted_proxy(get_request_in("/", Lang::En)), "bob");
    let response = ungated.oneshot(request.body(Body::empty()).unwrap());
    let reply = into_reply(response.await.unwrap()).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_english(&reply.body, &["<h1>Account disabled</h1>"]);
}

#[tokio::test]
async fn proxy_reauth_hint_is_english() {
    let app = TestApp::forward_auth();
    app.add_passwordless_user("alice");
    app.make_admin("alice");
    app.add_passwordless_user("bob");
    let uri = user_path(&app, "bob");
    let request = from_trusted_proxy(get_request_in(&uri, Lang::En));
    let reply = app.send(with_remote_user(request, "alice"), "").await;
    assert_english(&reply.body, &["The proxy confirms who you are."]);
}

#[tokio::test]
async fn device_line_keeps_the_order_of_its_times_in_english() {
    let app = app_with_alice();
    let cookie = app.session_cookie_with_device("alice", "");
    app.session_cookie_with_device("alice", "Firefox");
    let created_at = now() - 2 * HOUR;
    let last_seen_at = now() - HOUR;
    app.state
        .lock_db()
        .execute(
            "UPDATE sessions SET created_at = ?1, last_seen_at = ?2 WHERE device = 'Firefox'",
            [created_at, last_seen_at],
        )
        .unwrap();
    let reply = en_get_as(&app, &cookie, "/account").await;
    let line = format!(
        "Signed in {}, last used {}",
        time_element(created_at),
        time_element(last_seen_at)
    );
    assert_english(&reply.body, &[&line]);
}

#[tokio::test]
async fn failed_setup_keeps_its_chinese_wording() {
    let app = TestApp::awaiting_setup();
    let body = setup_body("alice", VALID_PASSWORD, VALID_PASSWORD, WRONG_CODE);
    let reply = app.send(post_request("/setup"), &body).await;
    let wording = "無法建立使用者，請確認所有欄位與 setup code 都正確";
    assert!(reply.body.contains(wording));
}

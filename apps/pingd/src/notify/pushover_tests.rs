use super::ntfy_tests::{Reply, Server, client, message};
use super::pushover::{Target, send};
use super::{Message, Sent};
use crate::store::channels::Problem;

const USER: &str = "uQiRzpo4DXghDmr9QzzfQu27cmVRsG";

async fn post(server: &Server, message: &Message) -> Sent {
    let url = format!("{}/1/messages.json", server.url);
    let target = Target {
        url: &url,
        token: "app_token",
        user: USER,
    };
    send(&client(), &target, message).await
}

#[tokio::test]
async fn a_message_is_posted_as_a_form() {
    let server = Server::start(|_| Reply::ok()).await;
    assert_eq!(post(&server, &message()).await, Sent::Delivered);
    let request = server.requests().remove(0);
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(request.form("token").as_deref(), Some("app_token"));
    assert_eq!(request.form("user").as_deref(), Some(USER));
    assert_eq!(request.form("title"), Some(message().title));
    assert_eq!(request.form("message"), Some(message().text));
    assert_eq!(request.form("url"), message().link);
}

#[tokio::test]
async fn a_4xx_answer_is_a_refusal() {
    for status in [400, 401, 404, 429] {
        let server = Server::start(move |_| Reply::status(status)).await;
        let sent = post(&server, &message()).await;
        assert_eq!(sent, Sent::Failed(Problem::Refused(status)));
    }
}

#[tokio::test]
async fn a_5xx_answer_is_a_status_to_retry() {
    for status in [500, 503] {
        let server = Server::start(move |_| Reply::status(status)).await;
        let sent = post(&server, &message()).await;
        assert_eq!(sent, Sent::Failed(Problem::Status(status)));
    }
}

#[tokio::test]
async fn a_200_without_status_1_is_not_delivered() {
    for body in ["", "{\"status\":0,\"errors\":[\"x\"]}", "<html></html>"] {
        let server = Server::start(move |_| Reply {
            body,
            ..Reply::status(200)
        })
        .await;
        let sent = post(&server, &message()).await;
        assert!(matches!(sent, Sent::Failed(_)), "{body}: {sent:?}");
    }
}

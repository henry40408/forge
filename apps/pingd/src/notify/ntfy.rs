use super::{Message, Sent, client};
use crate::store::channels::Problem;
use reqwest::header::CONTENT_TYPE;
use reqwest::{Client, StatusCode};
use std::fmt::Write;

pub struct Target<'a> {
    pub url: &'a str,
    pub token: Option<&'a str>,
    pub topic: &'a str,
}

pub async fn send(client: &Client, target: &Target<'_>, message: &Message) -> Sent {
    let mut request = client
        .post(target.url)
        .header(CONTENT_TYPE, "application/json")
        .body(body(target.topic, message));
    if let Some(token) = target.token {
        request = request.bearer_auth(token);
    }
    match request.send().await {
        Ok(response) if response.status() == StatusCode::OK => Sent::Delivered,
        Ok(response) => Sent::Failed(Problem::Status(response.status().as_u16())),
        Err(error) => client::failed(error),
    }
}

fn body(topic: &str, message: &Message) -> String {
    let tag = if message.good {
        "white_check_mark"
    } else {
        "warning"
    };
    let click = message
        .link
        .as_deref()
        .map(|link| format!(",\"click\":{}", quoted(link)))
        .unwrap_or_default();
    format!(
        "{{\"topic\":{},\"title\":{},\"message\":{},\"tags\":[\"{tag}\"]{click}}}",
        quoted(topic),
        quoted(&message.title),
        quoted(&message.text),
    )
}

fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            control if control < ' ' => {
                let _ = write!(quoted, "\\u{:04x}", u32::from(control));
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

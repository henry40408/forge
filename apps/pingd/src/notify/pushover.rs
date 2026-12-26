use super::{Message, Sent, client};
use crate::store::channels::Problem;
use reqwest::header::CONTENT_TYPE;
use reqwest::{Client, Response, StatusCode};
use url::form_urlencoded::Serializer;

pub struct Target<'a> {
    pub url: &'a str,
    pub token: &'a str,
    pub user: &'a str,
}

pub async fn send(client: &Client, target: &Target<'_>, message: &Message) -> Sent {
    let request = client
        .post(target.url)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form(target, message));
    match request.send().await {
        Ok(response) => judge(response).await,
        Err(error) => client::failed(error),
    }
}

async fn judge(response: Response) -> Sent {
    let status = response.status();
    if status.is_client_error() {
        return Sent::Failed(Problem::Refused(status.as_u16()));
    }
    if status != StatusCode::OK {
        return Sent::Failed(Problem::Status(status.as_u16()));
    }
    match client::read_answer(response).await {
        Ok(answer) if accepted(&answer) => Sent::Delivered,
        Ok(_) => Sent::Failed(Problem::Refused(status.as_u16())),
        Err(error) => client::failed(error),
    }
}

fn form(target: &Target<'_>, message: &Message) -> String {
    let mut form = Serializer::new(String::new());
    form.append_pair("token", target.token)
        .append_pair("user", target.user)
        .append_pair("title", &message.title)
        .append_pair("message", &message.text);
    if let Some(link) = &message.link {
        form.append_pair("url", link);
    }
    form.finish()
}

fn accepted(answer: &[u8]) -> bool {
    const KEY: &[u8] = b"\"status\"";
    let Some(start) = answer.windows(KEY.len()).position(|part| part == KEY) else {
        return false;
    };
    let after_key = answer[start + KEY.len()..].trim_ascii_start();
    let Some(value) = after_key.strip_prefix(b":") else {
        return false;
    };
    let Some(rest) = value.trim_ascii_start().strip_prefix(b"1") else {
        return false;
    };
    !matches!(rest.first(), Some(b'0'..=b'9' | b'.'))
}

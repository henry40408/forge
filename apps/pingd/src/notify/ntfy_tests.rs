use super::ntfy::{Target, send};
use super::{Message, Sent};
use crate::store::channels::Problem;
use crate::store::settings::NtfyLogin;
use reqwest::Client;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(found, _)| found.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn json(&self, key: &str) -> Option<String> {
        let marker = format!("\"{key}\"");
        let after = &self.body[self.body.find(&marker)? + marker.len()..];
        let value = after.trim_start().strip_prefix(':')?.trim_start();
        json_string(value.strip_prefix('"')?)
    }

    pub fn form(&self, key: &str) -> Option<String> {
        url::form_urlencoded::parse(self.body.as_bytes())
            .find(|(found, _)| found == key)
            .map(|(_, value)| value.into_owned())
    }
}

fn json_string(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let mut units = Vec::new();
    loop {
        let found = match chars.next()? {
            '"' => return String::from_utf16(&units).ok(),
            '\\' => escaped(&mut chars, &mut units)?,
            control if control < ' ' => return None,
            other => Some(other),
        };
        if let Some(found) = found {
            units.extend_from_slice(found.encode_utf16(&mut [0; 2]));
        }
    }
}

fn escaped(chars: &mut std::str::Chars<'_>, units: &mut Vec<u16>) -> Option<Option<char>> {
    let found = match chars.next()? {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\u{8}',
        'f' => '\u{c}',
        'u' => {
            let hex: String = chars.by_ref().take(4).collect();
            units.push(u16::from_str_radix(&hex, 16).ok()?);
            return Some(None);
        }
        same @ ('"' | '\\' | '/') => same,
        _ => return None,
    };
    Some(Some(found))
}

#[derive(Clone)]
pub struct Reply {
    pub status: u16,
    pub body: &'static str,
    pub location: Option<String>,
    pub delay: u64,
    pub silent: bool,
}

impl Reply {
    pub fn status(status: u16) -> Reply {
        Reply {
            status,
            body: "",
            location: None,
            delay: 0,
            silent: false,
        }
    }

    pub fn ok() -> Reply {
        Reply {
            body: "{\"status\":1,\"request\":\"r\"}",
            ..Reply::status(200)
        }
    }

    pub fn silence() -> Reply {
        Reply {
            silent: true,
            ..Reply::status(200)
        }
    }

    pub fn after(self, seconds: u64) -> Reply {
        Reply {
            delay: seconds,
            ..self
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let location = self
            .location
            .as_ref()
            .map(|to| format!("Location: {to}\r\n"))
            .unwrap_or_default();
        format!(
            "HTTP/1.1 {} X\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.status,
            self.body.len(),
            self.body
        )
        .into_bytes()
    }
}

type Answer = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;

#[derive(Clone)]
pub struct Server {
    pub url: String,
    seen: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    pub async fn start(answer: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Server {
            url: format!("http://{}", listener.local_addr().unwrap()),
            seen: Arc::default(),
        };
        let seen = server.seen.clone();
        let answer: Answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, seen.clone(), answer.clone()));
            }
        });
        server
    }

    pub fn requests(&self) -> Vec<Request> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn count(&self) -> usize {
        self.requests().len()
    }
}

async fn serve(mut stream: TcpStream, seen: Arc<Mutex<Vec<Request>>>, answer: Answer) {
    let Some(request) = read(&mut stream).await else {
        return;
    };
    seen.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(request.clone());
    let reply = answer(&request);
    if reply.silent {
        return std::future::pending().await;
    }
    if reply.delay > 0 {
        tokio::time::sleep(Duration::from_secs(reply.delay)).await;
    }
    let _ = stream.write_all(&reply.bytes()).await;
    let _ = stream.shutdown().await;
}

async fn read(stream: &mut TcpStream) -> Option<Request> {
    let mut bytes = Vec::new();
    loop {
        if let Some(request) = parse(&bytes) {
            return Some(request);
        }
        if stream.read_buf(&mut bytes).await.ok()? == 0 {
            return None;
        }
    }
}

fn parse(bytes: &[u8]) -> Option<Request> {
    let end = bytes.windows(4).position(|four| four == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_string(), value.trim().to_string()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(Some(0), |(_, value)| value.parse().ok())?;
    let body = bytes.get(end + 4..end + 4 + length)?;
    Some(Request {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(body).into_owned(),
    })
}

pub fn client() -> Client {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

pub fn message() -> Message {
    Message {
        title: "Home \"NAS\" \\ 備份\u{1}".to_string(),
        text: "失敗\nsecond line".to_string(),
        link: Some("https://pingd.example.com/checks/42".to_string()),
        good: false,
    }
}

fn token(token: &str) -> NtfyLogin {
    NtfyLogin::Token(token.to_owned())
}

fn password(user: &str, password: &str) -> NtfyLogin {
    NtfyLogin::Password {
        user: user.to_owned(),
        password: password.to_owned(),
    }
}

async fn post(server: &Server, login: &NtfyLogin, message: &Message) -> Sent {
    let target = Target {
        url: &server.url,
        login,
        topic: "my_topic",
    };
    send(&client(), &target, message).await
}

#[tokio::test]
async fn a_message_is_posted_as_json_to_the_root_of_the_server() {
    let server = Server::start(|_| Reply::ok()).await;
    let sent = post(&server, &token("tk_secret"), &message()).await;
    assert_eq!(sent, Sent::Delivered);
    let request = server.requests().remove(0);
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/");
    assert_eq!(request.header("authorization"), Some("Bearer tk_secret"));
    assert_eq!(request.json("topic").as_deref(), Some("my_topic"));
    assert_eq!(request.json("title"), Some(message().title));
    assert_eq!(request.json("message"), Some(message().text));
    assert_eq!(request.json("click"), message().link);
}

#[tokio::test]
async fn nothing_is_sent_for_a_missing_sign_in_or_link() {
    let server = Server::start(|_| Reply::ok()).await;
    let message = Message {
        link: None,
        ..message()
    };
    assert_eq!(
        post(&server, &NtfyLogin::None, &message).await,
        Sent::Delivered
    );
    let request = server.requests().remove(0);
    assert_eq!(request.header("authorization"), None);
    assert!(!request.body.contains("\"click\""), "{}", request.body);
}

#[tokio::test]
async fn any_other_status_is_a_failure_with_that_status() {
    for status in [400, 401, 403, 404, 429, 500, 502, 503] {
        let server = Server::start(move |_| Reply::status(status)).await;
        let sent = post(&server, &NtfyLogin::None, &message()).await;
        assert_eq!(sent, Sent::Failed(Problem::Status(status)));
    }
}

#[tokio::test]
async fn a_closed_port_is_no_answer() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");
    let target = Target {
        url: &url,
        login: &NtfyLogin::None,
        topic: "t",
    };
    let sent = send(&client(), &target, &message()).await;
    assert_eq!(sent, Sent::Failed(Problem::NoAnswer));
}

#[tokio::test]
async fn a_username_and_password_are_sent_as_basic_auth_in_utf8() {
    let cases = [
        ("s3cret", "Basic YWxpY2U6czNjcmV0"),
        ("pa:ss", "Basic YWxpY2U6cGE6c3M="),
        ("pässwörd 密", "Basic YWxpY2U6cMOkc3N3w7ZyZCDlr4Y="),
    ];
    for (typed, header) in cases {
        let server = Server::start(|_| Reply::ok()).await;
        let sent = post(&server, &password("alice", typed), &message()).await;
        assert_eq!(sent, Sent::Delivered);
        let request = server.requests().remove(0);
        assert_eq!(request.header("authorization"), Some(header), "{typed}");
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed_so_the_sign_in_reaches_no_other_server() {
    for login in [token("tk_secret"), password("alice", "s3cret")] {
        let other = Server::start(|_| Reply::ok()).await;
        let location = other.url.clone();
        let server = Server::start(move |_| Reply {
            location: Some(location.clone()),
            ..Reply::status(307)
        })
        .await;
        let target = Target {
            url: &server.url,
            login: &login,
            topic: "t",
        };
        let sent = send(&super::client::build(), &target, &message()).await;
        assert_eq!(sent, Sent::Failed(Problem::Status(307)));
        assert_eq!(other.count(), 0);
    }
}

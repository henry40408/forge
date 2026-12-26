use crate::devices::DeviceMap;
use crate::dns::resolve::{Dns, Source, Step, Transport};
use crate::dns::wire::MAX_QUERY;
use axum::Router;
use axum::body::{Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, Method, StatusCode, Uri};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

const PREFIX: &str = "/dns-query/";
const MESSAGE_TYPE: &str = "application/dns-message";
const BODY_TIME: Duration = Duration::from_secs(5);
const MAX_ENCODED: usize = (MAX_QUERY * 4).div_ceil(3);

#[derive(Clone)]
struct Doh {
    dns: Arc<Dns>,
    devices: Arc<DeviceMap>,
}

pub fn router(dns: Arc<Dns>, devices: Arc<DeviceMap>) -> Router {
    Router::new()
        .route(PREFIX, any(StatusCode::NOT_FOUND))
        .route("/dns-query/{*rest}", get(handle).post(handle))
        .route_layer(map_response(no_store))
        .with_state(Doh { dns, devices })
}

async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn handle(State(doh): State<Doh>, request: Request) -> Response {
    match doh.respond(request).await {
        Ok(reply) => ([(CONTENT_TYPE, MESSAGE_TYPE)], reply).into_response(),
        Err(status) => status.into_response(),
    }
}

impl Doh {
    async fn respond(&self, request: Request) -> Result<Vec<u8>, StatusCode> {
        let token = request
            .uri()
            .path()
            .strip_prefix(PREFIX)
            .unwrap_or_default();
        let device = self.devices.find(token).ok_or(StatusCode::NOT_FOUND)?;
        let _permit = self
            .devices
            .permit(device)
            .ok_or(StatusCode::TOO_MANY_REQUESTS)?;
        let packet = read_packet(request).await?;
        self.resolve(&packet, Source::Device(device))
            .await
            .ok_or(StatusCode::BAD_REQUEST)
    }

    async fn resolve(&self, packet: &[u8], source: Source) -> Option<Vec<u8>> {
        match self.dns.start(packet, source, Transport::Stream) {
            Step::Done(reply) => reply,
            Step::AskUpstream(pending) => Some(Arc::clone(&self.dns).finish(pending).await),
        }
    }
}

async fn read_packet(request: Request) -> Result<Bytes, StatusCode> {
    if request.method() == Method::POST {
        return posted_packet(request).await;
    }
    queried_packet(request.uri())
}

async fn posted_packet(request: Request) -> Result<Bytes, StatusCode> {
    let content_type = request.headers().get(CONTENT_TYPE);
    if content_type.is_none_or(|value| value != MESSAGE_TYPE) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    timeout(BODY_TIME, to_bytes(request.into_body(), MAX_QUERY))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)
}

fn queried_packet(uri: &Uri) -> Result<Bytes, StatusCode> {
    let query = uri.query().unwrap_or_default();
    let (_, encoded) = url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == "dns")
        .ok_or(StatusCode::BAD_REQUEST)?;
    if encoded.len() > MAX_ENCODED {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    decode_base64url(&encoded)
        .map(Bytes::from)
        .ok_or(StatusCode::BAD_REQUEST)
}

fn decode_base64url(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    let mut bits = 0_u32;
    let mut count = 0;
    for symbol in text.bytes() {
        bits = (bits << 6) | u32::from(sextet(symbol)?);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    Some(bytes)
}

fn sextet(symbol: u8) -> Option<u8> {
    match symbol {
        b'A'..=b'Z' => Some(symbol - b'A'),
        b'a'..=b'z' => Some(symbol - b'a' + 26),
        b'0'..=b'9' => Some(symbol - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

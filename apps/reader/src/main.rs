mod config;
mod html;

use auth::{Auth, CurrentUser};
use axum::Router;
use axum::response::Html;
use axum::routing::get;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

const MIGRATIONS: &[&str] = &[auth::MIGRATIONS[0]];

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let config = config::from_env()?;
    let conn = db_migrate::open(&config.database_path, MIGRATIONS)?;
    let auth = Auth::new(Arc::new(Mutex::new(conn)), config.trusted_proxies)
        .map_err(|error| format!("cannot count users: {error}"))?;
    serve(config.addr, router(&auth)).await
}

fn router(auth: &Auth) -> Router {
    Router::new()
        .route("/", get(home))
        .with_state(auth.clone())
        .merge(auth.router())
}

async fn home(current: CurrentUser) -> Html<String> {
    html::home_page(&current.username, current.can_log_out)
}

async fn serve(addr: SocketAddr, router: Router) -> Result<(), String> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|error| format!("cannot listen on {addr}: {error}"))?;
    eprintln!("listening on {addr}");
    let app = router.into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .await
        .map_err(|error| format!("server error: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use axum::http::header::LOCATION;
    use axum::http::request::Builder;
    use axum::http::{Request, StatusCode};
    use axum::response::Response;
    use tower::ServiceExt;

    const TRUSTED_PEER: &str = "10.0.0.1:4000";
    const OTHER_PEER: &str = "192.0.2.7:4000";

    fn test_router() -> Router {
        let conn = db_migrate::open_in_memory(MIGRATIONS).unwrap();
        let trusted = vec![TRUSTED_PEER.parse::<SocketAddr>().unwrap().ip()];
        let auth = Auth::new(Arc::new(Mutex::new(conn)), trusted).unwrap();
        router(&auth)
    }

    fn home_request(peer: &str) -> Builder {
        let peer = peer.parse::<SocketAddr>().unwrap();
        Request::builder().uri("/").extension(ConnectInfo(peer))
    }

    async fn send(builder: Builder) -> Response {
        let request = builder.body(Body::empty()).unwrap();
        test_router().oneshot(request).await.unwrap()
    }

    async fn body_text(response: Response) -> String {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn migrations_include_auth_migrations_in_order() {
        assert!(db_migrate::includes_in_order(MIGRATIONS, auth::MIGRATIONS));
    }

    #[tokio::test]
    async fn forward_auth_user_sees_home_without_logout_form() {
        let builder = home_request(TRUSTED_PEER).header("remote-user", "alice");
        let response = send(builder).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_text(response).await;
        assert!(body.contains("alice"));
        assert!(!body.contains("/logout"));
    }

    #[tokio::test]
    async fn forward_auth_username_is_escaped_on_home() {
        let builder = home_request(TRUSTED_PEER).header("remote-user", "<i>x</i>");
        let body = body_text(send(builder).await).await;
        assert!(body.contains("&lt;i&gt;x&lt;/i&gt;"));
        assert!(!body.contains("<i>x"));
    }

    #[tokio::test]
    async fn home_escapes_username_and_offers_logout() {
        let current = CurrentUser {
            id: 1,
            username: "<b>alice</b>".into(),
            can_log_out: true,
        };
        let body = home(current).await.0;
        assert!(body.contains("&lt;b&gt;alice&lt;/b&gt;"));
        assert!(!body.contains("<b>alice"));
        assert!(body.contains(r#"action="/logout""#));
    }

    #[tokio::test]
    async fn visitor_without_identity_is_sent_to_setup() {
        let response = send(home_request(OTHER_PEER)).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers().get(LOCATION).unwrap(), "/setup");
    }
}

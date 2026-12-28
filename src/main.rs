mod auth;
mod metrics;
mod registry;

use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode as Status},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    env,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ORIGIN: &str = "https://status.shitpool.click";
const ISSUER: &str = "https://iam.shitpool.click/identity/realms/maggot-iam";
type App = Arc<Service>;
struct Service {
    registry: Mutex<registry::Registry>,
    refresh: tokio::sync::Notify,
    db: PgPool,
    identity: PgPool,
    client: reqwest::Client,
    secret: String,
    auth: Mutex<auth::Store>,
    data: Mutex<metrics::History>,
    public_cache: Mutex<Option<(u64, axum::body::Bytes)>>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
async fn index(h: HeaderMap) -> Html<String> {
    Html(
        include_str!("../web/index.html")
            .replace("{{session}}", if auth::candidate(&h) { "1" } else { "0" }),
    )
}
fn snapshot(s: &App, admin: bool) -> serde_json::Value {
    let catalog = &s.registry.lock().unwrap().catalog;
    let mut data = s
        .data
        .lock()
        .unwrap()
        .snapshot(now(), &catalog.checks, admin);
    if admin {
        data["tokenUntil"] = serde_json::json!(catalog.token_until())
    }
    data
}
async fn public(State(s): State<App>) -> Response {
    // Share only the public projection, and keep the clock fresh for the timeline.
    let mut cache = s.public_cache.lock().unwrap();
    let t = now();
    if cache.as_ref().is_none_or(|(at, _)| *at != t) {
        *cache = Some((t, serde_json::to_vec(&snapshot(&s, false)).unwrap().into()));
    }
    (
        [("content-type", "application/json")],
        cache.as_ref().unwrap().1.clone(),
    )
        .into_response()
}
async fn admin(State(s): State<App>, h: HeaderMap) -> Result<Response, Status> {
    auth::check(&s, &h).await?;
    Ok(axum::Json(snapshot(&s, true)).into_response())
}
async fn headers(mut r: Response) -> Response {
    for (name, value) in [
        ("cache-control", "private, no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'none'; style-src 'self'; script-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
    ] {
        r.headers_mut().insert(name, value.parse().unwrap());
    }
    r
}
fn routes(s: App) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/login", get(auth::login))
        .route("/callback", get(auth::callback))
        .route("/logout", post(auth::logout))
        .route("/api/status", get(public))
        .route("/api/admin", get(admin))
        .route("/api/checks", get(registry::list).post(registry::add))
        .route("/api/checks/{id}", axum::routing::delete(registry::remove))
        .route("/api/token", post(registry::token).delete(registry::token))
        .layer(axum::extract::DefaultBodyLimit::max(4096))
        .route(
            "/app.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [("content-type", "text/css; charset=utf-8")],
                    include_str!("../web/app.css"),
                )
            }),
        )
        .route("/health/live", get(|| async { "ok" }))
        .layer(axum::middleware::map_response(headers))
        .with_state(s)
}
fn pool(url: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(2))
        .connect_lazy(url)
        .expect("database configuration")
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()?;
    if env::args().nth(1).as_deref() == Some("--check") {
        client
            .get("http://127.0.0.1:8070/health/live")
            .send()
            .await?
            .error_for_status()?;
        return Ok(());
    }
    let s = Arc::new(Service {
        registry: Mutex::new(registry::Registry::open(
            "/data/registry.json".into(),
            include_str!("../deploy/checks.json"),
        )?),
        refresh: Default::default(),
        db: pool(&env::var("IAM_DB")?),
        identity: pool(&env::var("IDENTITY_DB")?),
        client,
        secret: env::var("OIDC_SECRET")?,
        auth: Mutex::default(),
        data: Mutex::default(),
        public_cache: Mutex::default(),
    });
    anyhow::ensure!(s.secret.len() >= 32);
    if env::args().nth(1).as_deref() == Some("--verify") {
        anyhow::ensure!(
            !auth::allowed(&s, "invalid", "invalid")
                .await
                .map_err(|_| anyhow::anyhow!("db check"))?
        );
        anyhow::ensure!(metrics::network().is_some(), "missing network counters");
        metrics::collect(&s).await;
        let data = snapshot(&s, true);
        anyhow::ensure!(
            data["host"].is_object()
                && data["samples"][0]["ms"]
                    .as_array()
                    .is_some_and(|v| v.iter().all(|x| x.is_number())),
            "invalid host mounts or dependencies"
        );
        println!("Host sampling, dependency probes and database authorization connected");
        return Ok(());
    }
    let server = tokio::net::TcpListener::bind("0.0.0.0:8070").await?;
    tokio::spawn(metrics::run(s.clone()));
    axum::serve(server, routes(s)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;
    #[tokio::test]
    async fn private_even_when_database_offline() {
        let db = pool("postgres://localhost/test");
        let app = routes(Arc::new(Service {
            registry: Mutex::new(registry::Registry::test()),
            refresh: Default::default(),
            db: db.clone(),
            identity: db,
            client: reqwest::Client::new(),
            secret: String::new(),
            auth: Mutex::default(),
            data: Mutex::default(),
            public_cache: Mutex::default(),
        }));
        for (path, code) in [
            ("/", 200),
            ("/api/status", 200),
            ("/api/admin", 401),
            ("/api/checks", 401),
            ("/login", 303),
            ("/health/live", 200),
            ("/callback?state=x&code=x&iss=x", 403),
        ] {
            let res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(path)
                        .header("cookie", "__Host-monitor=forged")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), code);
            assert_eq!(res.headers()["cache-control"], "private, no-store");
            if path == "/login" {
                let loc = res.headers()["location"].to_str().unwrap();
                assert!(loc.contains("acr_values=2") && loc.contains("code_challenge_method=S256"));
                assert!(
                    res.headers()["set-cookie"]
                        .to_str()
                        .unwrap()
                        .contains("Secure; HttpOnly")
                );
            }
        }
    }
}

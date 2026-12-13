use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use std::fs;
use tower::ServiceExt;

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: &str,
) -> (u16, serde_json::Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if token == "session" || token == "cross" {
        req = req.header("cookie", "__Host-monitor=test");
        if token == "session" {
            req = req
                .header("origin", ORIGIN)
                .header("x-monitor-request", "1")
        }
    } else if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"))
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let code = res.status().as_u16();
    let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (code, serde_json::from_slice(&bytes).unwrap_or_default())
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture"]
async fn management_flow() {
    let db = pool(&env::var("MONITOR_TEST_DB").unwrap());
    let file = env::temp_dir().join(format!("{}.json", random()));
    let mut store = Store::default();
    store.sessions.insert(
        "test".into(),
        Session {
            sub: "example".into(),
            sid: "00000000-0000-0000-0000-000000000000".into(),
            until: now() + 300,
        },
    );
    let app = routes(Arc::new(Service {
        registry: Mutex::new(registry::Registry::open(file.clone(), "[]").unwrap()),
        refresh: Default::default(),
        db: db.clone(),
        identity: db.clone(),
        client: reqwest::Client::new(),
        secret: String::new(),
        auth: Mutex::new(store),
        data: Mutex::default(),
        public_cache: Mutex::default(),
    }));
    let input = r#"{"name":"Demo","kind":"http","url":"https://example.org/health"}"#;
    assert_eq!(call(&app, "POST", "/api/checks", "", input).await.0, 401);
    assert_eq!(
        call(&app, "POST", "/api/checks", "cross", input).await.0,
        403
    );
    let (code, added) = call(&app, "POST", "/api/checks", "session", input).await;
    assert_eq!(code, 201);
    let path = format!("/api/checks/{}", added["id"].as_str().unwrap());
    let public = call(&app, "GET", "/api/status", "", "").await.1;
    assert!(!public.to_string().contains("example.org"));
    assert_eq!(public["names"][0], "Demo");
    let (code, grant) = call(&app, "POST", "/api/token", "session", "").await;
    assert_eq!(code, 200);
    let key = grant["token"].as_str().unwrap();
    assert!(!fs::read_to_string(&file).unwrap().contains(key));
    assert_eq!(call(&app, "GET", "/api/admin", key, "").await.0, 401);
    assert_eq!(call(&app, "POST", "/api/token", key, "").await.0, 401);
    assert_eq!(call(&app, "GET", "/api/checks", key, "").await.0, 200);
    assert_eq!(call(&app, "DELETE", &path, "", "").await.0, 401);
    assert_eq!(call(&app, "DELETE", &path, key, "").await.0, 204);
    assert_eq!(call(&app, "POST", "/api/checks", key, input).await.0, 201);
    assert_eq!(
        call(&app, "DELETE", "/api/token", "session", "").await.0,
        200
    );
    assert_eq!(call(&app, "GET", "/api/checks", key, "").await.0, 401);
    let second = call(&app, "POST", "/api/token", "session", "").await.1;
    sqlx::query("UPDATE subject_attributes SET value='false' WHERE app_id='status'")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/checks",
            second["token"].as_str().unwrap(),
            ""
        )
        .await
        .0,
        403
    );
    assert_eq!(call(&app, "GET", "/api/admin", "session", "").await.0, 403);
    assert_eq!(call(&app, "GET", "/api/status", "", "").await.0, 200);
    fs::remove_file(file).unwrap();
}

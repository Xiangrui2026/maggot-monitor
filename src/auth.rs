use super::*;
use axum::{extract::Query, http::header, response::Redirect};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const CLIENT: &str = "status";
#[cfg(test)]
#[path = "management_test.rs"]
mod management_test;
const CALLBACK: &str = "https://status.shitpool.click/callback";
const SID: &str = "__Host-monitor";
const FLOW: &str = "__Host-login";
struct Flow {
    state: String,
    nonce: String,
    verifier: String,
    until: u64,
}
#[derive(Clone)]
struct Session {
    sub: String,
    sid: String,
    until: u64,
}
#[derive(Default)]
pub struct Store {
    flows: HashMap<String, Flow>,
    sessions: HashMap<String, Session>,
}
pub fn random() -> String {
    B64.encode(rand::random::<[u8; 32]>())
}
fn cookie(h: &HeaderMap, key: &str) -> String {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|x| x.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_owned())
        .unwrap_or_default()
}
fn set(r: &mut Response, key: &str, v: &str, age: u64) {
    r.headers_mut().append(
        header::SET_COOKIE,
        format!("{key}={v}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={age}")
            .parse()
            .unwrap(),
    );
}
pub fn message(st: Status) -> Response {
    let msg = match st {
        Status::FORBIDDEN => "Permission denied",
        Status::UNAUTHORIZED => "Session expired",
        _ => "Service unavailable",
    };
    (st,Html(format!(r#"<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{msg}</title><link rel="stylesheet" href="/app.css"><main><h1>{msg}</h1><p><a href="/login">重新验证身份</a> · <a href="https://iam.shitpool.click/">IAM 账号中心</a></p></main>"#))).into_response()
}
pub async fn login(State(s): State<App>) -> Result<Response, Status> {
    let id = random();
    let flow = Flow {
        state: random(),
        nonce: random(),
        verifier: random(),
        until: now() + 300,
    };
    let challenge = B64.encode(Sha256::digest(flow.verifier.as_bytes()));
    let url = reqwest::Url::parse_with_params(
        &format!("{ISSUER}/protocol/openid-connect/auth"),
        [
            ("client_id", CLIENT),
            ("redirect_uri", CALLBACK),
            ("response_type", "code"),
            ("scope", "openid"),
            ("acr_values", "2"),
            ("state", &flow.state),
            ("nonce", &flow.nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ],
    )
    .unwrap();
    let mut store = s.auth.lock().unwrap();
    store.flows.retain(|_, f| f.until > now());
    store.sessions.retain(|_, v| v.until > now());
    if store.flows.len() >= 512 {
        return Err(Status::TOO_MANY_REQUESTS);
    }
    store.flows.insert(id.clone(), flow);
    let mut r = Redirect::to(url.as_str()).into_response();
    set(&mut r, FLOW, &id, 300);
    Ok(r)
}
#[derive(Deserialize)]
pub struct Callback {
    state: String,
    code: String,
    iss: String,
}
#[derive(Deserialize)]
struct Token {
    id_token: String,
}
#[derive(Deserialize)]
struct Claims {
    sub: String,
    sid: String,
    nonce: String,
    acr: String,
    azp: String,
    typ: String,
    iat: u64,
}
async fn exchange(s: &App, flow: Flow, code: String) -> anyhow::Result<Session> {
    let base = format!("{ISSUER}/protocol/openid-connect");
    let t: Token = s
        .client
        .post(format!("{base}/token"))
        .basic_auth(CLIENT, Some(&s.secret))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &flow.verifier),
            ("redirect_uri", CALLBACK),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let keys: JwkSet = s
        .client
        .get(format!("{base}/certs"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let kid = decode_header(&t.id_token)?
        .kid
        .ok_or_else(|| anyhow::anyhow!("kid"))?;
    let key = DecodingKey::from_jwk(keys.find(&kid).ok_or_else(|| anyhow::anyhow!("key"))?)?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&[CLIENT]);
    validation.set_issuer(&[ISSUER]);
    validation.leeway = 0;
    validation.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
    let c = decode::<Claims>(&t.id_token, &key, &validation)?.claims;
    anyhow::ensure!(
        c.nonce == flow.nonce
            && c.acr == "2"
            && c.typ == "ID"
            && c.azp == CLIENT
            && c.iat.abs_diff(now()) <= 120
    );
    Ok(Session {
        sub: c.sub,
        sid: c.sid,
        until: now() + 1800,
    })
}
pub async fn permitted(s: &App, sub: &str) -> Result<bool, Status> {
    sqlx::query_scalar("SELECT monitor.allowed($1)")
        .bind(sub)
        .fetch_one(&s.db)
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE)
}
pub fn candidate(h: &HeaderMap) -> bool {
    !cookie(h, SID).is_empty()
}
pub async fn allowed(s: &App, sub: &str, sid: &str) -> Result<bool, Status> {
    let (permission, active) = tokio::try_join!(
        sqlx::query_scalar::<_, bool>("SELECT monitor.allowed($1)")
            .bind(sub)
            .fetch_one(&s.db),
        sqlx::query_scalar::<_, bool>("SELECT monitor.active($1,$2)")
            .bind(sub)
            .bind(sid)
            .fetch_one(&s.identity)
    )
    .map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    Ok(active && permission)
}
pub async fn callback(State(s): State<App>, h: HeaderMap, Query(q): Query<Callback>) -> Response {
    let Some(flow) = s.auth.lock().unwrap().flows.remove(&cookie(&h, FLOW)) else {
        return message(Status::FORBIDDEN);
    };
    if q.iss != ISSUER || q.state != flow.state || flow.until <= now() {
        return message(Status::FORBIDDEN);
    }
    let Ok(session) = exchange(&s, flow, q.code).await else {
        return message(Status::FORBIDDEN);
    };
    match allowed(&s, &session.sub, &session.sid).await {
        Ok(true) => {}
        Ok(false) => {
            s.auth.lock().unwrap().sessions.remove(&cookie(&h, SID));
            let mut r = Redirect::to("/?denied").into_response();
            set(&mut r, SID, "", 0);
            set(&mut r, FLOW, "", 0);
            return r;
        }
        Err(st) => return message(st),
    }
    let id = random();
    let mut store = s.auth.lock().unwrap();
    store.sessions.remove(&cookie(&h, SID));
    if store.sessions.len() >= 512 {
        return message(Status::SERVICE_UNAVAILABLE);
    }
    store.sessions.insert(id.clone(), session);
    let mut r = Redirect::to("/").into_response();
    set(&mut r, SID, &id, 1800);
    set(&mut r, FLOW, "", 0);
    r
}
pub async fn check(s: &App, h: &HeaderMap) -> Result<String, Status> {
    let id = cookie(h, SID);
    let v = s
        .auth
        .lock()
        .unwrap()
        .sessions
        .get(&id)
        .cloned()
        .filter(|x| x.until > now())
        .ok_or(Status::UNAUTHORIZED)?;
    if !allowed(s, &v.sub, &v.sid).await? {
        s.auth.lock().unwrap().sessions.remove(&id);
        return Err(Status::FORBIDDEN);
    }
    Ok(v.sub)
}
pub async fn logout(State(s): State<App>, h: HeaderMap) -> Result<Response, Status> {
    if h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(ORIGIN) {
        return Err(Status::FORBIDDEN);
    }
    s.auth.lock().unwrap().sessions.remove(&cookie(&h, SID));
    let mut r = Redirect::to("/").into_response();
    set(&mut r, SID, "", 0);
    Ok(r)
}

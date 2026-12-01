//! Web UI and JSON API (design section 12).

use crate::app::App;
use crate::config::Config;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

/// Home Assistant's ingress proxy on the Supervisor network.
const INGRESS_PROXY: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 30, 32, 2));

const INDEX: &str = include_str!("../web/index.html");

/// The HDMI ports, each with its gateway, and the one that handles pairing.
struct Board {
    gateways: Vec<Arc<App>>,
    main: Arc<App>,
}

/// One web server for the board. Each port's API is under `/cec{N}/api/...`; the board's
/// own calls (ports, pairing, the health check) are under `/api/...`.
pub async fn run(gateways: Vec<Arc<App>>, main: Arc<App>) {
    let port = main.cfg().http.port;
    let mut router = Router::new()
        .route("/", get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], INDEX) }))
        .route("/api/info", get(|State(b): State<Arc<Board>>| async move { Json(b.main.info()) }))
        .route("/api/ports", get(ports))
        .route("/api/ports/{hdmi}/enabled", post(set_enabled))
        .route("/api/pair", post(pair))
        .with_state(Arc::new(Board { gateways: gateways.clone(), main: main.clone() }));
    for app in gateways {
        router = router.nest(&format!("/cec{}", app.hdmi), gateway_routes(app));
    }
    let router = router.layer(axum::middleware::from_fn_with_state(main, guard));
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(e) => return log::error!("web UI cannot bind port {port}: {e}"),
    };
    log::info!("web UI on http://0.0.0.0:{port}");
    if let Err(e) = axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await {
        log::error!("web server: {e}");
    }
}

fn gateway_routes(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/info", get(|State(app): State<Arc<App>>| async move { Json(app.info()) }))
        .route(
            "/api/devices",
            get(|State(app): State<Arc<App>>| async move { Json(app.model.lock().unwrap().catalog()) }),
        )
        .route("/api/state", get(|State(app): State<Arc<App>>| async move { Json(app.snapshot()) }))
        .route("/api/events", get(events))
        .route("/api/cmd", post(command))
        .route("/api/devices/{id}/forget", post(forget))
        .route("/api/devices/{id}/name", post(rename))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/raw", post(raw))
        .with_state(app)
}

async fn ports(State(board): State<Arc<Board>>) -> Json<serde_json::Value> {
    let ports: Vec<_> = board
        .gateways
        .iter()
        .map(|app| {
            let cfg = app.cfg();
            json!({
                "id": format!("cec{}", app.hdmi),
                "hdmi": app.hdmi + 1,
                "device": app.device,
                "name": cfg.name,
                "enabled": cfg.cec.enabled,
                "up": app.bus.is_up(),
            })
        })
        .collect();
    let pairing = board.main.pairing_until.load(std::sync::atomic::Ordering::Relaxed);
    Json(json!({ "ports": ports, "pairing_secs_left": pairing.saturating_sub(crate::app::now()) }))
}

#[derive(Deserialize)]
struct EnabledReq {
    enabled: bool,
}

/// Turn an HDMI port on or off. Takes effect after a restart.
async fn set_enabled(State(board): State<Arc<Board>>, Path(hdmi): Path<u32>, Json(req): Json<EnabledReq>) -> Response {
    let Some(app) = board.gateways.iter().find(|a| a.hdmi + 1 == hdmi) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    app.cfg.write().unwrap().cec.enabled = req.enabled;
    app.save_config();
    Json(json!({ "ok": true, "restart_needed": true })).into_response()
}

async fn guard(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let http = app.cfg().http;
    let request =
        Incoming { method: req.method(), path: req.uri().path(), query: req.uri().query(), headers: req.headers() };
    match check(&request, peer, &http.token, &http.allowed_hosts) {
        Ok(()) => next.run(req).await,
        Err((status, why)) => (status, why).into_response(),
    }
}

struct Incoming<'a> {
    method: &'a Method,
    path: &'a str,
    query: Option<&'a str>,
    headers: &'a HeaderMap,
}

/// Who may use the API (design 3.8):
/// - Home Assistant ingress: only requests from the ingress proxy's address.
/// - Host header: an IP address, `localhost`, `*.local` or `http.allowed_hosts`, so a web
///   page cannot reach the API by pointing its own domain at the board (DNS rebinding).
/// - Token: when set, every API call except `GET /api/info` (the health check) needs it, as
///   `Authorization: Bearer` or, for the event stream, `?token=`.
/// - Changes only from the same origin (cross-site request forgery).
fn check(
    r: &Incoming,
    peer: Option<IpAddr>,
    token: &str,
    allowed_hosts: &[String],
) -> Result<(), (StatusCode, &'static str)> {
    let text = |name: &str| r.headers.get(name).and_then(|v| v.to_str().ok());
    let ingress = peer == Some(INGRESS_PROXY);
    if ingress {
        return Ok(());
    }
    let host = text("host").map(host_name).unwrap_or_default();
    if let Ok(ip) = host.parse::<IpAddr>() {
        crate::net::seen(ip);
    }
    let known_host = host.parse::<IpAddr>().is_ok()
        || host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".local")
        || allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host));
    if !known_host {
        return Err((StatusCode::FORBIDDEN, "unknown host name: add it to http.allowed_hosts"));
    }
    let health_check = r.method == Method::GET && r.path.ends_with("/api/info");
    if !token.is_empty() && r.path.contains("/api/") && !health_check {
        let bearer = text("authorization") == Some(&format!("Bearer {token}"));
        let query = r.query.into_iter().flat_map(|q| q.split('&')).any(|p| p.strip_prefix("token=") == Some(token));
        if !bearer && !query {
            return Err((StatusCode::UNAUTHORIZED, "token required"));
        }
    }
    if r.method != Method::GET && r.method != Method::HEAD {
        let same_origin = match text("sec-fetch-site") {
            Some(site) => site == "same-origin" || site == "none",
            None => match text("origin") {
                Some(origin) => origin.split("://").nth(1) == text("host"),
                None => true, // not a browser (curl, scripts)
            },
        };
        if !same_origin {
            return Err((StatusCode::FORBIDDEN, "cross-site request refused"));
        }
    }
    Ok(())
}

/// "pi.local:8781" -> "pi.local", "[::1]:8781" -> "::1".
fn host_name(host: &str) -> String {
    match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default().to_string(),
        None => host.split(':').next().unwrap_or_default().to_string(),
    }
}

async fn events(State(app): State<Arc<App>>) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = app.events.subscribe();
    let stream = stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(e) => return Some((Ok(SseEvent::default().json_data(e).unwrap_or_default()), rx)),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn command(State(app): State<Arc<App>>, Json(cmd): Json<peerlink::Command>) -> Response {
    if !peerlink::valid_node(&cmd.from) {
        return (StatusCode::BAD_REQUEST, "from must be [a-z0-9_-]{1,64}").into_response();
    }
    Json(crate::command::execute(&app, cmd).await).into_response()
}

async fn forget(State(app): State<Arc<App>>, Path(id): Path<String>) -> StatusCode {
    let removed = {
        let mut model = app.model.lock().unwrap();
        let catalog = model.catalog();
        model.devices.remove(&id).and_then(|_| catalog.devices.into_iter().find(|d| d.id == id))
    };
    let Some(device) = removed else { return StatusCode::NOT_FOUND };
    crate::mqtt::forget(&app, &device).await;
    app.model.lock().unwrap().catalog_dirty = true;
    app.emit(Vec::new());
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
struct NameReq {
    name: String,
}

async fn rename(State(app): State<Arc<App>>, Path(id): Path<String>, Json(req): Json<NameReq>) -> StatusCode {
    {
        let mut model = app.model.lock().unwrap();
        let Some(dev) = model.devices.get_mut(&id) else { return StatusCode::NOT_FOUND };
        dev.user_name = req.name.trim().chars().take(40).collect();
        model.catalog_dirty = true;
    }
    app.emit(Vec::new());
    StatusCode::NO_CONTENT
}

async fn get_config(State(app): State<Arc<App>>) -> Json<Config> {
    let mut cfg = app.cfg();
    for secret in [&mut cfg.mqtt.password, &mut cfg.http.token] {
        if !secret.is_empty() {
            *secret = "********".into();
        }
    }
    Json(cfg)
}

async fn put_config(State(app): State<Arc<App>>, Json(mut new): Json<Config>) -> Response {
    new.sanitize();
    let old = app.cfg();
    if new.name.trim().is_empty() {
        new.name = old.name.clone();
    }
    new.unreadable = old.unreadable;
    if new.mqtt.password == "********" {
        // The stored password goes only to the broker it was entered for.
        let same_broker =
            (&new.mqtt.host, new.mqtt.port, &new.mqtt.username) == (&old.mqtt.host, old.mqtt.port, &old.mqtt.username);
        if !same_broker {
            let error = "Enter the MQTT password again for the new broker";
            return (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": error }))).into_response();
        }
        new.mqtt.password = old.mqtt.password.clone();
    }
    if new.http.token == "********" {
        new.http.token = old.http.token.clone();
    }
    // Deployment setting: the health check and Home Assistant ingress use the start-up port.
    new.http.port = old.http.port;
    let restart_needed = serde_json::to_value(&new.mqtt).ok() != serde_json::to_value(&old.mqtt).ok()
        || serde_json::to_value(&new.cec).ok() != serde_json::to_value(&old.cec).ok()
        || new.bluetooth.adapter != old.bluetooth.adapter
        || new.hid.enabled != old.hid.enabled;
    *app.cfg.write().unwrap() = new;
    app.save_config();
    app.model.lock().unwrap().catalog_dirty = true; // names, key buttons
    app.emit(Vec::new());
    Json(json!({ "ok": true, "restart_needed": restart_needed })).into_response()
}

async fn pair(State(board): State<Arc<Board>>) -> StatusCode {
    board.main.pair_request.notify_one();
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        pairs.iter().map(|(k, v)| (axum::http::HeaderName::from_static(k), v.parse().unwrap())).collect()
    }

    fn run(
        method: Method,
        path: &str,
        query: Option<&str>,
        h: &HeaderMap,
        peer: [u8; 4],
        token: &str,
    ) -> Result<(), StatusCode> {
        let r = Incoming { method: &method, path, query, headers: h };
        check(&r, Some(IpAddr::from(peer)), token, &["tv.example.org".into()]).map_err(|e| e.0)
    }

    #[test]
    fn api_access_rules() {
        let lan = [192, 168, 1, 5];
        let ip_host = headers(&[("host", "192.168.1.20:8781")]);
        assert!(run(Method::GET, "/api/state", None, &ip_host, lan, "").is_ok());
        // DNS rebinding: a foreign host name.
        let evil = headers(&[("host", "evil.example.com:8781")]);
        assert_eq!(run(Method::GET, "/api/state", None, &evil, lan, ""), Err(StatusCode::FORBIDDEN));
        assert!(run(Method::GET, "/api/state", None, &headers(&[("host", "tv.example.org")]), lan, "").is_ok());
        // Token: header, query (event stream), and the health check without it.
        assert_eq!(run(Method::GET, "/api/state", None, &ip_host, lan, "hunter2"), Err(StatusCode::UNAUTHORIZED));
        assert!(run(Method::GET, "/api/events", Some("token=hunter2"), &ip_host, lan, "hunter2").is_ok());
        assert!(run(Method::GET, "/api/info", None, &ip_host, lan, "hunter2").is_ok());
        assert!(run(Method::GET, "/cec1/api/info", None, &ip_host, lan, "hunter2").is_ok());
        assert_eq!(run(Method::GET, "/cec1/api/state", None, &ip_host, lan, "hunter2"), Err(StatusCode::UNAUTHORIZED));
        let bearer = headers(&[("host", "pi.local"), ("authorization", "Bearer hunter2")]);
        assert!(run(Method::POST, "/api/cmd", None, &bearer, lan, "hunter2").is_ok());
        // A forged ingress header does not help; the ingress proxy's address does.
        let forged = headers(&[("host", "pi.local"), ("x-ingress-path", "/x")]);
        assert_eq!(run(Method::GET, "/api/state", None, &forged, lan, "hunter2"), Err(StatusCode::UNAUTHORIZED));
        assert!(run(Method::GET, "/api/state", None, &forged, [172, 30, 32, 2], "hunter2").is_ok());
        // Only same-origin changes.
        let same_site = headers(&[("host", "pi.local"), ("sec-fetch-site", "same-site")]);
        assert_eq!(run(Method::POST, "/api/pair", None, &same_site, lan, ""), Err(StatusCode::FORBIDDEN));
        assert!(run(Method::POST, "/api/pair", None, &headers(&[("host", "[::1]:8781")]), lan, "").is_ok());
    }
}

#[derive(Deserialize)]
struct RawReq {
    to: u8,
    /// Opcode and operands as hex, e.g. "8f" or "44 41".
    data: String,
}

async fn raw(State(app): State<Arc<App>>, Json(req): Json<RawReq>) -> Response {
    if !app.cfg().cec.allow_raw {
        return (StatusCode::FORBIDDEN, "raw frames are off (cec.allow_raw)").into_response();
    }
    let data: Option<Vec<u8>> = req.data.split_whitespace().map(|b| u8::from_str_radix(b, 16).ok()).collect();
    let Some(data) = data.filter(|d| d.len() < 15 && req.to <= 15) else {
        return (StatusCode::BAD_REQUEST, "data: hex bytes, at most 14").into_response();
    };
    match crate::cec::bus::send(&app, req.to, &data).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => Json(json!({ "ok": false, "error": e.code(), "message": e.message() })).into_response(),
    }
}

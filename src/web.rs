//! Web UI and JSON API (design section 12).

use crate::app::App;
use crate::config::Config;
use axum::extract::{Path, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::Next;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use std::sync::Arc;

const INDEX: &str = include_str!("../web/index.html");

pub async fn run(app: Arc<App>) {
    let port = app.cfg().http.port;
    let router = Router::new()
        .route("/", get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], INDEX) }))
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
        .route("/api/pair", post(pair))
        .route("/api/raw", post(raw))
        .layer(axum::middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app);
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(e) => return log::error!("web UI cannot bind port {port}: {e}"),
    };
    log::info!("web UI on http://0.0.0.0:{port}");
    if let Err(e) = axum::serve(listener, router).await {
        log::error!("web server: {e}");
    }
}

/// Refuse changes requested by other web sites (cross-site request forgery), and check the
/// optional API token. Home Assistant ingress requests never need the token.
async fn guard(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let h = req.headers();
    let text = |name: &str| h.get(name).and_then(|v| v.to_str().ok());
    let ingress = text("x-ingress-path").is_some();
    let token = app.cfg().http.token;
    let needs_token = !token.is_empty() && !ingress && req.uri().path().starts_with("/api/");
    if needs_token && text("authorization") != Some(&format!("Bearer {token}")) {
        return (StatusCode::UNAUTHORIZED, "token required").into_response();
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        let cross = match text("sec-fetch-site") {
            Some(site) => site == "cross-site",
            None => match (text("origin"), text("host")) {
                (Some(origin), Some(host)) => !ingress && origin.split("://").nth(1) != Some(host),
                _ => false, // not a browser (curl, scripts)
            },
        };
        if cross {
            return (StatusCode::FORBIDDEN, "cross-site request refused").into_response();
        }
    }
    next.run(req).await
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

async fn put_config(State(app): State<Arc<App>>, Json(mut new): Json<Config>) -> Json<serde_json::Value> {
    new.sanitize();
    let old = app.cfg();
    if new.mqtt.password == "********" {
        new.mqtt.password = old.mqtt.password.clone();
    }
    if new.http.token == "********" {
        new.http.token = old.http.token.clone();
    }
    let restart_needed = serde_json::to_value(&new.mqtt).ok() != serde_json::to_value(&old.mqtt).ok()
        || serde_json::to_value(&new.cec).ok() != serde_json::to_value(&old.cec).ok()
        || new.http.port != old.http.port
        || new.bluetooth.adapter != old.bluetooth.adapter
        || new.hid.enabled != old.hid.enabled;
    *app.cfg.write().unwrap() = new;
    app.save_config();
    app.model.lock().unwrap().catalog_dirty = true; // names, key buttons
    app.emit(Vec::new());
    Json(json!({ "ok": true, "restart_needed": restart_needed }))
}

async fn pair(State(app): State<Arc<App>>) -> StatusCode {
    app.pair_request.notify_one();
    StatusCode::NO_CONTENT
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

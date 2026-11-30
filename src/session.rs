//! Sessions: change now, put back later (design 3.7).

use crate::app::App;
use crate::catalog::BUS;
use crate::command::{apply_target, read_value, run_targets};
use futures_util::FutureExt;
use peerlink::{Command, FieldResult, Reply, Target};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Restore order: the reverse of the apply order.
const RESTORE_ORDER: [&str; 5] = ["volume", "system_audio", "audio_input", "source", "power"];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Held {
    pub device: String,
    pub field: String,
    /// Value before the session changed it; `None` when it could not be read.
    pub saved: Option<Value>,
    /// Value the session set.
    pub set: Value,
    pub taken_over: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub owner: String,
    pub name: String,
    pub held: Vec<Held>,
    /// TV power when the session started: the source is never restored when it was off.
    pub tv_was_on: Option<bool>,
    #[serde(skip)]
    pub restore_at: Option<Instant>,
    #[serde(skip)]
    last_cmd: Vec<(String, Instant)>,
    #[serde(skip)]
    owner_offline_since: Option<Instant>,
}

pub struct Sessions {
    path: PathBuf,
    list: Vec<Session>,
}

impl Sessions {
    pub fn load(path: &Path) -> Sessions {
        let list = crate::store::load(path).ok().flatten().unwrap_or_default();
        Sessions { path: path.to_path_buf(), list }
    }

    fn save(&self) {
        crate::store::save(&self.path, &self.list);
    }

    pub fn list(&self) -> Vec<Session> {
        self.list.clone()
    }

    fn find(&mut self, owner: &str, name: &str) -> Option<&mut Session> {
        self.list.iter_mut().find(|s| s.owner == owner && s.name == name)
    }

    /// First saved value of a field held by any session (design 3.7 rule 7).
    fn first_saved(&self, device: &str, field: &str) -> Option<Option<Value>> {
        self.list.iter().flat_map(|s| &s.held).find(|h| h.device == device && h.field == field).map(|h| h.saved.clone())
    }

    fn held_by_others(&self, owner: &str, name: &str, device: &str, field: &str) -> bool {
        self.list
            .iter()
            .filter(|s| !(s.owner == owner && s.name == name))
            .any(|s| s.held.iter().any(|h| h.device == device && h.field == field && !h.taken_over))
    }
}

fn restorable(field: &str) -> bool {
    RESTORE_ORDER.contains(&field)
}

fn unknown_session(cmd: &Command) -> Reply {
    let name = cmd.session.clone().unwrap_or_default();
    let result = FieldResult::error(BUS, "session", "unknown_session", format!("No open session \"{name}\""));
    Reply::new(&cmd.id, cmd.session.clone(), vec![result])
}

/// `session.start`, and `apply` with a session name.
pub async fn start(app: &Arc<App>, cmd: &Command) -> Reply {
    let Some(name) = cmd.session.clone().filter(|n| peerlink::valid_node(n)) else {
        let result = FieldResult::error(BUS, "session", "invalid", "session must be [a-z0-9_-]{1,64}");
        return Reply::new(&cmd.id, cmd.session.clone(), vec![result]);
    };
    let owner = cmd.from.clone();
    {
        let mut sessions = app.sessions.lock().unwrap();
        match sessions.find(&owner, &name) {
            Some(s) => s.restore_at = None, // started again during the restore delay
            None if cmd.action == peerlink::Action::Apply => return unknown_session(cmd),
            None => sessions.list.push(Session {
                owner: owner.clone(),
                name: name.clone(),
                held: Vec::new(),
                tv_was_on: None,
                restore_at: None,
                last_cmd: Vec::new(),
                owner_offline_since: None,
            }),
        }
    }
    let tv_was_on = read_value(app, "tv", "power").await.map(|v| v == json!("on"));
    let saved: Arc<Mutex<Vec<Held>>> = Arc::default();
    let results = run_targets(app, cmd, |t: &Target| {
        let (app, saved, owner, name) = (app.clone(), saved.clone(), owner.clone(), name.clone());
        let t = t.clone();
        async move {
            for (field, value) in t.fields().into_iter().filter(|(f, _)| restorable(f)) {
                let earlier = {
                    let mut sessions = app.sessions.lock().unwrap();
                    if let Some(s) = sessions.find(&owner, &name) {
                        s.last_cmd.retain(|(d, _)| *d != t.device);
                        s.last_cmd.push((t.device.clone(), Instant::now()));
                        if s.held.iter().any(|h| h.device == t.device && h.field == field) {
                            continue; // keeps its first saved value
                        }
                    }
                    sessions.first_saved(&t.device, field)
                };
                let saved_value = match earlier {
                    Some(v) => v,
                    None => read_value(&app, &t.device, field).await,
                };
                saved.lock().unwrap().push(Held {
                    device: t.device.clone(),
                    field: field.into(),
                    saved: saved_value,
                    set: value,
                    taken_over: false,
                });
            }
        }
        .boxed()
    })
    .await;

    // Keep only what was applied, with the value really set (a toggle, a volume step).
    let mut new: Vec<Held> = std::mem::take(&mut *saved.lock().unwrap());
    new.retain_mut(|h| match results.iter().find(|r| r.device == h.device && r.field == h.field) {
        Some(r) if r.ok => {
            h.set = match h.field.as_str() {
                "volume" => app.model.lock().unwrap().value(&h.device, "volume").unwrap_or(h.set.clone()),
                _ => r.value.clone().unwrap_or(h.set.clone()),
            };
            true
        }
        _ => false,
    });
    {
        let mut sessions = app.sessions.lock().unwrap();
        if let Some(s) = sessions.find(&owner, &name) {
            s.held.extend(new);
            s.tv_was_on = s.tv_was_on.or(tv_was_on);
        }
        sessions.save();
    }
    app.emit(vec![session_event(&owner, &name, "started", None, None)]);
    Reply::new(&cmd.id, Some(name), results)
}

pub async fn end(app: &Arc<App>, cmd: &Command) -> Reply {
    let name = cmd.session.clone().unwrap_or_default();
    let restore = cmd.restore.unwrap_or(true);
    let delay = cmd.delay_secs.unwrap_or(0).min(3600);
    let at = Instant::now() + Duration::from_secs(delay);
    {
        let mut sessions = app.sessions.lock().unwrap();
        let Some(s) = sessions.find(&cmd.from, &name) else { return unknown_session(cmd) };
        if !restore {
            sessions.list.retain(|s| !(s.owner == cmd.from && s.name == name));
            sessions.save();
            drop(sessions);
            app.emit(vec![session_event(&cmd.from, &name, "ended", None, None)]);
            return Reply::new(&cmd.id, Some(name), Vec::new());
        }
        s.restore_at = Some(at);
    }
    if delay > 0 {
        let (app, owner, session) = (app.clone(), cmd.from.clone(), name.clone());
        tokio::spawn(async move {
            let name = session;
            tokio::time::sleep_until(at.into()).await;
            let due = app.sessions.lock().unwrap().find(&owner, &name).is_some_and(|s| s.restore_at == Some(at));
            if due {
                restore_session(&app, &owner, &name).await;
            }
        });
        return Reply::new(&cmd.id, Some(name), Vec::new());
    }
    let results = restore_session(app, &cmd.from, &name).await;
    Reply::new(&cmd.id, Some(name), results)
}

/// Put back what the session changed and is still as the session left it.
async fn restore_session(app: &Arc<App>, owner: &str, name: &str) -> Vec<FieldResult> {
    let session = {
        let mut sessions = app.sessions.lock().unwrap();
        let Some(i) = sessions.list.iter().position(|s| s.owner == owner && s.name == name) else { return Vec::new() };
        let s = sessions.list.remove(i);
        sessions.save();
        s
    };
    let mut held = session.held.clone();
    held.sort_by_key(|h| RESTORE_ORDER.iter().position(|f| *f == h.field));
    let tv_to_standby =
        held.iter().any(|h| h.device == "tv" && h.field == "power" && h.saved == Some(json!("standby")));
    let mut results = Vec::new();
    for h in held {
        let skip = |why: &str| FieldResult {
            device: h.device.clone(),
            field: h.field.clone(),
            ok: true,
            skipped: Some(why.into()),
            restored: Some(false),
            ..Default::default()
        };
        let shared = app.sessions.lock().unwrap().held_by_others(owner, name, &h.device, &h.field);
        let Some(saved) = h.saved.clone() else {
            results.push(skip("unknown"));
            continue;
        };
        if h.taken_over {
            results.push(skip("taken_over"));
            continue;
        }
        if shared {
            results.push(skip("shared"));
            continue;
        }
        if h.field == "source" && (session.tv_was_on == Some(false) || tv_to_standby) {
            results.push(skip("tv_off"));
            continue;
        }
        let current = read_value(app, &h.device, &h.field).await;
        if current.is_some() && current.as_ref() != Some(&h.set) {
            results.push(skip("taken_over")); // changed without a CEC message (design 3.7 rule 4)
            continue;
        }
        if current.as_ref() == Some(&saved) {
            results.push(FieldResult { restored: Some(true), ..FieldResult::ok(&h.device, &h.field, saved, true) });
            continue;
        }
        let target = target_for(&h.device, &h.field, saved);
        let (mut r, confirms) = apply_target(app, &target, owner, Duration::from_secs(5)).await;
        let confirmed = futures_util::future::join_all(confirms.into_iter().map(|(_, c)| c)).await;
        for (r, c) in r.iter_mut().zip(confirmed.into_iter().chain(std::iter::repeat(false))) {
            r.confirmed |= c;
            r.restored = Some(r.ok);
        }
        results.extend(r);
    }
    app.emit(vec![session_event(owner, name, "restored", None, None)]);
    results
}

fn target_for(device: &str, field: &str, value: Value) -> Target {
    let text = value.as_str().map(String::from);
    let mut t = Target { device: device.into(), ..Default::default() };
    match field {
        "power" => t.power = text,
        "source" => t.source = text,
        "audio_input" => t.audio_input = text,
        "system_audio" => t.system_audio = text,
        "volume" => t.volume = value.as_u64().map(|v| peerlink::Volume::Level(v.min(100) as u8)),
        _ => {}
    }
    t
}

fn session_event(owner: &str, name: &str, what: &str, device: Option<&str>, field: Option<&str>) -> peerlink::Event {
    peerlink::Event {
        device: device.map(String::from),
        kind: "session".into(),
        value: Some(json!(what)),
        session: Some(name.into()),
        owner: Some(owner.into()),
        field: field.map(String::from),
        ..Default::default()
    }
}

/// Watches bus events for takeovers (design 3.7 rules 2 and 3) and owners that went away
/// (rule 8).
pub async fn run(app: Arc<App>) {
    let mut events = app.events.subscribe();
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            e = events.recv() => match e {
                Ok(e) => {
                    let taken = takeover(&app, &e);
                    app.emit(taken);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => log::warn!("sessions missed {n} events"),
                Err(_) => return,
            },
            _ = tick.tick() => orphans(&app).await,
        }
    }
}

fn takeover(app: &App, e: &peerlink::Event) -> Vec<peerlink::Event> {
    let (Some(device), Some(value)) = (&e.device, &e.value) else { return Vec::new() };
    if !restorable(&e.kind) && e.kind != "power" {
        return Vec::new();
    }
    let value = match e.kind.as_str() {
        "volume" => value.get("level").cloned().unwrap_or(Value::Null),
        _ => value.clone(),
    };
    let origin = e.origin.clone().unwrap_or_default();
    let settle = Duration::from_secs(app.cfg().cec.settle_secs);
    let standby = e.kind == "power" && value == json!("standby");
    let mut out = Vec::new();
    let mut sessions = app.sessions.lock().unwrap();
    for s in sessions.list.iter_mut().filter(|s| s.owner != origin) {
        // Side effects of the session's own commands on the bus are not someone else's change.
        let settling = s.last_cmd.iter().any(|(d, t)| (d == device || device == BUS) && t.elapsed() < settle);
        if settling && origin == "cec" {
            continue;
        }
        let session_turned_it_off =
            s.held.iter().any(|h| &h.device == device && h.field == "power" && h.set == json!("standby"));
        for h in s.held.iter_mut().filter(|h| &h.device == device && !h.taken_over) {
            let taken = if standby {
                !session_turned_it_off // someone else turned the device off: the whole device
            } else {
                h.field == e.kind && h.set != value
            };
            if taken {
                h.taken_over = true;
                out.push(session_event(&s.owner, &s.name, "taken_over", Some(device), Some(&h.field)));
            }
        }
    }
    if !out.is_empty() {
        sessions.save();
    }
    out
}

async fn orphans(app: &Arc<App>) {
    let timeout = Duration::from_secs(app.cfg().cec.orphan_timeout_secs);
    let due: Vec<(String, String)> = {
        let peers = app.peers.lock().unwrap();
        let mut sessions = app.sessions.lock().unwrap();
        sessions
            .list
            .iter_mut()
            .filter_map(|s| {
                let offline = peers.get(&s.owner).is_some_and(|p| !p.online);
                s.owner_offline_since = if offline { s.owner_offline_since.or(Some(Instant::now())) } else { None };
                s.owner_offline_since.filter(|t| t.elapsed() >= timeout).map(|_| (s.owner.clone(), s.name.clone()))
            })
            .collect()
    };
    for (owner, name) in due {
        log::info!("session {owner}/{name}: owner gone for {}s, restoring", timeout.as_secs());
        restore_session(app, &owner, &name).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_session(last_cmd_ago: Duration) -> Arc<App> {
        let dir = std::env::temp_dir().join(format!("b2c-session-{}-{}", std::process::id(), crate::app::now_millis()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::new(dir, crate::config::Config::default());
        let held = |device: &str, field: &str, set: Value| Held {
            device: device.into(),
            field: field.into(),
            saved: Some(json!("x")),
            set,
            taken_over: false,
        };
        app.sessions.lock().unwrap().list.push(Session {
            owner: "speaker".into(),
            name: "main".into(),
            held: vec![held("audio", "power", json!("on")), held(BUS, "source", json!("board"))],
            tv_was_on: Some(false),
            restore_at: None,
            last_cmd: vec![
                ("audio".into(), Instant::now() - last_cmd_ago),
                (BUS.into(), Instant::now() - last_cmd_ago),
            ],
            owner_offline_since: None,
        });
        app
    }

    fn ev(device: &str, kind: &str, value: Value, origin: &str) -> peerlink::Event {
        crate::catalog::event(device, kind, value, origin)
    }

    fn taken(app: &App) -> Vec<String> {
        let sessions = app.sessions.lock().unwrap();
        sessions.list[0].held.iter().filter(|h| h.taken_over).map(|h| h.field.clone()).collect()
    }

    #[test]
    fn side_effects_in_the_settle_window_are_not_a_takeover() {
        let app = app_with_session(Duration::from_secs(1));
        assert!(takeover(&app, &ev(BUS, "source", json!("tv"), "cec")).is_empty());
        assert!(taken(&app).is_empty());
    }

    #[test]
    fn another_source_after_the_window_is_a_takeover() {
        let app = app_with_session(Duration::from_secs(60));
        assert!(takeover(&app, &ev(BUS, "source", json!("board"), "cec")).is_empty()); // same value
        assert_eq!(takeover(&app, &ev(BUS, "source", json!("tv"), "cec")).len(), 1);
        assert_eq!(taken(&app), ["source"]);
    }

    #[test]
    fn the_owner_never_takes_over_its_own_session() {
        let app = app_with_session(Duration::from_secs(60));
        assert!(takeover(&app, &ev("audio", "power", json!("standby"), "speaker")).is_empty());
    }

    #[test]
    fn standby_by_someone_else_takes_the_whole_device() {
        let app = app_with_session(Duration::from_secs(60));
        takeover(&app, &ev("audio", "power", json!("standby"), "homeassistant"));
        assert_eq!(taken(&app), ["power"]);
        let target = target_for("audio", "volume", json!(30));
        assert_eq!(target.volume, Some(peerlink::Volume::Level(30)));
    }
}

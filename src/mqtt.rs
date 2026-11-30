//! MQTT: the peer protocol (design section 3) and Home Assistant discovery (section 9).

use crate::app::{App, Level, Peer, Problem};
use crate::catalog::BUS;
use peerlink::{Action, Command, Info, RepeatFilter, Target};
use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS, TlsConfiguration, Transport};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub async fn run(app: Arc<App>) {
    let mut cfg = app.cfg();
    // As a Home Assistant app, the broker comes from the Supervisor; Mosquitto may be
    // installed later, so keep asking.
    while !cfg.mqtt.enabled {
        if let Some(m) = tokio::task::spawn_blocking(supervisor_mqtt).await.ok().flatten() {
            log::info!("mqtt: using the broker from the Home Assistant Supervisor");
            cfg.mqtt = crate::config::MqttConfig { enabled: true, ..m };
            break;
        }
        app.set_problem(
            Problem::new(
                "mqtt",
                Level::Info,
                "No MQTT broker",
                "Home Assistant entities and the link with bluetooth-to-speaker need an MQTT broker.",
            )
            .fix(&["# Home Assistant: install the Mosquitto app and the MQTT integration", "# else set MQTT_HOST"]),
        );
        if std::env::var("SUPERVISOR_TOKEN").is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
    let (node, base) = (app.node.clone(), app.base.clone());
    let avail = format!("{base}/availability");
    let mut opts = MqttOptions::new(node.clone(), cfg.mqtt.host.clone(), cfg.mqtt.port);
    opts.set_keep_alive(Duration::from_secs(30));
    // Clean session: commands sent while the gateway was offline never run late (design 3.1).
    opts.set_clean_session(true);
    if !cfg.mqtt.username.is_empty() {
        opts.set_credentials(cfg.mqtt.username.clone(), cfg.mqtt.password.clone());
    }
    opts.set_last_will(LastWill::new(avail.clone(), "offline", QoS::AtLeastOnce, true));
    if cfg.mqtt.tls {
        match tls_config(&cfg.mqtt.ca_file) {
            Ok(t) => {
                opts.set_transport(Transport::tls_with_config(t));
            }
            Err(e) => {
                app.set_problem(Problem::new("mqtt", Level::Error, "MQTT TLS setup failed", e));
                return;
            }
        }
    }
    let (client, mut eventloop) = AsyncClient::new(opts, 128);
    *app.mqtt.lock().unwrap() = Some(client.clone());
    tokio::spawn(publisher(app.clone(), client.clone()));
    tokio::spawn(event_publisher(app.clone(), client.clone()));

    let mut repeats = RepeatFilter::new(Duration::from_secs(60));
    loop {
        match eventloop.poll().await {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                log::info!("mqtt connected to {}:{}", cfg.mqtt.host, cfg.mqtt.port);
                app.clear_problem("mqtt");
                // Own task: publishing waits for room in the queue that only this loop empties.
                let (app, client) = (app.clone(), client.clone());
                tokio::spawn(async move { announce(&app, &client).await });
            }
            Ok(Event::Incoming(Packet::Publish(p))) => {
                on_publish(&app, &client, &mut repeats, &p.topic, &p.payload, p.retain);
            }
            Ok(_) => {}
            Err(e) => {
                app.set_problem(Problem::new(
                    "mqtt",
                    Level::Warning,
                    "Cannot reach the MQTT broker",
                    format!("{}:{}: {e}. Home Assistant and the peer link do not work.", cfg.mqtt.host, cfg.mqtt.port),
                ));
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

fn tls_config(ca_file: &str) -> Result<TlsConfiguration, String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::CertificateDer;
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_file_iter(ca_file).map_err(|e| format!("{ca_file}: {e}"))? {
        roots.add(cert.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConfiguration::Rustls(Arc::new(config)))
}

async fn announce(app: &App, client: &AsyncClient) {
    let base = &app.base;
    let _ = client.subscribe(format!("{base}/cmd"), QoS::AtLeastOnce).await;
    let _ = client.subscribe(format!("{base}/ha/#"), QoS::AtMostOnce).await;
    let _ = client.subscribe(format!("{}/+", peerlink::DISCOVERY_ROOT), QoS::AtLeastOnce).await;
    let info = serde_json::to_string(&app.info()).unwrap_or_default();
    let _ = client.publish(peerlink::discovery_topic(&app.node), QoS::AtLeastOnce, true, info).await;
    let _ = client.publish(format!("{base}/availability"), QoS::AtLeastOnce, true, "online").await;
    // A restarted broker may have lost the retained topics.
    let state = serde_json::to_string(&app.model.lock().unwrap().state(app.bus.is_up())).unwrap_or_default();
    let _ = client.publish(format!("{base}/state"), QoS::AtLeastOnce, true, state).await;
    let problems: Vec<String> =
        app.problems().into_iter().filter(|p| p.level != Level::Info).map(|p| p.title).collect();
    let _ = client
        .publish(
            format!("{base}/problems"),
            QoS::AtLeastOnce,
            true,
            serde_json::to_string(&problems).unwrap_or_default(),
        )
        .await;
    publish_catalog(app, client, true).await;
}

fn on_publish(
    app: &Arc<App>,
    client: &AsyncClient,
    repeats: &mut RepeatFilter,
    topic: &str,
    payload: &[u8],
    retain: bool,
) {
    let base = &app.base;
    if topic == format!("{base}/cmd") {
        if retain {
            log::warn!("ignored a retained command (it would run again on every restart)");
            return;
        }
        let cmd: Command = match serde_json::from_slice(payload) {
            Ok(c) => c,
            Err(e) => return log::warn!("bad command: {e}"),
        };
        if !peerlink::valid_node(&cmd.from) || !repeats.first(&cmd.from, &cmd.id, Instant::now()) {
            return;
        }
        let (app, client) = (app.clone(), client.clone());
        tokio::spawn(async move {
            let (from, wants_reply) = (cmd.from.clone(), cmd.reply);
            let reply = crate::command::execute(&app, cmd).await;
            if wants_reply {
                let topic = peerlink::reply_topic(&app.base, &from);
                let _ = client
                    .publish(topic, QoS::AtLeastOnce, false, serde_json::to_string(&reply).unwrap_or_default())
                    .await;
            }
        });
    } else if let Some(rest) = topic.strip_prefix(&format!("{base}/ha/")) {
        if !retain {
            ha_command(app, rest, &String::from_utf8_lossy(payload));
        }
    } else if let Some(node) = topic.strip_prefix(&format!("{}/", peerlink::DISCOVERY_ROOT)) {
        on_peer_info(app, client, node, payload);
    } else if let Some(node) = peer_by_availability(app, topic) {
        let online = payload == b"online";
        if let Some(p) = app.peers.lock().unwrap().get_mut(&node) {
            p.online = online;
        }
        app.notify();
    }
}

fn on_peer_info(app: &App, client: &AsyncClient, node: &str, payload: &[u8]) {
    if node == app.node {
        return;
    }
    if payload.is_empty() {
        app.peers.lock().unwrap().remove(node);
        return app.notify();
    }
    let Ok(info) = serde_json::from_slice::<Info>(payload) else { return };
    if info.peer_api != peerlink::PEER_API || info.node != node {
        return log::info!("peer {node}: protocol {} not supported", info.peer_api);
    }
    let topic = format!("{}/availability", info.base);
    app.peers.lock().unwrap().insert(node.into(), Peer { info, online: false });
    let client = client.clone();
    tokio::spawn(async move {
        let _ = client.subscribe(topic, QoS::AtLeastOnce).await;
    });
    app.notify();
}

fn peer_by_availability(app: &App, topic: &str) -> Option<String> {
    let base = topic.strip_suffix("/availability")?;
    app.peers.lock().unwrap().values().find(|p| p.info.base == base).map(|p| p.info.node.clone())
}

/// Home Assistant entities publish plain values to `<base>/ha/<device>/<field>`.
fn ha_command(app: &Arc<App>, path: &str, payload: &str) {
    let Some((device, field)) = path.split_once('/') else { return };
    let payload = payload.trim().to_string();
    let mut cmd = Command::new(format!("ha-{}", crate::app::now_millis()), "homeassistant", Action::Apply);
    let mut t = Target { device: device.into(), ..Default::default() };
    match field {
        "rescan" => cmd.action = Action::Rescan,
        "power" => t.power = Some(payload),
        "source" => t.source = Some(payload),
        "audio_input" => t.audio_input = Some(payload),
        "system_audio" => t.system_audio = Some(payload),
        "volume" => {
            t.volume = Some(match payload.parse::<f64>() {
                Ok(v) => peerlink::Volume::Level(v.clamp(0.0, 100.0).round() as u8),
                Err(_) => peerlink::Volume::Step(payload),
            })
        }
        "key" => t.key = Some(peerlink::Key::Name(payload)),
        _ => return,
    }
    if cmd.action == Action::Apply {
        cmd.targets.push(t);
    }
    let (app, path) = (app.clone(), path.to_string());
    tokio::spawn(async move {
        let reply = crate::command::execute(&app, cmd).await;
        if !reply.ok {
            log::info!("Home Assistant command {path}: {}", serde_json::to_string(&reply.results).unwrap_or_default());
        }
    });
}

/// State on every change (debounced); the catalog and HA discovery when they change.
async fn publisher(app: Arc<App>, client: AsyncClient) {
    let mut rx = app.changed.subscribe();
    let (mut last_state, mut last_info, mut last_problems) = (String::new(), String::new(), String::new());
    loop {
        if rx.changed().await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        publish_catalog(&app, &client, false).await;
        let state = serde_json::to_string(&app.model.lock().unwrap().state(app.bus.is_up())).unwrap_or_default();
        if state != last_state {
            let _ = client.publish(format!("{}/state", app.base), QoS::AtLeastOnce, true, state.clone()).await;
            last_state = state;
        }
        // A rename changes the announcement; problems feed the HA problem sensor.
        let info = serde_json::to_string(&app.info()).unwrap_or_default();
        if info != last_info {
            let _ = client.publish(peerlink::discovery_topic(&app.node), QoS::AtLeastOnce, true, info.clone()).await;
            last_info = info;
        }
        let problems: Vec<String> =
            app.problems().into_iter().filter(|p| p.level != Level::Info).map(|p| p.title).collect();
        let problems = serde_json::to_string(&problems).unwrap_or_default();
        if problems != last_problems {
            let _ = client.publish(format!("{}/problems", app.base), QoS::AtLeastOnce, true, problems.clone()).await;
            last_problems = problems;
        }
    }
}

async fn event_publisher(app: Arc<App>, client: AsyncClient) {
    let mut events = app.events.subscribe();
    loop {
        let e = match events.recv().await {
            Ok(e) => e,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                log::warn!("mqtt missed {n} events");
                continue;
            }
            Err(_) => return,
        };
        let text = serde_json::to_string(&e).unwrap_or_default();
        let _ = client.publish(format!("{}/event", app.base), QoS::AtLeastOnce, false, text).await;
        if let (Some(device), Some(key)) = (&e.device, &e.key) {
            let payload = json!({ "event_type": key }).to_string();
            let _ = client.publish(format!("{}/key/{device}", app.base), QoS::AtMostOnce, false, payload).await;
        }
    }
}

/// What was last published: the catalog with the settings that shape HA discovery, and the
/// discovery topics, so entities that are gone can be removed.
struct Published {
    key: String,
    topics: HashSet<String>,
}

static PUBLISHED: std::sync::LazyLock<std::sync::Mutex<Published>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Published { key: String::new(), topics: HashSet::new() }));

/// `devices` topic and HA discovery, when the catalog, the name, the key buttons or the
/// prefix changed (or `force`). Entities no longer offered get an empty config (removed).
async fn publish_catalog(app: &App, client: &AsyncClient, force: bool) {
    let catalog = app.model.lock().unwrap().catalog();
    let text = serde_json::to_string(&catalog).unwrap_or_default();
    let cfg = app.cfg();
    let key = format!("{text}|{}|{:?}|{}", cfg.name, cfg.ha.key_buttons, cfg.mqtt.discovery_prefix);
    let entities = discovery(app, &catalog, &cfg.mqtt.discovery_prefix, &cfg.ha.key_buttons);
    let gone: Vec<String> = {
        let mut last = PUBLISHED.lock().unwrap();
        if !force && last.key == key {
            return;
        }
        last.key = key;
        let now: HashSet<String> = entities.iter().map(|(t, _)| t.clone()).collect();
        let gone = last.topics.difference(&now).cloned().collect();
        last.topics = now;
        gone
    };
    let _ = client.publish(format!("{}/devices", app.base), QoS::AtLeastOnce, true, text).await;
    for (topic, payload) in entities {
        let _ = client.publish(topic, QoS::AtLeastOnce, true, payload.to_string()).await;
    }
    for topic in gone {
        let _ = client.publish(topic, QoS::AtLeastOnce, true, "").await;
    }
}

/// Remove a forgotten device's entities from Home Assistant.
pub async fn forget(app: &App, device: &peerlink::Device) {
    let Some(client) = app.mqtt.lock().unwrap().clone() else { return };
    let cfg = app.cfg();
    let catalog = peerlink::Devices { devices: vec![device.clone()] };
    for (topic, _) in discovery(app, &catalog, &cfg.mqtt.discovery_prefix, &cfg.ha.key_buttons) {
        let _ = client.publish(topic, QoS::AtLeastOnce, true, "").await;
    }
}

/// HA discovery messages. `unique_id` is `<node>_<device>_<capability>`: it never changes,
/// so entity ids and automations survive restarts and unplugged devices (design section 4).
fn discovery(app: &App, catalog: &peerlink::Devices, prefix: &str, key_buttons: &[String]) -> Vec<(String, Value)> {
    let (node, base) = (&app.node, &app.base);
    let cfg = app.cfg();
    let state = format!("{base}/state");
    let gateway = json!({
        "identifiers": [node],
        "name": cfg.name,
        "manufacturer": "bluetooth-to-hdmi-cec",
        "model": "HDMI-CEC gateway",
        "sw_version": crate::VERSION,
        "configuration_url": app.info().url,
    });
    let mut out = Vec::new();
    for d in &catalog.devices {
        let dev_ref = format!("devices['{}']", d.id);
        let device = if d.id == BUS {
            gateway.clone()
        } else {
            json!({
                "identifiers": [format!("{node}_{}", d.id)],
                "name": d.name,
                "manufacturer": d.vendor.clone().unwrap_or_else(|| "HDMI-CEC".into()),
                "model": d.kind,
                "via_device": node,
            })
        };
        let availability = if d.id == BUS {
            json!([{ "topic": format!("{base}/availability") }])
        } else {
            json!([
                { "topic": format!("{base}/availability") },
                { "topic": state, "value_template": format!("{{{{ 'online' if value_json.{dev_ref}.online else 'offline' }}}}") },
            ])
        };
        let mut entity = |component: &str, cap: &str, name: &str, extra: Value| {
            let id = format!("{node}_{}_{cap}", d.id);
            let mut e = json!({
                "unique_id": id,
                // Only used when HA first creates the entity; the unique id keeps it after that.
                "default_entity_id": format!("{component}.{}", slug(&format!("{}_{cap}", d.name))),
                "name": name,
                "device": device,
                "availability": availability,
                "availability_mode": "all",
            });
            for (k, v) in extra.as_object().into_iter().flatten() {
                e[k] = v.clone();
            }
            out.push((format!("{prefix}/{component}/{node}/{}_{cap}/config", d.id), e));
        };
        let cmd = |field: &str| format!("{base}/ha/{}/{field}", d.id);
        let c = &d.capabilities;
        if c.power.is_some() {
            entity(
                "switch",
                "power",
                "Power",
                json!({
                    "command_topic": cmd("power"), "payload_on": "on", "payload_off": "standby",
                    "state_topic": state, "value_template": format!("{{{{ value_json.{dev_ref}.power | default('standby') }}}}"),
                    "state_on": "on", "state_off": "standby", "icon": "mdi:power",
                }),
            );
        }
        for (cap, opts, template) in [
            ("source", c.source.as_ref(), "value_json.bus.source"),
            ("audio_input", c.audio_input.as_ref(), &format!("value_json.{dev_ref}.audio_input") as &str),
        ] {
            let Some(opts) = opts else { continue };
            let names: Vec<&str> = opts.options.iter().map(|o| o.name.as_str()).collect();
            let to_id: serde_json::Map<String, Value> =
                opts.options.iter().map(|o| (o.name.clone(), json!(o.id))).collect();
            let to_name: serde_json::Map<String, Value> =
                opts.options.iter().map(|o| (o.id.clone(), json!(o.name))).collect();
            entity(
                "select",
                cap,
                if cap == "source" { "Source" } else { "Audio input" },
                json!({
                    "command_topic": cmd(cap),
                    "command_template": format!("{{{{ {}[value] }}}}", Value::Object(to_id)),
                    "state_topic": state,
                    // "None": unknown, instead of keeping a stale option.
                    "value_template": format!("{{{{ {}.get({template}, 'None') }}}}", Value::Object(to_name)),
                    "options": names,
                    "icon": "mdi:video-input-hdmi",
                }),
            );
        }
        if c.system_audio.is_some() {
            entity(
                "switch",
                "system_audio",
                "System audio",
                json!({
                    "command_topic": cmd("system_audio"), "payload_on": "on", "payload_off": "off",
                    "state_topic": state, "value_template": format!("{{{{ value_json.{dev_ref}.system_audio | default('off') }}}}"),
                    "state_on": "on", "state_off": "off", "icon": "mdi:speaker",
                }),
            );
        }
        if let Some(v) = &c.volume {
            if v.absolute {
                entity(
                    "number",
                    "volume",
                    "Volume",
                    json!({
                        "command_topic": cmd("volume"), "min": 0, "max": 100,
                        "state_topic": state, "value_template": format!("{{{{ value_json.{dev_ref}.volume | default(0) }}}}"),
                        "icon": "mdi:volume-high",
                    }),
                );
            }
            for (step, label, icon) in [
                ("up", "Volume up", "mdi:volume-plus"),
                ("down", "Volume down", "mdi:volume-minus"),
                ("mute", "Mute", "mdi:volume-mute"),
            ] {
                entity(
                    "button",
                    &format!("volume_{step}"),
                    label,
                    json!({ "command_topic": cmd("volume"), "payload_press": step, "icon": icon }),
                );
            }
        }
        if let Some(keys) = &c.key {
            for k in key_buttons.iter().filter(|k| keys.keys.contains(k)) {
                entity(
                    "button",
                    &format!("key_{k}"),
                    &format!("Key {k}"),
                    json!({ "command_topic": cmd("key"), "payload_press": k, "icon": "mdi:remote" }),
                );
            }
        }
        if c.remote.is_some() {
            let types: Vec<&str> = crate::cec::msg::KEYS.iter().map(|(n, _)| *n).collect();
            entity(
                "event",
                "remote_key",
                "Remote key",
                json!({
                    "state_topic": format!("{base}/key/{}", d.id), "event_types": types, "icon": "mdi:remote",
                }),
            );
        }
        if d.id == BUS {
            entity(
                "button",
                "rescan",
                "Rescan devices",
                json!({ "command_topic": cmd("rescan"), "entity_category": "diagnostic", "icon": "mdi:refresh" }),
            );
            let names: serde_json::Map<String, Value> =
                c.source.iter().flat_map(|o| &o.options).map(|o| (o.id.clone(), json!(o.name))).collect();
            entity(
                "sensor",
                "active_source",
                "Active source",
                json!({
                    "state_topic": state,
                    "value_template": format!("{{{{ {}.get(value_json.bus.source, value_json.bus.source) }}}}", Value::Object(names)),
                    "icon": "mdi:video-input-hdmi",
                }),
            );
            entity(
                "binary_sensor",
                "problem",
                "Setup problem",
                json!({
                    "state_topic": format!("{base}/problems"),
                    "value_template": "{{ 'ON' if value_json | length > 0 else 'OFF' }}",
                    "json_attributes_topic": format!("{base}/problems"),
                    "json_attributes_template": "{{ {'problems': value_json} | tojson }}",
                    "device_class": "problem",
                    "entity_category": "diagnostic",
                }),
            );
        }
    }
    out
}

/// "LG TV_power" -> "lg_tv_power".
fn slug(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    s.split('_').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_")
}

/// MQTT broker from the Home Assistant Supervisor, when running as a Home Assistant app.
fn supervisor_mqtt() -> Option<crate::config::MqttConfig> {
    let token = std::env::var("SUPERVISOR_TOKEN").ok()?;
    let body = ureq::get("http://supervisor/services/mqtt")
        .set("Authorization", &format!("Bearer {token}"))
        .timeout(Duration::from_secs(5))
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let v: Value = serde_json::from_str(&body).ok()?;
    let d = v.get("data")?;
    let text = |k: &str| d.get(k).and_then(|s| s.as_str()).unwrap_or_default().to_string();
    Some(crate::config::MqttConfig {
        host: text("host"),
        port: d.get("port").and_then(|p| p.as_u64()).unwrap_or(1883) as u16,
        username: text("username"),
        password: text("password"),
        tls: d.get("ssl").and_then(|s| s.as_bool()).unwrap_or(false),
        ..Default::default()
    })
}

//! Pairing through the host's BlueZ (design 11.4): a pairing agent that accepts phones only
//! while the pairing window is open. When bluetooth-to-speaker runs on the same host it owns
//! pairing, and the Pair button asks it to open its window.

use crate::app::{now, App};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use zbus::Connection;
use zbus::{ObjectPath, OwnedVariant, Variant};

const AGENT_PATH: &str = "/io/bluetooth_to_hdmi_cec/agent";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

struct Agent {
    app: Arc<App>,
}

impl Agent {
    fn allow(&self) -> Result<(), AgentError> {
        if self.app.pairing_open() {
            Ok(())
        } else {
            Err(AgentError::Rejected("pairing window closed".into()))
        }
    }
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    async fn release(&self) {}
    async fn request_pin_code(&self, _device: ObjectPath<'_>) -> Result<String, AgentError> {
        self.allow().map(|_| "0000".into())
    }
    async fn display_pin_code(&self, _device: ObjectPath<'_>, _pincode: String) -> Result<(), AgentError> {
        self.allow()
    }
    async fn request_passkey(&self, _device: ObjectPath<'_>) -> Result<u32, AgentError> {
        self.allow().map(|_| 0)
    }
    async fn display_passkey(&self, _device: ObjectPath<'_>, _passkey: u32, _entered: u16) {}
    async fn request_confirmation(&self, _device: ObjectPath<'_>, _passkey: u32) -> Result<(), AgentError> {
        self.allow()
    }
    async fn request_authorization(&self, _device: ObjectPath<'_>) -> Result<(), AgentError> {
        self.allow()
    }
    async fn authorize_service(
        &self,
        device: ObjectPath<'_>,
        _uuid: String,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), AgentError> {
        let paired =
            get_prop(conn, device.as_str(), "org.bluez.Device1", "Paired").await.and_then(|v| bool::try_from(v).ok())
                == Some(true);
        if paired {
            Ok(())
        } else {
            self.allow()
        }
    }
    async fn cancel(&self) {}
}

pub async fn run(app: Arc<App>) {
    if app.cfg().bluetooth.agent == "off" {
        return;
    }
    loop {
        if let Err(e) = session(&app).await {
            log::debug!("bluez: {e}");
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

async fn session(app: &Arc<App>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    conn.object_server().at(AGENT_PATH, Agent { app: app.clone() }).await?;
    let path = ObjectPath::try_from(AGENT_PATH)?;
    let manager = |method: &'static str| {
        let (conn, path) = (conn.clone(), path.clone());
        async move {
            match method {
                "RegisterAgent" => {
                    call(&conn, "/org/bluez", "org.bluez.AgentManager1", method, &(path, "NoInputNoOutput")).await
                }
                _ => call(&conn, "/org/bluez", "org.bluez.AgentManager1", method, &(path,)).await,
            }
        }
    };
    manager("RegisterAgent").await?;
    let mut is_default = false;
    loop {
        let want_default = !speaker_on_this_host(app) && app.cfg().bluetooth.agent != "passive";
        if want_default != is_default {
            if want_default {
                manager("RequestDefaultAgent").await?;
            } else {
                // BlueZ has no "step down": register again without asking to be the default.
                let _ = manager("UnregisterAgent").await;
                manager("RegisterAgent").await?;
            }
            log::info!(
                "pairing agent: {}",
                if want_default { "default" } else { "passive (bluetooth-to-speaker pairs)" }
            );
            is_default = want_default;
        }
        tokio::select! {
            _ = app.pair_request.notified() => pair(app, &conn, is_default).await,
            _ = tokio::time::sleep(Duration::from_secs(30)) => {
                // A BlueZ restart drops the agent: start over.
                call(&conn, "/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", &()).await?;
            }
        }
    }
}

/// bluetooth-to-speaker announces itself with the same IP: it shares this host's BlueZ.
fn speaker_on_this_host(app: &App) -> bool {
    let ip = crate::net::local_ip().map(|i| i.to_string()).unwrap_or_default();
    app.peers.lock().unwrap().values().any(|p| {
        p.online
            && p.info.app == "bluetooth-to-speaker"
            && p.info.url.split("//").nth(1).and_then(|h| h.split(':').next()) == Some(&ip)
    })
}

async fn pair(app: &Arc<App>, conn: &Connection, is_default: bool) {
    if !is_default {
        let speaker = app
            .peers
            .lock()
            .unwrap()
            .values()
            .find(|p| p.info.app == "bluetooth-to-speaker" && p.online)
            .map(|p| p.info.base.clone());
        let client = app.mqtt.lock().unwrap().clone();
        if let (Some(base), Some(client)) = (speaker, client) {
            log::info!("pairing: asking bluetooth-to-speaker to open its pairing window");
            let _ = client.publish(format!("{base}/cmd/pair"), rumqttc::QoS::AtLeastOnce, false, "").await;
        }
        return;
    }
    let cfg = app.cfg();
    let adapter = format!("/org/bluez/{}", cfg.bluetooth.adapter);
    app.pairing_until.store(now() + cfg.bluetooth.pairing_window_secs, Ordering::Relaxed);
    app.notify();
    for (prop, on) in [("Pairable", true), ("Discoverable", true)] {
        if let Err(e) = set_prop(conn, &adapter, prop, on).await {
            log::warn!("pairing: {adapter} {prop}: {e}");
        }
    }
    log::info!("pairing window open for {}s", cfg.bluetooth.pairing_window_secs);
    tokio::time::sleep(Duration::from_secs(cfg.bluetooth.pairing_window_secs)).await;
    for prop in ["Discoverable", "Pairable"] {
        let _ = set_prop(conn, &adapter, prop, false).await;
    }
    app.pairing_until.store(0, Ordering::Relaxed);
    app.notify();
}

async fn call<B>(conn: &Connection, path: &str, iface: &str, method: &str, body: &B) -> zbus::Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    conn.call_method(Some("org.bluez"), path, Some(iface), method, body).await.map(|_| ())
}

async fn get_prop(conn: &Connection, path: &str, iface: &str, name: &str) -> Option<OwnedVariant> {
    let reply = conn
        .call_method(Some("org.bluez"), path, Some("org.freedesktop.DBus.Properties"), "Get", &(iface, name))
        .await
        .ok()?;
    reply.body().deserialize::<OwnedVariant>().ok()
}

async fn set_prop(conn: &Connection, path: &str, name: &str, value: bool) -> zbus::Result<()> {
    conn.call_method(
        Some("org.bluez"),
        path,
        Some("org.freedesktop.DBus.Properties"),
        "Set",
        &("org.bluez.Adapter1", name, Variant::Bool(value)),
    )
    .await
    .map(|_| ())
}

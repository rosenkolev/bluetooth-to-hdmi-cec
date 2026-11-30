use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Gateway name shown to people. Default: board model and HDMI port.
    pub name: String,
    pub http: HttpConfig,
    pub cec: CecConfig,
    pub hid: HidConfig,
    pub bluetooth: BluetoothConfig,
    pub mqtt: MqttConfig,
    pub ha: HaConfig,
    /// Quirk overrides by vendor id, e.g. `"0000F0": {"min_gap_ms": 400}`.
    pub quirks: BTreeMap<String, crate::quirks::QuirkOverride>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HttpConfig {
    pub port: u16,
    /// Bearer token for the HTTP API; empty: no login (Home Assistant ingress never needs it).
    pub token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CecConfig {
    /// Adapter, e.g. /dev/cec0.
    pub device: String,
    /// How the board shows up on the bus: playback, recorder or tuner.
    pub device_type: String,
    /// Physical address to use when the adapter has none (TV off), e.g. "2.0.0.0". Empty: from EDID.
    pub physical_address: String,
    /// Name shown in the TV's input list (14 characters at most). Empty: the gateway name.
    pub osd_name: String,
    /// Act as the audio system so TV volume keys reach consumers. The TV mutes its own speakers.
    pub audio_system: bool,
    /// Also see messages between other devices (needs CAP_NET_ADMIN and driver support).
    pub monitor_all: bool,
    /// Allow raw CEC frames over HTTP (debugging).
    pub allow_raw: bool,
    pub power_poll_secs: u64,
    /// Devices whose power is polled.
    pub power_poll: Vec<String>,
    /// After a session's command, changes on that device are side effects for this long.
    pub settle_secs: u64,
    /// A session whose owner went offline is ended (with restore) after this long.
    pub orphan_timeout_secs: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HidConfig {
    /// Read phone keys (Bluetooth keyboards) from /dev/input.
    pub enabled: bool,
    /// Device that receives the keys: a device id, or "source" for the current source.
    pub target: String,
    /// Extra input devices by Bluetooth address, besides Bluetooth keyboards.
    pub devices: Vec<String>,
    /// evdev key name (e.g. KEY_HOMEPAGE) to CEC key name (e.g. home).
    pub keymap: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BluetoothConfig {
    pub adapter: String,
    /// auto, default, passive or off (see design 11.4).
    pub agent: String,
    pub pairing_window_secs: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MqttConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub tls: bool,
    /// CA certificates (PEM) for TLS.
    pub ca_file: String,
    pub discovery_prefix: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HaConfig {
    /// Remote keys offered as Home Assistant buttons.
    pub key_buttons: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            name: String::new(),
            http: HttpConfig { port: 8781, token: String::new() },
            cec: CecConfig::default(),
            hid: HidConfig::default(),
            bluetooth: BluetoothConfig { adapter: "hci0".into(), agent: "auto".into(), pairing_window_secs: 120 },
            mqtt: MqttConfig::default(),
            ha: HaConfig {
                key_buttons: ["up", "down", "left", "right", "ok", "back", "home"].map(String::from).to_vec(),
            },
            quirks: BTreeMap::new(),
        }
    }
}

impl Default for HttpConfig {
    fn default() -> Self {
        Config::default().http
    }
}

impl Default for CecConfig {
    fn default() -> Self {
        CecConfig {
            device: "/dev/cec0".into(),
            device_type: "playback".into(),
            physical_address: String::new(),
            osd_name: String::new(),
            audio_system: false,
            monitor_all: false,
            allow_raw: false,
            power_poll_secs: 30,
            power_poll: vec!["tv".into(), "audio".into()],
            settle_secs: 10,
            orphan_timeout_secs: 600,
        }
    }
}

impl Default for HidConfig {
    fn default() -> Self {
        HidConfig { enabled: true, target: "tv".into(), devices: Vec::new(), keymap: BTreeMap::new() }
    }
}

impl Default for BluetoothConfig {
    fn default() -> Self {
        Config::default().bluetooth
    }
}

impl Default for MqttConfig {
    fn default() -> Self {
        MqttConfig {
            enabled: false,
            host: "localhost".into(),
            port: 1883,
            username: String::new(),
            password: String::new(),
            tls: false,
            ca_file: "/etc/ssl/certs/ca-certificates.crt".into(),
            discovery_prefix: "homeassistant".into(),
        }
    }
}

impl Default for HaConfig {
    fn default() -> Self {
        Config::default().ha
    }
}

/// Set when the settings file exists but could not be read: saving is off, so the
/// defaults in use never replace it.
pub static UNREADABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Config {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("config.json")
    }

    pub fn load(data_dir: &Path) -> Config {
        let path = Self::path(data_dir);
        let mut cfg = match crate::store::load::<Config>(&path) {
            Ok(Some(c)) => c,
            Ok(None) => {
                let mut c = Config::default();
                if let Ok(v) = std::env::var("GATEWAY_NAME") {
                    c.name = v;
                }
                c
            }
            Err(e) => {
                log::error!("cannot read {}: {e}; using defaults and not saving", path.display());
                UNREADABLE.store(true, std::sync::atomic::Ordering::Relaxed);
                Config::default()
            }
        };
        // Deployment settings: the environment always wins.
        let env = |k: &str| std::env::var(k).ok();
        if let Some(v) = env("CEC_DEVICE") {
            cfg.cec.device = v;
        }
        if let Some(v) = env("BT_ADAPTER") {
            cfg.bluetooth.adapter = v;
        }
        if let Some(p) = env("HTTP_PORT").and_then(|v| v.parse().ok()) {
            cfg.http.port = p;
        }
        if let Some(v) = env("MQTT_HOST") {
            cfg.mqtt.enabled = true;
            cfg.mqtt.host = v;
        }
        if let Some(p) = env("MQTT_PORT").and_then(|v| v.parse().ok()) {
            cfg.mqtt.port = p;
        }
        if let Some(v) = env("MQTT_USERNAME") {
            cfg.mqtt.username = v;
        }
        if let Some(v) = env("MQTT_PASSWORD") {
            cfg.mqtt.password = v;
        }
        cfg.sanitize();
        cfg
    }

    pub fn sanitize(&mut self) {
        if self.name.trim().is_empty() {
            self.name = default_name(&self.cec.device);
        }
        if !["playback", "recorder", "tuner"].contains(&self.cec.device_type.as_str()) {
            self.cec.device_type = "playback".into();
        }
        if !["auto", "default", "passive", "off"].contains(&self.bluetooth.agent.as_str()) {
            self.bluetooth.agent = "auto".into();
        }
        self.cec.power_poll_secs = self.cec.power_poll_secs.clamp(5, 3600);
        self.cec.settle_secs = self.cec.settle_secs.clamp(1, 120);
        self.bluetooth.pairing_window_secs = self.bluetooth.pairing_window_secs.clamp(10, 600);
        self.cec.osd_name = self.cec.osd_name.chars().filter(char::is_ascii).take(14).collect();
    }

    pub fn osd_name(&self) -> String {
        if self.cec.osd_name.is_empty() {
            self.name.chars().filter(char::is_ascii).take(14).collect()
        } else {
            self.cec.osd_name.clone()
        }
    }

    pub fn save(&self, data_dir: &Path) {
        if UNREADABLE.load(std::sync::atomic::Ordering::Relaxed) {
            return; // the user's settings are there; defaults must not replace them
        }
        crate::store::save(&Self::path(data_dir), self);
    }
}

/// Board model plus the HDMI port: "Raspberry Pi 4 Model B HDMI 1". `/dev/cec0` is HDMI 1.
fn default_name(device: &str) -> String {
    let model = std::fs::read_to_string("/proc/device-tree/model")
        .map(|s| s.trim_end_matches('\0').trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .unwrap_or_else(|| "CEC gateway".into());
    let port = device.trim_start_matches(|c: char| !c.is_ascii_digit()).parse::<u32>().map(|n| n + 1).unwrap_or(1);
    format!("{} HDMI {port}", shorten_model(&model))
}

/// "Raspberry Pi 4 Model B Rev 1.4" -> "Raspberry Pi 4 Model B".
fn shorten_model(model: &str) -> &str {
    model.split(" Rev ").next().unwrap_or(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names() {
        assert_eq!(shorten_model("Raspberry Pi 4 Model B Rev 1.4"), "Raspberry Pi 4 Model B");
        assert_eq!(shorten_model("Radxa ROCK 5B"), "Radxa ROCK 5B");
    }

    #[test]
    fn sanitize_fills_name_and_limits() {
        let mut c = Config::default();
        c.cec.device_type = "tv".into();
        c.cec.osd_name = "a very long name for a tv".into();
        c.sanitize();
        assert!(c.name.ends_with("HDMI 1"));
        assert_eq!(c.cec.device_type, "playback");
        assert_eq!(c.cec.osd_name.len(), 14);
    }
}

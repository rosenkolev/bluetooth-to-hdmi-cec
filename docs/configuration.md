# Configuration

Settings live in `config.json` in the data folder (`/data`). The web UI shows them; most
changes need a restart, and the UI says when.

At start the app finds every HDMI-CEC adapter (`/dev/cecN`, or `/host/dev/cecN` when the
host's `/dev` is mounted there) and runs one gateway per HDMI port, each with its own name,
id, devices and Home Assistant entities. Without any adapter it stops with a message.

- `/data/config.json`: HDMI 1 (`cec0`), and the board settings (`http`, `mqtt`,
  `bluetooth`, `hid`) used by every port.
- `/data/cec1/config.json`, ...: HDMI 2 and up: `name`, `cec`, `ha`, `quirks`.

The web UI is one page for all ports; the API of HDMI N is under `/cec{N-1}/api/...`.
Pairing and phone keys go to the first port that is on.

## Environment

Environment values win over `config.json` and are never written to it.

| Variable | Meaning |
| --- | --- |
| `GATEWAY_NAME` | Name on the first start; HDMI 2 and up add " HDMI N". Default: board model and HDMI port, for example "Raspberry Pi 4 Model B HDMI 1". |
| `GATEWAY_ID` | Fixed id of HDMI 1 (at least 8 characters). Keeps the Home Assistant entities after a reinstall with an empty data folder. |
| `ADVERTISE_IP` | LAN address of the host, for the link other apps show. Default: the address the web UI was last opened with (on a Docker bridge network the container's own address is not reachable). |
| `HTTP_PORT` | Web UI and API port, default 8781. Only set here (the health check uses it); as a Home Assistant app it is always 8781. |
| `INPUT_GID` | The host's `input` group id, so phone keys work for phones that connect after start. |
| `MQTT_HOST`, `MQTT_PORT`, `MQTT_USERNAME`, `MQTT_PASSWORD` | Broker. As a Home Assistant app the broker comes from the Supervisor. Empty values count as unset. A broker on the same host is `host.docker.internal` (Docker bridge network). |
| `BT_ADAPTER` | Bluetooth adapter for pairing, default `hci0`. |
| `PUID`, `PGID` | User the app runs as after start, default 1000. `RUN_AS_ROOT=1` keeps root. |
| `RUST_LOG` | `info`, `debug` (shows every CEC frame). |

## config.json

| Key | Default | Meaning |
| --- | --- | --- |
| `name` | board model and port | Gateway name |
| `http.token` | empty | Bearer token for the API (the web UI asks for it once). Home Assistant ingress and `GET /api/info` never need it. |
| `http.allowed_hosts` | `[]` | Host names the web UI may be opened with, besides IP addresses, `localhost` and `*.local` |
| `cec.enabled` | `true` | Use this HDMI port. A port that is off is still shown in the web UI (HDMI ports), where it can be turned on again. |
| `cec.device_type` | `playback` | How the board shows up on the bus: `playback`, `recorder` or `tuner` |
| `cec.physical_address` | empty | Address to use while the TV is off, for example `2.0.0.0`. Empty: the last address read from the TV. |
| `cec.osd_name` | the name | Name in the TV's input list, at most 14 characters |
| `cec.audio_system` | `false` | Virtual audio system: TV volume keys go to consumers (the speaker). The TV mutes its own speakers while this is on. |
| `cec.monitor_all` | `false` | Also see messages between other devices. Needs `NET_ADMIN` and driver support. |
| `cec.allow_raw` | `false` | Allow raw CEC frames on `/api/raw` |
| `cec.power_poll_secs` | 30 | How often power is asked for |
| `cec.power_poll` | `["tv", "audio"]` | Devices whose power is asked for |
| `cec.settle_secs` | 10 | After a session's command, changes on that device count as its side effects |
| `cec.orphan_timeout_secs` | 600 | A session whose owner went offline is restored after this long |
| `hid.enabled` | `true` | Phone keys from Bluetooth keyboards |
| `hid.target` | `tv` | Device that gets the keys: a device id, or `source` for the current source |
| `hid.devices` | `[]` | More input devices by Bluetooth address |
| `hid.keymap` | `{}` | evdev key name to CEC key name, for example `{"KEY_F1": "red"}` |
| `bluetooth.agent` | `auto` | Pairing agent: `auto` (steps back when bluetooth-to-speaker runs on this host), `default`, `passive`, `off` |
| `bluetooth.pairing_window_secs` | 120 | How long the board is visible after "Pair a phone" |
| `mqtt.tls`, `mqtt.ca_file` | off | TLS to the broker, with the CA certificates in PEM |
| `mqtt.discovery_prefix` | `homeassistant` | Home Assistant discovery prefix |
| `ha.key_buttons` | arrows, OK, back, home | Remote keys offered as Home Assistant buttons |
| `quirks` | `{}` | Overrides per vendor id, for example `{"0000F0": {"min_gap_ms": 400}}` |

### Quirk fields

| Field | Meaning |
| --- | --- |
| `min_gap_ms` | Minimum time between two frames to the device |
| `power_settle_ms` | Wait after "power on" before other commands |
| `power_debounce` | Matching power reports needed before a change counts |
| `standby_extra_key` | Standby also sends the "Power Off Function" key |
| `rewake_guard_secs` | Send standby once more if the device wakes up within this time |
| `resend_system_audio_after_tv_on` | Ask the receiver for system audio again after the TV turns on |

Built in: Samsung (`0000F0`) slower sending, debounced power, system audio again after TV on;
LG (`00E091`) extra power-off key and a re-wake guard.

## Data folder

| File | Content |
| --- | --- |
| `config.json` | Settings |
| `uid` | Gateway id |
| `devices.json` | Device ids, names, confirmed capabilities, learned inputs, last physical address |
| `sessions.json` | Open sessions and the values they will restore |

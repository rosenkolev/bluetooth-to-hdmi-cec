# Configuration

At start the app finds every HDMI-CEC adapter (`/dev/cecN`, or `/host/dev/cecN` when the
host's `/dev` is mounted there) and runs one gateway per HDMI port, each with its own name,
id, devices and Home Assistant entities. It waits up to a minute for the CEC driver; without
any adapter it then stops with a message.

Settings are JSON files in the data folder (`/data`). The web UI changes the common ones:
**Settings** (gateway name, Bluetooth name, how the board shows up on the TV) with its Save
button; **Phone keys control**; and for each HDMI port the **enabled** switch, **Report
HDMI-CEC actions over MQTT** and **Act as the sound system**, saved at once. Changes apply
without a restart: disabling a port closes its adapter, and a new name or device type
reopens it. Deployment settings (MQTT broker, web UI password, ports) come from the
environment. For the rest (polled devices, Home Assistant key buttons, `quirks`,
`hid.keymap`, timing), edit the file and restart the app. The JSON API serves the web UI only: it refuses scripts,
Home Assistant and other web sites (see [design 3.8](design.md#38-security)). Home
Assistant and other apps use MQTT.

- `/data/config.json`: the board settings (`name`, `http`, `mqtt`, `bluetooth`, `hid`), for
  every port.
- `/data/<port>/config.json`: one HDMI port (`cec`, `ha`, `quirks`). `<port>` is
  the hardware port from sysfs, for example `fde80000.hdmi`, so a port keeps its id and
  Home Assistant entities when the kernel numbers the adapters differently.

The web UI is one page for all ports. Pairing and phone keys go to the first port that was
enabled at start; the web UI names it.

## Environment

Environment values win over `config.json` and are never written to it.

| Variable | Meaning |
| --- | --- |
| `CEC_NAME` | Gateway name on the first start: in Home Assistant, other apps and (first 14 characters) the TV's input list; HDMI 2 and up add " HDMI N". Default: the board model, for example "Raspberry Pi 4 Model B". |
| `WEB_PASSWORD` | Password for the web UI. Empty: none. As a Home Assistant app, the `web_password` option; the sidebar page never asks for it. |
| `GATEWAY_ID` | Fixed id of the first port (`cec0`, at least 8 characters). Keeps the Home Assistant entities after a reinstall with an empty data folder. |
| `ADVERTISE_IP` | LAN address of the host, for the link other apps show. Default: the address the web UI was last opened with (on a Docker bridge network the container's own address is not reachable). |
| `HTTP_PORT` | Web UI and API port, default 8781. Only set here (the health check uses it); as a Home Assistant app it is always 8781. |
| `INPUT_GID` | The host's `input` group id, so phone keys work for phones that connect after start. |
| `MQTT_ENABLED` | `false` turns MQTT off (no Home Assistant entities, no link with bluetooth-to-speaker). |
| `MQTT_HOST`, `MQTT_PORT`, `MQTT_USERNAME`, `MQTT_PASSWORD` | Broker. As a Home Assistant app the broker comes from the Supervisor. Empty values count as unset. A broker on the same host is `host.docker.internal` (Docker bridge network). |
| `BT_ADAPTER` | Bluetooth adapter for pairing, default `hci0`. |
| `BT_NAME` | Bluetooth name phones see (`bluetooth.name`). Same variable as in bluetooth-to-speaker: give both apps the same name. |
| `PUID`, `PGID` | User the app runs as after start, default 1000. `RUN_AS_ROOT=1` keeps root. |
| `RUST_LOG` | `info`, `debug` (shows every CEC frame). |

## Settings

| Key | Default | Meaning |
| --- | --- | --- |
| `name` | `CEC_NAME`, else the board model | Gateway name, for every port. The TV's input list shows its first 14 characters. |
| `http.allowed_hosts` | `[]` | Host names the web UI may be opened with, besides IP addresses, `localhost` and `*.local` |
| `cec.enabled` | `true` | Use this HDMI port. A disabled port is still shown in the web UI, where it can be enabled again. |
| `cec.device_type` | `playback` | How the board shows up on the bus: `playback`, `recorder` or `tuner`. The web UI sets it for every port. |
| `cec.physical_address` | empty | Physical address for adapters that take one from software (no EDID), for example `2.0.0.0`. Empty: the last address read from the TV, while the TV is off. |
| `cec.audio_system` | `false` | Act as the sound system: the TV mutes its own speakers and sends its volume keys to the board, as events for consumers (the speaker). Only without a receiver. |
| `cec.report_events` | `true` | Publish events (keys, power and input changes) over MQTT. Off: only the state. |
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
| `bluetooth.name` | empty | Bluetooth name phones see. Empty: left as it is (the host's name, or the one bluetooth-to-speaker sets). With both apps on one host, use the same name: phones then see one device for audio and keys. |
| `bluetooth.agent` | `auto` | Pairing agent: `auto` (steps back when bluetooth-to-speaker runs on this host), `default`, `passive`, `off` |
| `bluetooth.pairing_window_secs` | 120 | How long the board is visible after "Pair a phone" |
| `mqtt.enabled` | `true` | Use MQTT (`MQTT_ENABLED`). Without a broker the web UI shows "MQTT broker not found" and the app keeps trying. As a Home Assistant app with the default host, the broker comes from the Supervisor (Mosquitto app). |
| `mqtt.host`, `mqtt.port` | `localhost`, 1883 | Broker |
| `mqtt.username`, `mqtt.password` | empty | Broker login |
| `mqtt.discovery_prefix` | `homeassistant` | Home Assistant discovery prefix. The broker is reached without TLS, as in bluetooth-to-speaker. |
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
| `config.json` | Board settings |
| `<port>/config.json` | Port settings |
| `<port>/uid` | Gateway id of the port |
| `<port>/devices.json` | Device ids, names, confirmed capabilities, learned inputs, last physical address |
| `<port>/sessions.json` | Open sessions and the values they will restore |

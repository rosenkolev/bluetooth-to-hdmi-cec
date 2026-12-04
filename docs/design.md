# bluetooth-to-hdmi-cec: Bluetooth <-> HDMI-CEC <-> MQTT

Design document.

Status: draft for review. No code exists yet.

## 1. Goal

bluetooth-to-hdmi-cec runs on a Linux board with an HDMI port. It is a **device gateway** for HDMI-CEC:

- It finds the CEC devices on its HDMI bus (TV, AV receiver, soundbar, players).
- It tells everyone interested which devices it sees and what each one can do (its **capabilities**). Capabilities can be added at runtime, and removed only when a device clearly says it does not support them (7.3).
- It runs commands on those devices and answers with the result.
- It reports what happens on the bus (power changes, source changes, remote keys) as events.
- Its names and ids never change on their own, so Home Assistant entities and automations keep working across restarts, power cuts and devices being unplugged (section 4).

The gateway has **no rules of its own** about other services. Consumers own their intent:

| Consumer | Example |
| --- | --- |
| [bluetooth-to-speaker](https://github.com/rosenkolev/bluetooth-to-speaker) | "When a phone starts playing, turn the receiver on and select this board. When idle for 30 s, put everything back." "TV remote pause pauses me." "TV volume keys change my volume." |
| Home Assistant | "When the TV turns off, turn the lights off." "Red key on the TV remote runs the movie scene." |
| Phone (Bluetooth) | Phone keys move the TV menu. |
| Anything on the LAN | Scripts, Node-RED, other gateways |

Each service works alone. Linking needs only an MQTT broker, which every Home Assistant setup already has.

No existing tool covers "change, then restore the previous state": Home Assistant users build it by hand with helpers and automations, and the two best-known CEC-to-MQTT projects (cec-mqtt-bridge, esphome-native-hdmi-cec) are archived. That is the gap this project fills.

### 1.1 Hardware setups

All three must work, not just one:

| Setup | Speaker audio reaches the receiver through | CEC can |
| --- | --- | --- |
| A. One board, HDMI audio | The same HDMI cable that carries CEC | Turn the receiver on and select the board without touching the TV (8.5) |
| B. One board, USB DAC or analog jack | An analog or optical input on the receiver | Turn the receiver on. Selecting the input works only on some receivers (8.5). With no CEC receiver at all, the board can act as the audio system so TV volume keys reach the speaker (8.6). |
| C. Two boards | Speaker on board Y, gateway on board X | Turn on, switch to a learned HDMI source, or as in B |

## 2. Shape

```text
                      phone
        A2DP + AVRCP   |   HID keys
        +--------------+
        v              v
      host bluetoothd (BlueZ, D-Bus)
        |              |  /dev/input/eventN
        v              v
 bluetooth-to-speaker    bluetooth-to-hdmi-cec <--- /dev/cec0 ---> TV, receiver, ...
   (consumer)              (gateway)
        |  cmd             |  devices, state, event, reply
        +--- MQTT broker --+--- Home Assistant (consumer)
```

Two separate services, each in its own container, sharing the host's BlueZ over D-Bus (section 15 explains why not one app). Same stack and style as bluetooth-to-speaker: one Rust binary, tokio current-thread runtime, axum web UI with one embedded `index.html`, rumqttc, zbus, `config.json` plus environment overrides, drop to uid 1000, Alpine image, HA app, CasaOS entry in `app-store`.

One gateway serves one CEC adapter. At start the app finds every adapter and runs one gateway per HDMI port in the same process (Raspberry Pi 4 and 5 have `cec0` and `cec1`), each with its own data folder (`/data` for `cec0`, `/data/cecN` for the others) and therefore its own id. A port can be turned off (`cec.enabled`); it is still shown. No adapter at all: the app stops with a message.

## 3. Gateway protocol (MQTT)

Generic on purpose: nothing in it is specific to CEC or to the speaker. A later gateway (smart plug, IR blaster, projector over RS-232) can use the same protocol, and consumers work with it unchanged.

### 3.1 Topics

Discovery has its own root, so it never collides with other apps' topics (for example `zigbee2mqtt/bridge/info` would match a `+/+/info` pattern):

| Topic | Retained | Content |
| --- | --- | --- |
| `peerlink/<node>` | yes | `info` of every peer, gateways and consumers |

Data topics live under the app's own base, `<app>/<node>/`, for example `bluetooth-to-hdmi-cec/bt2cec_ab12cd34/`:

| Topic | Retained | QoS | Direction | Content |
| --- | --- | --- | --- | --- |
| `availability` | yes | 1 | out | `online`, last will `offline` |
| `devices` | yes | 1 | out | Catalog: devices, names, capabilities. Changes rarely. |
| `state` | yes | 1 | out | Live values: power, source, volume, online. Changes often. |
| `event` | no | 1 | out | Things that happened |
| `cmd` | no | 1 | in | Commands, from anyone |
| `reply/<from>` | no | 1 | out | Replies to the sender named `<from>` |
| `problems` | yes | 1 | out | Titles of current setup problems (HA problem sensor) |
| `key/<device>` | no | 0 | out | Remote key presses as `{"event_type":"<key>"}` for the Home Assistant event entities |
| `ha/<device>/<field>` | no | 0 | in | Plain values from Home Assistant entities (for example `on`), turned into `apply` commands from `homeassistant` |

**Discovery:** subscribe to `peerlink/+`. A retained `info` plus `availability` = `online` means the peer is there. When a peer dies, the broker publishes its last will and everyone sees `offline` at once.

**MQTT session rules** (they stop old or repeated commands from running):

- Connect with a **clean session**. Commands sent while the gateway was offline are never queued and never run late.
- **Ignore any `cmd` message that has the retain flag.** A retained command would otherwise run again on every restart.
- **Drop repeats.** Remember `(from, id)` for 60 s and skip a second delivery (QoS 1 can deliver twice), so `toggle` or `volume: "up"` never runs twice.
- No TLS to the broker, as in bluetooth-to-speaker: rumqttc 0.25's TLS stack depends on a `rustls-webpki` with open advisories. The broker is on the LAN.

### 3.2 `info`

```json
{"app":"bluetooth-to-hdmi-cec","role":"gateway","node":"bt2cec_ab12cd34",
 "base":"bluetooth-to-hdmi-cec/bt2cec_ab12cd34","name":"Raspberry Pi 4 HDMI 1","version":"0.1.0",
 "peer_api":1,"url":"http://192.168.1.20:8781"}
```

`role` is `gateway` or `consumer`. `name` is the user's name for the gateway and can change. Its default is the board model from `/proc/device-tree/model` plus the HDMI port of the adapter (`cec0` is "HDMI 1"), for example "Raspberry Pi 4 HDMI 1" or "Radxa ROCK 5B HDMI 2"; without a device tree it is the host name plus the port; `node` never changes (section 4). `peer_api` changes only on breaking protocol changes; consumers ignore gateways with an unknown version and say so in their UI.

### 3.3 `devices` (catalog)

```json
{"devices":[
  {"id":"bus","name":"HDMI bus","kind":"bus",
   "capabilities":{"source":{"options":[
      {"id":"tv","name":"TV"},
      {"id":"board","name":"This board"},
      {"id":"hdmi:1.0.0.0","name":"Apple TV"}]}}},
  {"id":"tv","name":"LG TV","kind":"tv","vendor":"LG",
   "capabilities":{
     "power":{"confidence":"confirmed"},
     "key":{"keys":["up","down","left","right","ok","back","home","play","pause","red"]},
     "remote":{"confidence":"assumed"}}},
  {"id":"audio","name":"Denon AVR","kind":"audio_system","vendor":"Denon",
   "capabilities":{
     "power":{"confidence":"confirmed"},
     "volume":{"absolute":false,"confidence":"confirmed"},
     "system_audio":{"confidence":"confirmed"},
     "audio_input":{"options":[{"id":"input:3","name":"Speaker DAC"}]}}}]}
```

Published only when something structural changes: a device is first seen, renamed, or a capability is added or removed. Never on a power or volume change.

| Field | Meaning |
| --- | --- |
| `id` | Stable device id (section 4). Never changes and is never reused. |
| `name` | User's name for the device, else its OSD name |
| `kind` | `bus`, `tv`, `audio_system`, `playback`, `recorder`, `tuner` |
| `vendor` | From Give Device Vendor ID; picks the quirks (section 10) |
| `confidence` | `confirmed`: the device answered a probe. `assumed`: guessed from the device kind. |

The `bus` device is not a real device. It holds what belongs to the whole HDMI bus: there is one Active Source for all devices, so `source` exists once, not on every device.

Capabilities. The capability name is also the field name used in commands (3.6):

| Capability | On | Command values | Restorable in a session |
| --- | --- | --- | --- |
| `power` | real devices | `"on"`, `"standby"`, `"toggle"` | yes |
| `source` | `bus` | an option id: `tv` (the TV's own tuner or apps), `board`, or `hdmi:<physical address>` | yes |
| `audio_input` | audio system | a learned option id (8.5) | yes |
| `system_audio` | audio system | `"on"`, `"off"` | yes |
| `volume` | audio system, TV, virtual audio system (8.6) | a level 0-100 (`absolute: true` only), `"up"`, `"down"`, `"mute"`, `"unmute"` | yes (level and mute) |
| `key` | TV, players | a key name, or `{"key":"up","hold_ms":800}` | no |
| `remote` | TV | none: remote keys from this device arrive as `key` events | |
| `text` | none from CEC | a string. Reserved for gateways that can type text (8.4). | no |

### 3.4 `state`

```json
{"online":true,"bus":{"physical_address":"2.0.0.0","source":"hdmi:1.0.0.0"},
 "devices":{
   "tv":{"online":true,"power":"standby"},
   "audio":{"online":true,"power":"on","volume":35,"muted":false,"system_audio":"on","audio_input":null}}}
```

All values use the same words as commands: `power` is `"on"`, `"standby"` or `"transition"`; `system_audio` is `"on"` or `"off"`. A device that stops answering gets `online: false` but stays in the catalog.

### 3.5 `event`

```json
{"device":"audio","type":"power","value":"on","origin":"cec"}
{"device":"tv","type":"key","key":"pause","origin":"cec"}
{"device":"bus","type":"source","value":"hdmi:1.0.0.0","origin":"bt2speaker_9a0c"}
{"device":"audio","type":"session","value":"taken_over","session":"speaker-main","owner":"bt2speaker_9a0c","field":"audio_input"}
{"device":"playback_5c2e","type":"device_added"}
```

`origin` says who caused the change: `cec` (the bus, a remote, or a device on its own), or the `from` of the command that caused it. A change counts as caused by a command if it matches the value that command set and arrives within the settle window (3.7). A consumer ignores events it caused itself, so there are no loops.

`key` events are sent for presses only, not for the repeats while a key is held, so automations are not flooded.

### 3.6 Commands

Every message on `cmd` has the same envelope:

| Field | Required | Meaning |
| --- | --- | --- |
| `id` | yes | Chosen by the sender, copied into the reply, used to drop repeats |
| `from` | yes | The sender's node, `[a-z0-9_-]{1,64}`. Replies go to `reply/<from>`; becomes `origin` in events. |
| `action` | yes | `apply`, `session.start`, `session.end`, `learn_input`, `rescan` |
| `targets` | for `apply`, `session.start`, `learn_input` | List of targets |
| `session` | for `session.start`, `session.end`; optional on `apply` | Session name, chosen by the sender (3.7) |
| `reply` | no | `false` for fire-and-forget. Default `true`. |
| `timeout_ms` | no | Default 5000, per target |
| `stop_on_error` | no | Default `true`: skip the remaining targets after the first failure |

A **target** is one device plus the fields to apply:

```json
{"device":"audio","power":"on","system_audio":"on"}
{"device":"bus","source":"board"}
{"device":"tv","key":"pause"}
{"device":"audio","volume":"up"}
```

Order:

- Targets run in the order given.
- Fields inside a target run in a fixed order: `power`, `source`, `audio_input`, `system_audio`, `volume`, `key`, `text`.
- **After `power: "on"`, later fields for the same device (and `source` on `bus`) wait** until the device reports `on`, or until its `power_settle_ms` passes (default 4000, per vendor in section 10). Devices ignore most commands while they start.
- Commands to one device run one at a time, in arrival order. Different devices run in parallel.

**Without a session** (`apply`): "receiver on", and that is it. Nothing is saved and nothing is restored.

```json
{"id":"7f2","from":"bt2speaker_9a0c","action":"apply",
 "targets":[{"device":"audio","power":"on"}]}
```

**With a session**, the same message with a different `action`:

```json
{"id":"a1","from":"bt2speaker_9a0c","action":"session.start","session":"speaker-main",
 "targets":[{"device":"audio","power":"on","system_audio":"on"},{"device":"bus","source":"board"}]}
{"id":"a2","from":"bt2speaker_9a0c","action":"session.end","session":"speaker-main","restore":true,"delay_secs":30}
```

Other actions:

```json
{"id":"a3","from":"homeassistant","action":"learn_input","targets":[{"device":"audio","name":"Speaker DAC"}]}
{"id":"a4","from":"homeassistant","action":"rescan"}
```

**Reply** on `reply/<from>`, one shape for all actions, one result per field:

```json
{"id":"a1","ok":false,"session":"speaker-main","results":[
  {"device":"audio","field":"power","ok":true,"value":"on","confirmed":true},
  {"device":"audio","field":"system_audio","ok":true,"value":"on","confirmed":true},
  {"device":"bus","field":"source","ok":false,"error":"no_response","message":"No device took the source"}]}
```

- Top-level `ok` is `true` only if every result is `ok`.
- `ok: true` on a result means the device acknowledged the message on the bus. `confirmed: true` means the gateway also read back the new value. Some TVs take 10 s to report `on`, so `ok: true` with `confirmed: false` is normal; `state` follows when the value arrives.
- Fields that are safe to repeat (`power` on or standby, `source`, `audio_input`, `system_audio`, a volume level) are sent again up to 2 times when the bus does not acknowledge them. `power`, `source` and `system_audio` are also sent once more when the device has not reported the new value after 2 s. `toggle`, `up`, `down` and keys are never repeated.
- Errors: `unknown_device`, `offline`, `unsupported`, `invalid`, `nack` (no acknowledgement on the bus), `no_response`, `feature_abort` (with the CEC reason), `busy`, `unknown_session`, `skipped` (after an earlier failure with `stop_on_error`).
- The word `apply` is used instead of `command` because every message on `cmd` is already a command.

### 3.7 Sessions (change, then restore)

A session is for "change things now, put them back later". The gateway does the hard part, because it needs CEC knowledge: what the state was, what it changed, and whether someone else changed it since.

The sender picks the session name. Sessions are kept per `(from, session)`, so two consumers can both use `main` without clashing, and a consumer that restarts does not need to remember an id.

- `session.start` saves the current value of every restorable field it is about to change, then applies the targets like `apply`. Starting a session that is already open adds the new targets to it; fields it already holds keep their first saved value.
- `apply` with a `session` name does the same as `session.start` on an open session. With an unknown name it fails with `unknown_session`.
- `session.end` with `restore: true` restores; with `restore: false` it just forgets. `delay_secs` waits before restoring. A `session.start` with the same name during the wait cancels the restore, so a pause between songs changes nothing.
- If some targets of `session.start` fail, the session stays open with the fields that were applied, and the reply has `ok: false`. The consumer ends it as usual.

Rules:

1. **Save only what is touched.** `key` and `text` run but are never restored. For `volume: "up"` the saved value is the level before the change.
2. **Settle window.** For 10 s after the session's last command to a device (`settle_secs`), changes on that device that are a known side effect of the command are treated as caused by the session. Example: turning the TV on makes it announce its last input. Only a value that differs from what the session set, arriving after the window, can count as someone else's change.
3. **Takeover.** If someone else changes a field the session set (the remote, HA, another consumer, an `apply` without the session name), that field is taken over: it is not restored, and the gateway sends a `taken_over` event. If someone else puts the device into standby, the whole device is taken over.
4. **Check before restoring.** At the end, the gateway first reads the current value of each field again (Give Device Power Status, Request Active Source, Give System Audio Mode Status, Give Audio Status). It restores a field only if it still has the value the session set. This catches changes that sent nothing on CEC, such as a receiver switched to its tuner, and changes made while the gateway was restarting.
5. **Restore in reverse order:** `volume`, `system_audio`, `audio_input`, `source`, then `power` standby for devices that were in standby before.
6. **Never wake the TV.** `source` is restored only if the TV was known to be on when the value was saved (not when it was in standby or did not answer), or if the TV is put into standby by the same restore. Active Source and Set Stream Path wake many TVs.
7. **Sharing a field.** If two sessions touch the same field, the first saved value is used, and the field is restored only when the last of those sessions ends. The earlier `session.end` reply says `"skipped":"shared"` for that field.
8. **Owner gone.** If the owner's `availability` goes `offline`, the session stays open. If the owner is not back within `orphan_timeout_secs` (default 600), the gateway ends the session with restore.
9. **Gateway restart.** Open sessions and saved values are written to `/data` and survive a restart. Rule 4 makes a restore after a restart safe.

`apply` and sessions mix freely. A consumer can use a session for the receiver and `apply` for everything else.

### 3.8 Security

- MQTT has no sender identity, so `from` is not verified. Anyone who can publish to the broker can send commands, the same as for any MQTT device in Home Assistant. The broker's login and access lists are the real protection; the HA Mosquitto app requires a login.
- Replies always go to `reply/<from>` under the gateway's own base, so a command cannot make the gateway publish anywhere else (for example into `homeassistant/` to create fake entities).
- The HTTP API (section 12) serves the web UI only, like the speaker; Home Assistant and other apps use MQTT. Every API call, reads included, needs the `X-Web-UI: 1` header (a browser sends a custom header to another site only after a CORS preflight, which the gateway never answers) and must come from the same origin: `Sec-Fetch-Site: same-origin`, or, in browsers without that header, an `Origin` equal to the Host. The event stream cannot carry headers: it is refused when `Sec-Fetch-Site` names another site (browsers send that header only to HTTPS and localhost; another site cannot read the stream anyway, without CORS). The API has no login by default. `WEB_PASSWORD` turns on a bearer token (`Authorization: Bearer`, or `?token=` for the event stream) for every call except through HA ingress. Ingress is recognized by the address of the ingress proxy (172.30.32.2), never by a header. Requests whose Host is not an IP address, `localhost`, `*.local` or listed in `http.allowed_hosts` are refused (DNS rebinding). The health check loads the page (`/`), not the API.
- Mounting `/dev/input` (section 13) lets the container read every input device on the host, including a keyboard. The code only opens paired phones, but the permission is wider. Leave HID off (`hid.enabled: false`) when no phone keys are needed.
- `cec.allow_raw` (off by default) allows sending raw CEC frames over HTTP for debugging.

## 4. Identity: stable names and ids

Home Assistant automations refer to entity ids. They must keep working when the board loses power, the gateway restarts, the TV is unplugged, or a device moves to another HDMI port.

| Level | Id | Where it comes from | Changes when |
| --- | --- | --- | --- |
| Gateway | `node` = `bt2cec_<first 8 chars of uid>` | `uid` created once and stored in `/data/uid`. `GATEWAY_ID` overrides it, so a reinstall with an empty `/data` can keep the old id. | Never, unless `/data` is lost and no override is set |
| Device | `tv`, `audio` for the fixed CEC roles (logical address 0 and 5); `<kind>_<4-hex fingerprint>` for others | Fingerprint of vendor id + OSD name + kind. Physical address is only a tie-breaker. Stored in `/data/devices.json` the first time a device is seen. | Never. A device that comes back with the same fingerprint gets its old id, even on another port or logical address. |
| HA entity | `unique_id` = `<node>_<device id>_<capability>` | Fixed. HA creates the `entity_id` from it once and keeps it. | Never. Renaming a device in the gateway UI changes the friendly name only. |

- Devices are **never removed automatically**. A device that is unplugged, or a TV that cuts power, shows as `online: false` and its HA entities show "unavailable" (HA availability is read from `state`). When it answers again, the same entities come back to life.
- Capabilities are not removed when a device does not answer (7.3), so entities do not disappear while a receiver is in standby.
- The gateway UI has **Forget device** to remove a device for good. It clears the HA discovery entries, and the id is never given to another device.
- The `bus` device and the `source` select belong to the gateway itself and always exist.

## 5. Gateway internals

### 5.1 Event model

Everything goes through one internal type, so each input reaches each output the same way.

```rust
enum Event {
    Power { device: DevId, value: Power, origin: Origin },
    Source { value: SourceId, origin: Origin },
    SystemAudio { device: DevId, value: OnOff, origin: Origin },
    Volume { device: DevId, level: Option<u8>, muted: bool, origin: Origin },
    Key { device: DevId, key: Key, pressed: bool, origin: Origin },
    DeviceAdded(DevId), DeviceChanged(DevId), Online { device: DevId, online: bool },
    Session { owner: String, name: String, event: SessionEvent },
}
```

- **Inputs:** the CEC bus, phone HID, MQTT `cmd`, HTTP.
- **Outputs:** MQTT `devices`, `state` and `event`, HA discovery, `/api/events` (SSE for the web UI), CEC messages.

### 5.2 Concurrency

The runtime is single-threaded, so nothing may block it, and nothing may wait in a circle.

- `/dev/cecN` and `/dev/input/event*` are opened non-blocking and read with `tokio::io::unix::AsyncFd`. Transmit uses the non-blocking CEC mode: the result arrives later as a received message with the transmit status.
- The CEC reader **never waits** on anyone. It publishes to a `tokio::sync::broadcast` channel (a slow reader loses old events and logs it) and completes one-shot waiters. A waiter is keyed by `(logical address, expected opcode)`, for example "Report Power Status from address 5".
- Each device has its own command queue (one task per device). Commands for one device run in order; different devices run in parallel. Confirmations of several fields are awaited in parallel, so `session.start` with three devices takes about as long as the slowest device, not the sum.
- The transmit path keeps a minimum gap between frames to the same device (`min_gap_ms`, default 150, per vendor in section 10). Some TVs drop frames that come too fast.
- Shared state sits behind short `std::sync::Mutex` locks that are never held across an `.await`.

### 5.3 Modules

| Module | Role |
| --- | --- |
| `main.rs` | Entry, drop root, load config, spawn tasks |
| `app.rs` | Event broadcast, command channel, snapshot |
| `config.rs` | `config.json` + env overrides, atomic save |
| `cec/sys.rs` | Kernel CEC API through `AsyncFd`: `CEC_ADAP_G_CAPS`, `G/S_LOG_ADDRS`, `G/S_PHYS_ADDR`, `S_MODE`, `TRANSMIT`, `RECEIVE`, `DQEVENT` |
| `cec/msg.rs` | Opcodes, encode and decode, physical address type |
| `cec/bus.rs` | Polling, mandatory answers, own Active Source state, CEC messages to `Event`s |
| `cec/quirks.rs` | Vendor quirks table (section 10) |
| `catalog.rs` | Devices, capabilities, probing, confidence, stable ids (section 4) |
| `command.rs` | Envelope parsing, repeat filter, per-device queues, confirmation, replies |
| `session.rs` | Sessions: save, apply, settle window, takeover, check and restore, persistence |
| `audio_system.rs` | Virtual audio system (8.6) |
| `hid.rs` | Phone keys through the `evdev` crate |
| `bluez.rs` | Device names, agent, pairing window |
| `mqtt.rs` | MQTT client, protocol topics, HA discovery from the catalog |
| `web.rs` | UI and JSON API |
| `privilege.rs`, `net.rs`, `store.rs` | Privilege drop, local IP, atomic JSON files. Setup problems are reported by the module that finds them (CEC, MQTT, phone keys). |

Crates: the speaker's set (tokio, axum, rumqttc, zbus, serde, libc, log), plus `evdev` with its tokio feature. It handles grab, device uniq (MAC) and key names, so the keymap needs no name table of its own. Before writing the CEC ioctls by hand, check the `cec-linux` crate on crates.io; if it fits, it replaces most of `cec/sys.rs`. `python-cec-control/cec_control/cec_lib.cpp` is the working reference for the ioctl sequence either way.

## 6. CEC hardware

All through the Linux kernel CEC framework (`/dev/cecN`), so one code path covers:

- Raspberry Pi 4 and 5 (`vc4` driver, `cec0` and `cec1`), Pi 3 with the KMS driver.
- Rockchip (`dw-hdmi-cec`) and Amlogic (`meson-ao-cec`) boards.
- PCs with a Pulse-Eight USB adapter (kernel `pulse8-cec` driver via `inputattach`).

No libcec. The most common user complaints about CEC on a Pi come from libcec builds and the old firmware API breaking after updates; the kernel API avoids both.

**Physical address when the TV is off.** The physical address comes from the TV's EDID. When the TV is off or the HDMI hot-plug signal drops, the address becomes `f.f.f.f`. Adapters with `CEC_CAP_NEEDS_HPD` then cannot send at all, so "TV on" would fail. The gateway:

- remembers the last valid address in `/data`;
- on adapters with `CEC_CAP_PHYS_ADDR`, sets it again itself with `CEC_ADAP_S_PHYS_ADDR`;
- on a Pi, a setup problem reports a lost address and suggests forcing hot-plug (`video=HDMI-A-1:D` on the kernel command line, or `hdmi_force_hotplug=1` on older firmware);
- claims its logical address again on every `CEC_EVENT_STATE_CHANGE`.

## 7. CEC behavior

### 7.1 The gateway's own role on the bus

Configurable, because users ask for it: `cec.device_type` (`playback` default, `recorder`, `tuner`), `cec.physical_address` (from EDID by default, file only). The name in the TV's input list is the gateway name (first 14 characters). The kernel picks a free logical address for the device type.

The gateway opens the adapter as initiator and follower, so the kernel answers the core messages. It answers the rest the way a playback device must, or TVs show errors or refuse to list it:

| Received | Answer |
| --- | --- |
| Give OSD Name | Set OSD Name |
| Give Device Power Status | Report Power Status: on |
| Give Device Vendor ID | Feature Abort |
| Request Active Source | Active Source, **only if the board is the active source** |
| Set Stream Path to the board's address | Become active source, send Active Source |
| Active Source from another device, Standby | Not the active source any more |
| Give Deck Status | Deck Status: stop |
| Menu Request | Menu Status: deactivated |
| Any other directed message | Feature Abort |

**Silent start.** On start and on reconnect the gateway sends only polls and Give messages. It never sends Active Source, Image View On or Set Stream Path on its own, so a board reboot never switches or wakes the TV (a common complaint about Raspberry Pi media boxes).

### 7.2 Building the catalog

| Step | CEC | Gives |
| --- | --- | --- |
| Find devices | Poll logical addresses 0-14; Report Physical Address (0x84) as devices announce themselves | Device list, kind from the logical address |
| Names | Give OSD Name (0x46), Give Device Vendor ID (0x8C) | Name, vendor, fingerprint (section 4) |
| Baseline | From `kind`: TV gets `power`, `key`, `remote`; audio system gets `power`, `volume`, `system_audio` | `assumed` |
| Probe | Give Device Power Status (0x8F), Give Audio Status (0x71), Give System Audio Mode Status (0x7D), Give Features (0xA5, CEC 2.0) | `confirmed`; `volume.absolute` if Give Features lists Set Audio Volume Level |
| Sources | Physical addresses of all devices, `tv`, `board` | `bus.source.options` |
| Keep fresh | Power polled every 30 s (`power_poll_secs`) for the devices in `power_poll` (default: `tv`, `audio`), with backoff while a device does not answer; full rescan every 10 minutes and on hot-plug | `state` |

### 7.3 Capability rules

- A capability becomes `confirmed` when the device answers a probe for it. Confirmed capabilities are saved in `/data`.
- A capability is removed **only** after a Feature Abort with reason "unrecognized opcode". Feature Abort with "not in correct mode" or "refused", a timeout, or a device in standby never remove anything. Receivers in standby often do not answer Give Audio Status; removing `volume` then would make HA entities disappear and break automations.
- `volume.absolute` changes from `false` to `true` once Set Audio Volume Level is confirmed, never back on a timeout.

### 7.4 From CEC to events and state

Only messages that really mean a power change change `power`. Broadcasts such as Report Physical Address or Device Vendor ID never do (cec-mqtt-bridge had this bug: they set the TV "on").

| CEC message | Event and state |
| --- | --- |
| Report Power Status (0x90) | `power` |
| Standby (0x36), broadcast or directed | `power: standby` for the sender, or for everyone on broadcast |
| Image View On (0x04), Text View On (0x0D) seen from another device | `power: on` for the TV, `transition` until confirmed by poll |
| Active Source (0x82), Routing Change (0x80), Set Stream Path (0x86) | `source` |
| Set System Audio Mode (0x72), System Audio Mode Status (0x7E) | `system_audio` |
| Report Audio Status (0x7A) | `volume` |
| User Control Pressed / Released (0x44 / 0x45), Deck Control (0x42), Play (0x41) | `key` |

### 7.5 From commands to CEC

| Field | Messages |
| --- | --- |
| `power: "on"` | Image View On to the TV; User Control "Power On Function" (0x6D) to others |
| `power: "standby"` | Standby (0x36) to the device |
| `source: "board"` | Active Source with the board's address. Only when the TV is wanted on too; for audio only see 8.5. |
| `source: "hdmi:x.x.x.x"` | Set Stream Path to that address |
| `source: "tv"` | Set Stream Path to `0.0.0.0` (TV's own tuner or apps; with a receiver this is the TV audio over ARC) |
| `audio_input` | User Control "Select Audio Input Function" (0x6A) with the learned input number |
| `system_audio` | System Audio Mode Request (0x70) to the audio system, with the board's address for `on` |
| `volume` level | Set Audio Volume Level (0x73) when `absolute`; else up/down steps, at most 4 per second, checked with Give Audio Status. A new level cancels the steps still running toward an old one. |
| `volume` up, down, mute | User Control Volume Up / Down / Mute |
| `key` | User Control Pressed, repeated every 400 ms while `hold_ms` lasts, then Released |

## 8. Use cases in detail

### 8.1 Remote keys from the TV

The TV forwards its remote's keys only to the device that is the Active Source, or to a device picked in the TV's CEC menu. So `remote` is `confirmed` only when keys have really arrived. In setup A the board is the Active Source while it plays, and keys arrive. In setups B and C they go to another device. Two fallbacks:

1. **Monitor mode.** If the adapter reports `CEC_CAP_MONITOR_ALL`, `cec.monitor_all` opens it with `CEC_MODE_MONITOR_ALL` to also see keys sent to other devices. Needs `CAP_NET_ADMIN`; off by default. A setup problem says when the driver does not support it.
2. **Receiver remote.** A receiver's own remote normally does not touch the CEC bus at all. Only an HA automation on the receiver's own integration can catch those keys.

### 8.2 Power state for automations

The most requested feature: a TV power state that stays right when someone uses the normal remote. Standby broadcasts give it at once on most TVs; the 30 s poll catches TVs that say nothing (LG, section 10). An HA automation on the `power` switch therefore fires within 30 s at worst.

### 8.3 Phone keys (HID)

The phone acts as a Bluetooth keyboard or remote through Android's HID device API (several free "Bluetooth keyboard and mouse" apps use it). The board cannot turn a phone into a keyboard by itself; the app on the phone does that. The host BlueZ input plugin turns the phone into `/dev/input/eventN`.

- New `event*` nodes are found with the `evdev` crate's hot-plug stream. Only devices whose uniq (Bluetooth MAC) belongs to a paired phone, or is listed in `hid.devices`, are opened. Mouse movement is ignored.
- The device is grabbed so key presses do not also reach the host console.
- Keys become `apply` targets with a `key` field on the device in `hid.target` (`tv` by default, or the current source). Volume and mute go to the device with `volume`. Default key map, overrides in `hid.keymap` using the `evdev` key names.
- Host needs the BlueZ input plugin enabled (`UserspaceHID=true` for BLE HOGP). Only input devices of paired phones (BlueZ `Icon` "phone" or device class phone) and devices listed in `hid.devices` are opened; the host's own keyboards and the "(AVRCP)" inputs of phones streaming to a speaker are left alone. `INPUT_GID` gives the app the host's input group for phones that connect after start.

### 8.4 No text over CEC

CEC carries about 100 remote key codes (arrows, OK, digits, colors, media, power), never typed text. Letters from a phone keyboard are dropped. The `text` capability is reserved for a future gateway with another route to the device (for example network ADB to an Android TV), and consumers show text input only where a device offers it.

### 8.5 Turning the receiver on for the speaker (setups A, B, C)

The right command depends on the setup. The speaker's UI shows the choices that the catalog offers:

| Setup | Targets | Why |
| --- | --- | --- |
| A, audio only | `{"device":"audio","power":"on","system_audio":"on"}` | System Audio Mode Request carries the board's address, so the receiver turns on and selects the board **without the TV turning on** |
| A, with picture | `{"device":"tv","power":"on"}`, `{"device":"bus","source":"board"}`, `{"device":"audio","system_audio":"on"}` | TV first; System Audio after the TV is on, or Samsung TVs keep the sound on their own speakers (section 10) |
| B, learned input | `{"device":"audio","power":"on","audio_input":"input:3"}` | Works on receivers that support 0x6A |
| B, power only | `{"device":"audio","power":"on"}` | User picks the input once by hand; many receivers remember it |
| C | `{"device":"audio","power":"on"}`, `{"device":"bus","source":"hdmi:2.0.0.0"}` | Source learned once |

**Learn** (`learn_input`, over MQTT): the user selects the input on the receiver by hand. A source without HDMI-CEC needs no learning: when the TV switches to it, the TV announces its address (Routing Change) and the gateway keeps it as a source named after the input ("HDMI 3"). For `learn_input` the gateway sends Request Active Source. If a device answers, the answer becomes a named `source` option. If none answers (analog input), the UI offers to try 0x6A with input numbers 1 to 8 and keeps the one that works as an `audio_input` option. If none works, the receiver has `power` but that input cannot be selected over CEC; the consumer UI says so.

### 8.6 Virtual audio system (TV volume keys to the speaker)

Users with a receiver that has no CEC, or a speaker on an analog input (setup B), ask for the TV's volume keys to control their real audio device. The gateway can claim the Audio System role (logical address 5) when no real audio system is present:

- Config `cec.audio_system: off | on`. **Default `off`.** While it is on, the TV treats the board as its sound output and mutes its own speakers; TV sound then goes nowhere unless the user's audio device plays it. The UI says this clearly.
- The catalog gets a device `board_audio` with a `volume` capability (`absolute: true`) and `remote`.
- TV volume and mute keys sent to address 5 arrive as `key` events on `board_audio` (`volume_up`, `volume_down`, `mute`). A consumer (the speaker) reacts and changes its own volume.
- The consumer reports its volume back with `apply {"device":"board_audio","volume":42}`. The gateway answers the TV's Give Audio Status with that level, so the TV's volume bar shows it.
- The gateway answers System Audio Mode Request, Give System Audio Mode Status, and the ARC messages (Request ARC Initiation / Termination, Report ARC Initiated / Terminated). Some TVs (for example TCL) send volume keys only after this ARC handshake.

The gateway still knows nothing about the speaker: it only exposes a virtual device that anyone can drive.

## 9. Home Assistant

Home Assistant is a consumer like any other, but uses HA MQTT discovery instead of reading `devices` itself. The gateway turns its catalog into discovery messages under `homeassistant/`, one HA device per CEC device, linked to the gateway with `via_device`. `unique_id` values follow section 4. Availability of each entity comes from `state` (`online` of its device), so unplugged devices show "unavailable" instead of disappearing.

Discovery messages are published when the catalog changes, never on state changes, so HA does not reload entities.

| Capability | HA entities |
| --- | --- |
| `power` | switch |
| `source` (on `bus`) | select |
| `audio_input` | select |
| `system_audio` | switch |
| `volume` | number (if `absolute`), buttons volume up, down, mute |
| `key` | buttons for a chosen set of keys (`ha.key_buttons`) |
| `remote` | event entity `remote_key` |
| gateway | sensor source, binary_sensor problem (diagnostic), button rescan |

HA entities send `apply` commands with `from: "homeassistant"` (no session). HA scripts can still publish `session.start` to `cmd` for "do this, put it back later".

```yaml
automation:
  - alias: Lights off when the TV turns off
    triggers:
      - trigger: state
        entity_id: switch.lg_tv_power
        to: "off"
    actions:
      - action: light.turn_off
        target:
          area_id: living_room
```

The `remote_key` event entity lets spare keys (red, green, yellow, blue, digits) run scenes.

## 10. Vendor quirks

CEC support differs a lot between vendors, and this is the biggest source of user complaints. The quirks table is keyed by the 24-bit vendor id from Give Device Vendor ID, applies per device, and can be overridden in `config.json` (`quirks` by vendor id). Vendor ids below must be checked against the IEEE registry and real devices before release.

| Vendor | Vendor id | Problem reported by users | What the gateway does |
| --- | --- | --- | --- |
| Samsung (Anynet+) | `0x0000F0` | Drops frames sent too quickly, especially after firmware updates. Power status flips between on and standby. Turning the TV on over CEC sends the sound to the TV speakers instead of the receiver. | `min_gap_ms: 300`. Power state changes only after two matching reports in a row. After `power: on` for the TV, send System Audio Mode Request again once the TV is confirmed on. |
| LG (SimpLink) | `0x00E091` | Does not honour Standby reliably. With other devices on the bus it turns itself back on about 5 s after power-off. Sends no message when turned off by its remote. | `power: standby` also sends User Control "Power Off Function" (0x6C). Re-wake guard: if the TV turns on again within 10 s of a standby the gateway sent, send standby once more. Polling is the only source of truth for power. |
| Sony (BRAVIA Sync) | `0x080046` | "Standby linked to TV" only works reliably with Sony devices. | Built in for every vendor: the gateway always sends Standby to each device directly, never relies on a broadcast. |
| TCL | unknown, match by OSD name until known | Sends volume keys only after the ARC handshake. | Built in: the virtual audio system (8.6) always answers the ARC handshake. |
| Philips | `0x00903E` | Known in libcec for vendor-specific key handling. | Placeholder: collect reports before adding behavior. |
| Panasonic (VIERA Link) | `0x008045` | Known in libcec for vendor-specific commands. | Placeholder: collect reports before adding behavior. |
| Denon / Marantz | `0x0005CD` | 0x6A input selection support varies by model. | Learn (8.5) decides per receiver. |
| Yamaha | `0x00A0DE` | Same. | Same. |
| Onkyo / Pioneer | `0x0009B0` / `0x00E036` | Same. | Same. |

Quirk fields: `min_gap_ms`, `power_settle_ms`, `power_debounce` (reports needed before a power change counts), `standby_extra_key`, `rewake_guard_secs`, `resend_system_audio_after_tv_on`. The gateway UI shows which quirks are active for each device, and the debug log names the quirk whenever one changes behavior.

## 11. bluetooth-to-speaker as a consumer

### 11.1 What the user sees

The speaker finds gateways through `peerlink/+` and reads their `devices` and `state`. Its web UI gets a **Linked devices** panel, built only from the capabilities it finds:

```text
Linked devices (Raspberry Pi 4 HDMI 1: LG TV, Denon AVR)

When playback starts  from [Bluetooth and network v]
                      [x] Denon AVR: power on, sound from this board (TV stays off)
                      [ ] LG TV: power on and show this board
When idle for [30] s  (o) Put everything back as it was
                      ( ) Do nothing
                      ( ) Run these instead: [ Denon AVR: standby ]
When the phone        [ ] Denon AVR: standby
disconnects
Remote keys           [x] LG TV remote play/pause/next/previous control playback
                          (only when the TV sends keys to this board)
TV volume keys        [ ] Control my volume (needs "virtual audio system" on the gateway)
```

- "Put everything back" uses a session (3.7). The other choices use `apply` (3.6).
- Options appear with the capabilities. An `offline` device is shown greyed out, with its settings kept.
- Command failures are shown in the panel ("Denon AVR did not answer at 19:02").

### 11.2 Config

```json
"links": [{
  "gateway": "bt2cec_ab12cd34",
  "rules": [
    {"when": "playing", "source": "any", "action": "session.start", "session": "speaker-main",
     "targets": [{"device":"audio","power":"on","system_audio":"on"}]},
    {"when": "idle", "delay_secs": 30, "action": "session.end", "session": "speaker-main", "restore": true},
    {"when": "phone_disconnected", "action": "apply",
     "targets": [{"device":"audio","power":"standby"}]}
  ],
  "remote_keys": {"device": "tv", "keys": ["play","pause","next","previous"]},
  "volume_keys": "board_audio"
}]
```

A rule is a trigger plus the same command fields as on `cmd` (`action`, `session`, `restore`, `targets`). Triggers: `phone_connected`, `playing` (with `source`: `bluetooth`, `network` or `any`), `idle`, `phone_disconnected`. `delay_secs` on `idle`: for `session.end` it is sent as the command's `delay_secs`, so the gateway waits and a new `session.start` cancels the restore; for `apply` the speaker waits and skips the command if playback started again.

Because session names are chosen by the speaker, every "playing" simply sends `session.start` for `speaker-main` again. An open session is extended, a pending restore is cancelled, and the speaker stores no session ids.

### 11.3 Changes to bluetooth-to-speaker

1. **`peerlink/<node>`** retained `info` with `role: consumer`; listen on the gateway's `reply/<node>`.
2. **`playback` in the state:** `idle`, `playing`, `paused`, with `since` and `source`. Also published as an `event`. (Named `playback`, not `session`, to keep it apart from gateway sessions.)
3. **Peer table:** subscribe to `peerlink/+`, and to `devices`, `state` and `event` of linked gateways.
4. **Rules** for 11.2: triggers from the existing hook points (`playback_starting`, `playback_stopped`, `on_device_connected`), actions as `apply` or sessions.
5. **Remote keys:** `key` events from the chosen device control playback, only while playback is not `idle`, ignoring events whose `origin` is the speaker itself.
6. **Volume keys:** `key` events from `board_audio` change the speaker volume; the speaker reports its volume back with `apply` (8.6).
7. **Linked devices panel** in the web UI.
8. **Pairing agent option:** `bluetooth.agent: default | passive`. `passive` registers the agent without `RequestDefaultAgent`. Only one service may be the default agent on a host (11.4).
9. **Later, volume handoff** (phase 7): `volume_target: local | external`. In `external` mode the speaker keeps ALSA at a fixed level and turns the phone's AVRCP volume into `volume` commands for a linked device. The gateway's step limit and "new level cancels old steps" rule (7.5) keep a fast slider from flooding the bus.

### 11.4 Bluetooth sharing on one host

Both services are D-Bus clients of the host BlueZ. Pairing is host-wide: a phone paired through either service is paired for both. The speaker already accepts any service UUID from paired devices, so HID connects without changes.

Only one default pairing agent may exist, and the last service to call `RequestDefaultAgent` wins. Gateway config `bluetooth.agent`:

- `auto` (default): `passive` when a consumer with Bluetooth (the speaker) is found on the same host (same IP in its `info.url`), else `default`. If the speaker appears later, the gateway steps down; if it disappears, the gateway takes over.
- In `passive` mode the gateway's **Pair** button sends the speaker a `pair` command, so one pairing window covers both.

Pairing uses "Just Works" (no PIN), as in the speaker. The pairing window is the only gate, so it stays closed unless the user opens it.

## 12. HTTP API (gateway)

For the web UI only (3.8); it may change with any release. Commands use the same JSON as MQTT. One server for the board; each HDMI port's routes are under `/cec{N}` (`/dev/cec{N}`, HDMI N+1).

| Method | Route | Purpose |
| --- | --- | --- |
| GET | `/api/info` | The first port's announcement |
| GET | `/api/ports` | Every HDMI port found at start, on or off, and the pairing window |
| POST | `/api/ports/cec{N}/enabled` | Turn a port on or off (after a restart) |
| GET, PUT | `/api/config` | Board settings: `name`, `bluetooth`, `hid`, `cec.device_type` (for every port). MQTT and HTTP are shown but only change in the file or the environment. |
| GET | `/api/phones` | Paired phones |
| POST | `/api/phones/{address}/{action}` | `connect`, `disconnect` or `remove` a paired phone |
| POST | `/api/pair/cancel` | Close the pairing window |
| POST | `/api/pair` | Open the pairing window (or ask bluetooth-to-speaker on this host to) |
| GET | `/cec{N}/api/info`, `/cec{N}/api/devices`, `/cec{N}/api/state` | Same content as the MQTT topics |
| GET | `/cec{N}/api/events` | SSE stream of events |
| POST | `/cec{N}/api/cmd` | Any command (`apply`, sessions, `learn_input`, `rescan`); answers with the reply |
| POST | `/cec{N}/api/devices/{id}/forget`, `/cec{N}/api/devices/{id}/name` | Forget or rename a device (section 4) |
| GET, PUT | `/cec{N}/api/config` | Port settings: `cec`, `ha`, `quirks` |

Web UI and same origin only, as in the speaker; optional `WEB_PASSWORD` (3.8). Port 8781.

## 13. Packaging

- **Docker:** bridge network with port 8781 published (Docker opens it in the host firewall; nothing here needs the host network: MQTT is outbound, BlueZ is a socket), `host.docker.internal` for a broker on the host, `/run/dbus` read-only, the host's `/dev` read-only at `/host/dev` with `device_cgroup_rules: ["c *:* rw"]` (the CEC major number is dynamic, and a listed device that does not exist stops the container from starting; the rule lets the container open any host character device its user may open, so the app drops root before anything else and keeps only the groups of the CEC adapters and input devices), and `/dev/input` for HID. Same `cap_drop: ALL` and read-only root as the speaker. `CAP_NET_ADMIN` only when `cec.monitor_all` is on.
- **HA app:** `host_network`, `host_dbus`, `devices: [/dev/cec0, /dev/cec1]`, `ingress`, `services: [mqtt:want]`. The Supervisor gives apps no input devices, so no phone keys there.
- **Images:** amd64 and arm64.
- **app-store:** `Apps/bluetooth-to-hdmi-cec/` with compose and `x-casaos` metadata, entry in `apps.json`.
- **CI:** copied from the speaker (fmt, clippy, test, cargo-deny, hadolint, markdownlint, cspell, Docker multi-arch, release drafter, security-only Dependabot).

## 14. Home Assistant entities on install

Home Assistant renamed add-ons to "apps" in 2026.2. Ways for an app to make entities appear without the user writing config:

| Way | Automatic? | Notes |
| --- | --- | --- |
| **MQTT discovery (chosen)** | Yes, once the Mosquitto app and the MQTT integration are set up | `services: [mqtt:want]` gives the app the broker login through the Supervisor. The speaker already does this. |
| Supervisor discovery (`discovery:` in `config.yaml`) | Shows "New device discovered" for an integration whose config flow handles the `hassio` source | Needs an integration on the HA side. Whether a custom integration gets the flow must be tested. |
| Companion custom integration | Yes, if installed | The app could copy it into `/homeassistant/custom_components/`. Native entities without MQTT, but a second thing to maintain, and HA must restart. |
| Emulate the pyCEC TCP server (port 9526) | No | The core `hdmi_cec` integration could use it, but it is YAML-only and basic. |

MQTT discovery only for v1. When MQTT is missing, a setup problem is shown with the fix ("install the Mosquitto app and the MQTT integration").

## 15. Two services or one app with plugins

| Option | For | Against |
| --- | --- | --- |
| **Two services (chosen)** | Crash isolation: the speaker builds with `panic = "abort"`, so a CEC bug in the same process would stop the audio. Least privilege per container. Users install only what they need. Setup C needs a network link anyway. Fits the gateway model: other gateways can join later. | Two installs and UIs. One pairing agent must step back (11.4). Shared code is copied unless extracted. |
| One binary, Cargo features | One install, no agent conflict, link works without a broker | Setup C still needs the network link. One crash stops everything. The container gets the union of devices and capabilities. |
| Runtime plugins (WASM, `dlopen`) | Third-party plugins | Rust has no stable ABI for `dlopen`. A WASM runtime adds megabytes. Plugins still need device access that a sandbox would block. |

Move the shared parts (config, MQTT client with the session rules from 3.1, HA discovery helpers, peer protocol types, repeat filter and request/reply helper, web skeleton and CSRF, BlueZ agent, privilege drop, checks framework) into a shared crate, as a git dependency or one Cargo workspace. The protocol types in that crate are the contract between gateways and consumers.

## 16. Phases

| # | Repo | Work | Done when |
| --- | --- | --- | --- |
| 0 | shared | Protocol types, MQTT session rules, repeat filter, request/reply helper | Round-trip tests for every message; retained and repeated commands are ignored |
| 1 | gateway | Skeleton, CEC core (non-blocking), own bus role, stable ids, catalog, capability rules, `apply`, events, quirks table, web UI, MQTT and HA discovery | TV and receiver controllable from HA; TV off triggers an HA automation; entities survive a power cut |
| 2 | gateway | Sessions (settle window, takeover, check before restore, persistence); input learning | Test list "sessions" passes |
| 3 | gateway | Phone HID keys, pairing, agent modes | Phone arrows move the TV menu |
| 4 | speaker | `peerlink` info, `playback` state, peer table, rules, remote keys, Linked devices panel | Test list "speaker" passes in setups A, B and C |
| 5 | gateway + speaker | Virtual audio system and volume keys | TV volume keys change the speaker volume, TV shows the level |
| 6 | both | Packaging, docs, app-store, HA app | Installs from the HA app store and CasaOS |
| 7 | both | Volume handoff (AVRCP slider to receiver volume) | Phone slider moves receiver volume |

Phases 0 to 6 are v1; 7 if it holds up in testing.

**v2:** BLE GATT service, so phone apps get the catalog, events and commands over Bluetooth without the LAN (`GattManager1`, framed JSON, encrypted characteristics). It is the largest piece of code for the fewest users, and phones already get the same events through the HA companion app.

## 17. Test list

Identity:

- Power-cycle the board: same `node`, same device ids, HA entity ids unchanged, automations still fire.
- Unplug the receiver, plug it into another HDMI port: same id `audio`, entities back from "unavailable".
- A player gets a different logical address after a reboot: same id (fingerprint).
- Reinstall with an empty `/data` and `GATEWAY_ID` set: same entities as before.

Protocol:

- A `cmd` published with the retain flag is ignored, also after a gateway restart.
- The same `cmd` delivered twice runs once (`toggle` does not toggle twice).
- Commands sent while the gateway was offline do not run when it comes back.
- A reply always lands on `reply/<from>`.

Catalog:

- Receiver in standby does not answer Give Audio Status: `volume` stays, HA entity stays.
- Feature Abort "unrecognized opcode" for Give Audio Status: `volume` removed.
- Board starts with the TV off (`f.f.f.f`): devices appear once the TV comes on; on adapters that support it the saved address is used at once.
- Board reboot: TV is not switched or woken.

Commands:

- `power on` then `source`: source is sent only after power is confirmed or `power_settle_ms` passed.
- Command to an unplugged device: reply `offline` at once.
- Several targets stop at the first error with `stop_on_error`; the rest report `skipped`.
- Volume slider moved fast 20 times: one stream of steps toward the last value, at most 4 per second.

Sessions:

- Receiver off, other source: start, end. Receiver back off, old source back, TV never woke.
- Receiver on, TV source (`tv`): start, end. Receiver on, TV sound over ARC again.
- `session.start` again during the restore delay: nothing changes.
- TV turned on by the session announces its old input: no takeover (settle window).
- During the session the user switches the receiver to its tuner (no CEC message): at the end the check sees it, the input is not restored.
- During the session the user turns the receiver off: nothing restored for the receiver.
- Two owners share the receiver: restored only after both end, to the first saved value.
- Owner goes offline and does not come back: restore after `orphan_timeout_secs`.
- Gateway restarts during a session: session survives; restore checks the current state first.

Vendors (on real devices, as available):

- Samsung TV: power on, then sound goes to the receiver, not the TV speakers.
- LG TV: standby from the gateway sticks; the TV does not stay on after a re-wake.
- Sony TV and receiver: restore puts both into standby.
- TCL or similar: virtual audio system gets volume keys after the ARC handshake.

Speaker:

- Setup A audio-only: receiver on with the board's sound, TV stays off; idle 30 s: everything back.
- Setup B with a learned 0x6A input, and with power only.
- Setup C: two boards.
- TV remote pause pauses the speaker (setup A); in setup B the UI explains why keys do not arrive.
- TV volume keys with the virtual audio system change the speaker volume.
- Rule with `apply`: "phone disconnected, receiver standby" works and nothing is restored later.
- No broker: both work alone, the speaker UI says why there are no linked devices.

## 18. Open questions

1. `orphan_timeout_secs` default: 10 minutes, or shorter?
2. Should the speaker's Linked devices panel accept any `role: gateway` from day one, or only bluetooth-to-hdmi-cec until a second gateway exists?
3. Vendor ids and quirks in section 10 need checking on real hardware. Which TVs and receivers are available for testing?

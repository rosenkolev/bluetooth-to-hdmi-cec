# Changelog

## 0.4.4

- **Pair new phone** switches the Bluetooth adapter off and on first when no phone is
  connected: some controllers (Realtek) stop taking connections while they look fine.
- A phone that forgot the board connects and drops at once; after two such drops in the
  pairing window the board removes its old pairing, so the phone pairs fresh.

## 0.4.3

- Fewer Home Assistant entities: "Unmute", "Active source" and "Rescan devices" are gone
  (the source select shows the active source). Home Assistant removes them by itself.
- On a board with several ports every port is named "<name> HDMI N", HDMI 1 too.
- Devices without a CEC name are named Receiver, Player, TV, Recorder or Tuner, as on the
  web page, not "audio system". Home Assistant shows the same as the model.

## 0.4.2

- Diagnostics shows the events of every running HDMI port, also over plain HTTP on the LAN.
- Phone events: keyboard connected or disconnected, keys sent and where they went, phone
  connected or disconnected.
- Phones show whether their keyboard is paired.
- **Stop pairing** also when bluetooth-to-speaker opened the pairing window.

## 0.4.1

- The Bluetooth name is the adapter's: the web UI shows it with a **Change** button, and
  bluetooth-to-speaker shows the same one. `BT_NAME` and `bluetooth.name` are gone.

## 0.4.0

- New web page: devices per HDMI port (tabs only with more than one port), phones, settings,
  connections and diagnostics. Every change is saved at once.
- One gateway name for the board; HDMI 2 and up add " HDMI N". The TV shows its first 14
  characters (`cec.osd_name` is gone). The default is the board model, never the container id.
- Each HDMI port has an **enabled** switch, **Report HDMI-CEC actions over MQTT** (new
  `cec.report_events`) and **Act as the sound system**.
- Sources without HDMI-CEC are found when the TV switches to them; "Add an input" is gone
  (`learn_input` over MQTT stays).
- Paired phones are listed, as in bluetooth-to-speaker: connect, disconnect, remove; pairing can be stopped. Phone keys name the HDMI port they go to.
- The web UI password is `WEB_PASSWORD` (Home Assistant: the `web_password` option);
  `http.token` is gone. MQTT is set in the environment only; `MQTT_ENABLED=false` turns it off.
- No restart needed: a port starts and stops on its own (disabling closes its adapter and
  removes its Home Assistant entities); a new name or device type reopens the adapter.
  Phone keys go to the first running port.
- Notes are no longer shown as errors: "nothing connected", "no MQTT broker" and pairing
  notes appear where they belong.
- Pairing works on hosts that refuse `GetMachineId` to normal users (the id now also comes
  from BlueZ).

## 0.3.0

- MQTT is on by default. Without a broker the web UI shows "MQTT broker not found" and the
  app keeps trying; a refused login is a warning.
- Fewer settings in the web UI: the common ones first, the rest under "More settings" or in
  `config.json`. Phone keys are one choice (nothing, TV, current source).
- New page order: problems, ports, devices, inputs, phones, settings; activity (apps,
  sessions, events) is folded away.
- "Learn an input" is now "Add an input", with steps for HDMI and for analog or optical
  inputs of the receiver.
- Bluetooth name (`BT_NAME`, as in bluetooth-to-speaker). Empty: the name is left as it is.
- `GATEWAY_NAME` is now `CEC_NAME`.

## 0.2.2

- Web UI: board settings (MQTT, Bluetooth, phone keys, API token, host names) and settings
  for each HDMI port (names, device type, audio system, polling, Home Assistant key buttons).
- The JSON API serves the web UI only: every call, reads too, needs the web UI's header and
  must come from the same origin. Home Assistant and other apps use MQTT. The health check
  loads the page.

## 0.2.1

- Each HDMI port keeps its id by hardware port, not kernel number; board settings in
  `/data/config.json`, port settings in a folder per port; waits a minute for the CEC driver.
- Pairing: a speaker on the same host is found by machine id (works on a bridge network).
- CEC: a device that takes another's address is probed again; ids survive a slow vendor
  answer; flapping hot-plug no longer rescans and logs every few seconds; held keys time out;
  busy buses fall back to the unregistered address; ARC requests are refused properly.
- Home Assistant: stale entities are removed after a restart or when a port is turned off;
  board audio entities stay while the TV is off; entity ids differ per port; Unmute button.
- Security: the web UI checks the port id from the link, the advertised address is learned
  only from accepted requests, ingress is trusted only as a Home Assistant app, the API is
  closed when the settings cannot be read, and the device rule no longer allows creating device nodes.
- MQTT: wildcard peer topics are ignored; expired commands are dropped.

## 0.2.0

- Every HDMI-CEC adapter is found at start, one gateway per HDMI port; a port can be turned
  off in the web UI. Without any adapter the app stops with a message.
- Docker: bridge network with the web UI port published, so no firewall rule is needed.
  The host's `/dev` is mounted read-only, so a board with fewer ports still starts.
- Empty environment values count as unset (no MQTT warning when `MQTT_HOST` is empty).

## 0.1.0

- First release: HDMI-CEC gateway with Home Assistant entities, sessions that put the TV
  and receiver back as they were, phone keys, and the link with bluetooth-to-speaker.

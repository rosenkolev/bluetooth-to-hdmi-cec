# Troubleshooting

The web UI lists setup problems with the command that fixes them. Start with
`RUST_LOG=debug`: it logs every CEC frame.

## No HDMI-CEC adapter found, or a port is missing

- `ls /dev/cec*` on the host. Nothing there: the kernel has no CEC driver for this port.
  Raspberry Pi: use the KMS driver (`dtoverlay=vc4-kms-v3d` in `config.txt`).
- Docker: mount the host's `/dev` read-only at `/host/dev` with
  `device_cgroup_rules: ["c *:* rw"]` (as in `deploy/compose.yaml`), or pass each adapter
  (`devices: - /dev/cec0:/dev/cec0`).
- Adapters are found at start: restart the app after plugging in a USB adapter.
- Home Assistant OS: the app lists `/dev/cec0` and `/dev/cec1`.

## No devices appear

- The TV must be connected and CEC enabled in its menu (Anynet+, SimpLink, BRAVIA Sync,
  EasyLink, VIERA Link, CEC).
- The page shows "HDMI address none": the TV is off or the cable is unplugged. Turn it on
  once; the gateway remembers the address for later.

## "The board cannot send CEC" while the TV is off

Some adapters (Raspberry Pi) need the HDMI hot-plug signal. Force it:

- Raspberry Pi with KMS: add `video=HDMI-A-1:D` to `/boot/firmware/cmdline.txt`.
- Older firmware: `hdmi_force_hotplug=1` in `config.txt`.

## The TV switches or wakes up by itself

The gateway never announces itself as a source on start, and a restore never switches the
input when the TV was off. Another device (a media player, a game console) is usually the
cause: turn off its "CEC wake" or "one touch play" setting.

## Power state is late or wrong

- Many TVs send nothing when turned off with their remote. The gateway asks every
  `cec.power_poll_secs` (30 s).
- Samsung TVs report power unreliably; the gateway waits for two matching reports.

## Remote keys do not arrive

The TV sends remote keys only to the active source. Make the board the active source, pick
it in the TV's CEC device menu, or turn on `cec.monitor_all` (needs `NET_ADMIN`; not every
driver supports it).

## Phone keys do not work

- The phone must be paired (**Pair a phone**) and use an app that acts as a Bluetooth
  keyboard or remote.
- Pair from inside that app, not from the phone's Bluetooth settings: only then does the
  phone offer its keyboard. The page shows "no keyboard" next to a phone paired without it;
  forget it on both sides and pair again from the app.
- The host's BlueZ input plugin must be on: `/etc/bluetooth/input.conf`, and for BLE
  keyboards `UserspaceHID=true`.
- Docker: mount `/dev/input` and add `device_cgroup_rules: ["c 13:* rmw"]`.

## The phone sees the board but cannot connect or pair

- **The phone forgot the board, the board did not forget the phone.** The phone then
  connects and drops at once. Press **Pair new phone** and try again from the phone: after
  two such drops in the pairing window, the board removes its old pairing and the phone
  pairs fresh.
- **The Bluetooth controller stopped taking connections.** Some controllers (Realtek, for
  example on the Radxa ROCK 5B) do this after a while; the kernel log shows
  `hci0: command 0x2042 tx timeout`. **Pair new phone** switches the adapter off and on
  first (only when no phone is connected), which brings it back.
- **Home Assistant's Bluetooth integration uses the same adapter.** Its constant scanning
  is what usually stalls such controllers. Give Home Assistant its own adapter (an ESPHome
  Bluetooth proxy or a USB dongle) and disable the shared one in **Settings > Devices &
  services > Bluetooth**.

## No Home Assistant entities

MQTT is on by default. "MQTT broker not found" means no broker answers. Install the
Mosquitto app and the MQTT integration, then restart this app. Outside Home Assistant, set
the broker with `MQTT_HOST` (and `MQTT_PORT`, `MQTT_USERNAME`, `MQTT_PASSWORD`). Without Home
Assistant or bluetooth-to-speaker, set `MQTT_ENABLED=false`.

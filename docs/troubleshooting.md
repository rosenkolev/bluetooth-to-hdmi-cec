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
- The host's BlueZ input plugin must be on: `/etc/bluetooth/input.conf`, and for BLE
  keyboards `UserspaceHID=true`.
- Docker: mount `/dev/input` and add `device_cgroup_rules: ["c 13:* rmw"]`.

## No Home Assistant entities

MQTT is on by default. "MQTT broker not found" means no broker answers. Install the
Mosquitto app and the MQTT integration, then restart this app. Outside Home Assistant, set
the broker with `MQTT_HOST` (and `MQTT_PORT`, `MQTT_USERNAME`, `MQTT_PASSWORD`). Without Home
Assistant or bluetooth-to-speaker, set `MQTT_ENABLED=false`.

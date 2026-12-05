# Bluetooth to HDMI-CEC (MQTT support)

<img src="docs/images/icon.png" alt="" width="96" align="right">

Bluetooth <-> HDMI-CEC <-> MQTT. A small service for a Linux board with an HDMI port. It
controls the TV, the AV receiver and other HDMI devices over HDMI-CEC, and tells everyone
interested what happens on the HDMI bus.

- **Home Assistant:** each TV, receiver and player becomes a device with a power switch, the
  input, volume, remote buttons and a "remote key" event. Entity ids never change, also when
  a device is unplugged or the board loses power.
- **Remote keys and power as triggers:** the TV turns off, so the lights turn off. The red key
  on the TV remote runs a scene.
- **Phones:** pair a phone, use a "Bluetooth keyboard" app, and its arrows, OK and media keys
  control the TV.
- **bluetooth-to-speaker:** when a phone starts playing, the speaker turns the receiver on and
  selects the right input; when it stops, the TV and receiver go back to how they were. TV
  remote pause pauses the speaker.
- **Sessions:** any consumer can say "change this now, put it back later". The gateway saves
  what it changes, notices when someone changes it again by hand, and restores only what is
  still as it left it. It never wakes the TV while restoring.
- **Vendor quirks** for Samsung, LG and others, and a virtual audio system that sends TV
  volume keys to the speaker.
- **Light and small.** One container of about 12 MB that uses about 2 MB of memory and almost
  no CPU.

The design, the protocol and the reasons behind them are in [docs/design.md](docs/design.md).

## Install

### Home Assistant

1. **Settings > Apps > App store > Repositories**: add
   `https://github.com/rosenkolev/bluetooth-to-hdmi-cec`.
2. Install **Bluetooth to HDMI-CEC** and start it. Open **TV control** in the sidebar.
3. With the Mosquitto app and the MQTT integration installed, the devices appear in Home
   Assistant by themselves.

### Docker

```sh
mkdir bluetooth-to-hdmi-cec && cd bluetooth-to-hdmi-cec
curl -fsSLO https://raw.githubusercontent.com/rosenkolev/bluetooth-to-hdmi-cec/main/deploy/compose.yaml
docker compose up -d
```

Open `http://<board>:8781`. For Home Assistant and the link with bluetooth-to-speaker, set
`MQTT_HOST` in the compose file. `WEB_PASSWORD` protects the page.

### Docker Apps

The app is in the app store [rosenkolev/docker-apps-store](https://github.com/rosenkolev/docker-apps-store):
in Home Assistant, **Settings > Devices & services > Docker Apps > Add app store repository**,
`https://github.com/rosenkolev/docker-apps-store`, format **Docker Apps**.

## With bluetooth-to-speaker on the same host

Both apps use the host's Bluetooth adapter, so phones see one device for audio and keys.

- The Bluetooth name is the adapter's, so both apps show the same one. **Change** on either
  web page renames it (by default it is the host's name).
- Pairing goes through the speaker: **Pair a phone** here opens the speaker's pairing window.
- Both apps use the same MQTT broker and the same variables (`MQTT_HOST`, `MQTT_PORT`,
  `MQTT_USERNAME`, `MQTT_PASSWORD`, `BT_ADAPTER`, `PUID`, `PGID`). MQTT is on by default in
  both, so they find each other without extra settings.

## Hardware

Any board whose kernel has an HDMI-CEC driver (`ls /dev/cec*`):

| Board | Adapter |
| --- | --- |
| Raspberry Pi 4, 5 | `/dev/cec0` (HDMI 1), `/dev/cec1` (HDMI 2), with the KMS driver (`dtoverlay=vc4-kms-v3d`) |
| Rockchip (Radxa ROCK, Orange Pi 5) | `dw-hdmi-cec` |
| Amlogic (ODROID, Khadas) | `meson-ao-cec` |
| PC | Pulse-Eight USB adapter with the kernel `pulse8-cec` driver |

Every adapter is found at start and gets its own gateway (name, devices, Home Assistant
entities): a Raspberry Pi 5 or ROCK 5B shows HDMI 1 and HDMI 2. Turn a port off in the web
UI to leave it alone.

## Docs

- [Configuration](docs/configuration.md)
- [Home Assistant and MQTT](docs/home-assistant.md)
- [Troubleshooting](docs/troubleshooting.md)
- [Design](docs/design.md)

## License

MIT

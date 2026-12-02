# Bluetooth to HDMI-CEC

Controls the TV, the receiver and other HDMI devices over HDMI-CEC, and reports what happens
on the HDMI bus: power changes, input changes and remote control keys.

## Before you start

- The host needs an HDMI port with CEC (Raspberry Pi 4 and 5, most Rockchip and Amlogic
  boards) or a Pulse-Eight USB adapter, connected to the TV or the receiver.
- For Home Assistant entities: the Mosquitto app and the MQTT integration.

## Use

1. Start the app and open **TV control** in the sidebar. Devices appear within a minute.
2. Home Assistant gets a device for each TV, receiver and player, with power switches, the
   input, volume and remote key events.
3. With [Bluetooth to Speaker](https://github.com/rosenkolev/bluetooth-to-speaker)
   installed, its web page shows **Linked devices**: turn the receiver on when a phone
   plays, and put everything back when it stops.

## Phone keys

Pair the phone with **Pair new phone** and use a "Bluetooth keyboard and mouse" app on it.
Arrows, OK, back and the media keys reach the TV.

The Supervisor gives Home Assistant apps no access to input devices, so phone keys work
only in the Docker install for now.

More: [README](https://github.com/rosenkolev/bluetooth-to-hdmi-cec#readme).

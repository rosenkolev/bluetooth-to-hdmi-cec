# Home Assistant and MQTT

## Entities

With MQTT discovery, every CEC device becomes a Home Assistant device linked to the gateway:

| Capability | Entities |
| --- | --- |
| Power | switch |
| Source (on the gateway) | select |
| Audio input (learned, on the receiver) | select |
| System audio | switch |
| Volume | number (receivers that accept a level), buttons volume up, down, mute |
| Remote keys out | buttons for the keys in `ha.key_buttons` |
| Remote keys in | event entity `remote_key` |
| Gateway | binary_sensor "Setup problem" (diagnostic) |

Unique ids are `<node>_<device>_<capability>`, for example `bt2cec_ab12cd34_tv_power`.
They never change. A device that is unplugged shows "unavailable" and comes back with the
same entities. **Forget** in the web UI removes a device and its entities for good.

Entity ids come from names when HA first creates them: `switch.lg_tv_power`, and for the
gateway itself its name, for example `select.raspberry_pi_5_hdmi_1_source`. On a board with
more than one port, each port is a gateway named "<name> HDMI N". A device without a CEC name
is named after its kind: TV, Receiver, Player, Recorder or Tuner. Devices
seen on HDMI 2 and up start with the port, `switch.hdmi2_lg_tv_power`, so two ports that
see the same TV get different ids. A port turned off in the web UI removes its entities.

## Automations

Lights off when the TV turns off:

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

A spare remote key runs a scene:

```yaml
automation:
  - alias: Red key starts the movie scene
    triggers:
      - trigger: state
        entity_id: event.lg_tv_remote_key
    conditions:
      - condition: state
        entity_id: event.lg_tv_remote_key
        attribute: event_type
        state: red
    actions:
      - action: scene.turn_on
        target:
          entity_id: scene.movie
```

The TV forwards its remote keys only to the active source (or a device picked in its CEC
menu). Keys arrive while the board is the active source, or with `cec.monitor_all` on
adapters that support it.

## "Change, then put back" from a script

Publish a session command to `bluetooth-to-hdmi-cec/<node>/cmd`:

```yaml
action: mqtt.publish
data:
  topic: bluetooth-to-hdmi-cec/bt2cec_ab12cd34/cmd
  payload: >-
    {"id": "{{ now().timestamp() }}", "from": "homeassistant", "action": "session.start",
     "session": "movie", "targets": [{"device": "audio", "power": "on", "system_audio": "on"}]}
```

End it with `"action": "session.end", "session": "movie", "restore": true`.

## Topics

Under `bluetooth-to-hdmi-cec/<node>/`:

| Topic | Retained | Content |
| --- | --- | --- |
| `availability` | yes | `online`, last will `offline` |
| `devices` | yes | Devices and capabilities |
| `state` | yes | Power, source, volume and online state per device |
| `event` | no | Power, source, volume, key and session events |
| `cmd` | no | Commands (JSON, see the design) |
| `reply/<from>` | no | Replies |
| `problems` | yes | Titles of current setup problems |
| `key/<device>` | no | Remote keys for the HA event entities |
| `ha/<device>/<field>` | no | Plain values from Home Assistant entities |

Every peer also announces itself, retained, at `peerlink/<node>`. The full protocol is in
[design.md](design.md), section 3.

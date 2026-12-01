# Changelog

## 0.2.0

- Every HDMI-CEC adapter is found at start, one gateway per HDMI port; a port can be turned
  off in the web UI. Without any adapter the app stops with a message.
- Docker: bridge network with the web UI port published, so no firewall rule is needed.
  The host's `/dev` is mounted read-only, so a board with fewer ports still starts.
- Empty environment values count as unset (no MQTT warning when `MQTT_HOST` is empty).

## 0.1.0

- First release: HDMI-CEC gateway with Home Assistant entities, sessions that put the TV
  and receiver back as they were, phone keys, and the link with bluetooth-to-speaker.

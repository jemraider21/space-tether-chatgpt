---
name: cosmic-config-ron
description: Inspect and update versioned COSMIC desktop settings.
---
Read the relevant key under `$XDG_CONFIG_HOME/cosmic/<app-id>/v1/` (default `~/.config/cosmic`). Inspect the owning application's schema and current value. For edits, save a backup, serialize the new value with the Rust RON serializer, parse it back as the expected type and atomically replace the individual key. Verify that the application loaded the change.

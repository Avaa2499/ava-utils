# Configuration

Everything ava-utils keeps lives in one install folder, somewhere you can write to (never a system folder like `/usr/bin`):

```
ava-utils/
  ava-utils          the program file (`au` for short)
  config.toml        all settings
  flows/             one TOML file per flow
  calendar/          one folder per crate: its data and its logs/
    calendar.ics
    logs/
  downloader/
    downloads/
    logs/
  ...
```

## config.toml

- A general section, then one `[crate-name]` section per crate.
- A missing value uses the default: from the crate's `manifest.toml` for crate settings, from the list below for general settings.
- A flow file can give a crate its own values for that flow only (e.g. `folder = "~/Photos"` for file-watcher). They travel with the parcel and win over `config.toml`. Only settings the crate's manifest lists are allowed.

## General settings

| Setting | Default |
|---|---|
| Name of the command | `au` |
| Start every crate at login (except disabled ones) | off |
| Auto-eject a crate unused for a while | on |
| How long unused before auto-eject | 2 hours |
| Size limit: data up to this goes as bytes in one message | 64 KiB (at most 4 GiB) |
| Disk size: a result in memory past this is written to a file | 256 MiB (at most 4 GiB) |
| Time a running crate gets to finish its job during an upgrade | 5 minutes |

## Crate settings

Each crate lists its settings, with defaults and help text, in the `[[settings]]` entries of its own `manifest.toml`.

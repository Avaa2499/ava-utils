# Configuration

Everything ava-utils keeps lives in one install folder: the folder the program file is in. It must be somewhere you can write to, never a system folder like `/usr/bin`.

```
ava-utils/
  ava-utils          the program file (`au` for short, once that name exists)
  config.toml        all settings
  flows/             one TOML file per flow (flows are not built yet)
  calendar/          one folder per crate for data, logs and runtime files
    calendar.ics
    logs/
    run/
  downloader/
    downloads/
    logs/
  ...
```

`just install` builds the program into `~/.local/share/ava-utils/` (change it with `just install /some/folder`) and links `ava-utils` and `au` in `~/.local/bin` to it, so both names use the same install folder. `au` is skipped if another program already has that name. Running the program straight from `target/release/` instead puts your data inside `target/`, where `cargo clean` deletes it.

## config.toml

- General settings at the top, then one `[crate-name]` section per crate, then `[gui]`.
- A missing file or value uses the default: from the crate's `manifest.toml` for crate settings, from the table below for general settings.
- A flow file can give a crate its own values for that flow only (e.g. `folder = "~/Photos"` for file-watcher). They travel with the parcel and win over `config.toml`. Only settings the crate's manifest lists are allowed. (Flows are not built yet.)

Example:

```toml
# General settings
size_limit = 65536        # bytes
disk_size = 268435456     # bytes

[downloader]
folder = "downloads"
max_attempts = 5

[gui]
palette = "Tidepool"
dark = true
favourites = ["notes", "downloader"]
```

## General settings

| Setting | Key | Default | Built |
|---|---|---|---|
| Size limit: data up to this goes as bytes in one message | `size_limit` | 64 KiB (at least 1 KiB, at most 4 GiB) | yes |
| Disk size: a result in memory past this is written to a file | `disk_size` | 256 MiB (at most 4 GiB) | yes |
| Use binary messages. JSON is the fallback | | on | no |
| Name of the command | | `au` | no |
| Start every crate at login (except disabled ones) | | off | no |
| Auto-eject a crate unused for a while | | on | no |
| How long unused before auto-eject | | 2 hours | no |
| Time a running crate gets to finish its job during an upgrade | | 5 minutes | no |

`size_limit` and `disk_size` are whole numbers of bytes. A value under 1 means the default; one over 4 GiB is 4 GiB; a `size_limit` under 1 KiB is 1 KiB. Keys for the settings that aren't built yet are chosen when they are built.

## Crate settings

Each crate lists its settings, with defaults and help text, in the `[[settings]]` entries of its own `manifest.toml`. Set them in that crate's section of `config.toml`.

Notes, contacts, calendar, todo-list and file-mover set `job_memory_days` to 7 by default. Later commands prune expired completed write replies from the crate's `jobs/` folder. A retry with the same ID can reuse a saved reply while that reply is kept. This setting expires replies only. User data stays.

In `[audio-control]`, `allow_volume_boost` defaults to `false`. Set it to `true` to raise the output volume limit from 100% to 150%.

A [web-searcher provider](../crates/network/web-searcher/README.md) setting is planned.

## GUI settings

The GUI writes its own `[gui]` section when you change them, keeping the rest of the file as it is:

- `palette`: Tidepool, Fjord, Hearth, Marmalade, Plum & Brass or Midnight Emerald. Default Tidepool.
- `dark`: true or false. Default true.
- `favourites`: the starred crates.

## For tests and development

The environment variable `AU_HOME` replaces the install folder. It is for tests and development only.

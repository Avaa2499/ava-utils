# syncer

Controls Syncthing folders and devices, reports sync status, and lists conflict copies.

- **Depends on:** nothing (tier 0). Syncthing watches the files and syncs them.
- **Depended by:** nothing yet.

## Set up

Use HTTP for loopback addresses such as `http://127.0.0.1:8384`. Use HTTPS for other hosts.
The default key command reads the API key from the system keyring. You can set
`api_key_command` to another command that prints the key. Syncer splits the command
on whitespace and calls it directly. It accepts up to 4,096 bytes from stdout and
uses `request_timeout_seconds` for both the command and each API call.

## Use

- `list` shows the folders and devices that Syncthing knows.
- `add-folder` keeps the default folder's shared devices. Each `--device` adds a device.
  The label defaults to the folder ID. Syncthing accepts absolute paths and paths
  that start with `~/`. It also validates and formats device IDs.
- `share` and `unshare` change which devices share a folder. Removing a folder
  from Syncthing keeps the files on disk.
- `conflicts` lists names that match Syncthing's conflict pattern. It reads the
  paths on the computer that runs ava-utils. The user resolves the conflicts.

## Read status

`local_device_id` identifies the computer that runs the selected Syncthing
instance. The folder's `state`, `in_sync`, byte counts, item counts, `errors`
and `completion_percent` describe that computer. `errors` counts pull errors.
`in_sync` requires an idle folder with zero needed bytes, files, items and pull
errors. The percentage uses bytes and can reach 100 before all items arrive.

Each entry in `devices` describes another device that shares the folder.
`connected` shows the connection. `has_everything` is true when Syncthing reports
that the peer shares the folder back and has no bytes, items or deletions pending.
It is false when that peer still has work. It is null when its completion is
unknown or unavailable. A named folder with invalid local counts returns an
error. An all-folder status skips that folder and gives a warning.

## Retry a change

Syncer saves each intended write before sending it. If the visitor resends
the same job after a crash, syncer checks whether the write already took effect.
It rejects another request that uses the same job ID. Old reply-only records can
be read. An old record can be replayed when its reply identifies the complete
original request, as it does for `remove-folder`.

See the [Syncthing lab](../../../docs/syncer-check.md) and
[TODO item 7](../../../TODO.md#L63) for the remaining checks.

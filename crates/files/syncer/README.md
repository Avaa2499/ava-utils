# syncer

Controls Syncthing: which folders are synced with which devices, and whether they are in sync.

- **Depends on:** nothing (tier 0). Syncthing watches the files itself.
- **Depended by:** nothing yet.
- **Rules:**
  - It is a thin control over Syncthing (through its local API), never its own sync engine.
  - It adds or removes folders and devices, reports sync status, and flags conflicts. Resolving a conflict needs the user.
  - Syncthing's API key lives in the system keyring.
  - `share` and `unshare` change which devices share a folder. `list` shows folders and devices.

The checks are planned. Read Syncthing's official docs first. Then test a temporary Syncthing with fake folders. Then use the test folder Ava offered on her phone. See [TODO item 7](../../../TODO.md).

# syncer

Controls Syncthing: which folders are synced with which devices, and whether they are in sync.

- **Depends on:** nothing (tier 0). Syncthing watches the files itself.
- **Depended by:** nothing yet.
- **Predicted usefulness:** 7/10. Gives the AI "is my phone synced?" and "share this folder with the laptop".
- **Rules:**
  - It is a thin control over Syncthing (through its local API), never its own sync engine.
  - It adds or removes folders and devices, reports sync status, and flags conflicts. Resolving a conflict needs the user.
  - Syncthing's API key lives in the system keyring.

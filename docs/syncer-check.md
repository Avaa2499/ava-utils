# Syncer checked against Syncthing's official docs

Checked 2026-12-14 at commit 8a89233, for [TODO item 7](../TODO.md). Line numbers are from that commit.

In the original audit references below, `lib.rs`, `api.rs`, and `tests.rs` are under `crates/files/syncer/src`. Paths starting with `rest/`, `users/`, or `dev/` refer to the supplied Syncthing docs.

## Syncthing 2.1.7 lab result

All commands ran. Two direct API checks returned false because the setup wrote
three XML attributes as child elements. The device check expected `compression`
to be `always`. The folder check expected `rescanIntervalS` to be `0` and
`fsWatcherEnabled` to be `false`. Syncthing did not load those child elements.
The script now sets the attributes and reads the templates back before testing
syncer. The peer `address` is a child element and the script still writes it
that way.
[Device XML fields](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/config/deviceconfiguration.go#L17-L21)
[Folder XML fields](https://github.com/syncthing/syncthing/blob/v2.1.7/lib/config/folderconfiguration.go#L45-L55)

## Fixes after the lab

| Area | Current behavior |
|---|---|
| Key transport | Plain HTTP requires loopback. HTTPS is required elsewhere. HTTP errors give the code. Reply text that echoes the key is rejected. |
| Key command | Reads stdout while the command runs. Rejects more than 4,096 bytes. Ends the read at the timeout even if a child keeps stdout open. Rejects timeout settings too large to use safely. |
| Paths and IDs | Accepts paths over 255 bytes. Passes device IDs to Syncthing for validation and formatting, including legacy IDs and alternate separators. |
| Folder creation | Preserves the default folder's devices and their settings. Each `--device` adds a device if absent. The default label is the folder ID. |
| Status | `local_device_id` identifies the computer that the folder status and counts describe. `in_sync` needs zero needed bytes, files and total items, and zero `pullErrors`. Invalid counts cause an error or warning. Each peer has a separate `has_everything` result from the completion endpoint. |
| Conflicts | Checks the timestamp and short device ID in the documented file name. |
| Crash replay | Writes the request and intended change before making a write call. Checks the resulting config when the visitor resends a pending job. Refuses different requests with the same ID. Uses fixed-length record names. |

The phone test passed on 2026-12-14, with a temporary Syncthing 2.1.7 on the computer and the
Syncthing app on Ava's phone, on the same Wi-Fi. A 20 MB file came from the phone, and syncer reported
that the phone had the text file sent back. `add-device` (ID without dashes), `add-folder`, `status`, `conflicts`,
`share`, `unshare`, `remove-folder`, `remove-device` and `list` all gave the expected result.

The remaining work is concurrent edits by other programs,
conflict paths on remote servers, and restart reporting. See [TODO item 7](../TODO.md#L63).

[Device ID API](https://docs.syncthing.net/rest/svc-deviceid-get)
[Completion API](https://docs.syncthing.net/rest/db-completion-get)
[Conflict names](https://docs.syncthing.net/users/syncing#conflicting-changes)

<details>
<summary>Original audit before the lab and fixes</summary>

## Findings from the original audit

| Priority | Finding | Smallest fix |
|---|---|---|
| 1 | **The API key can cross the network in plain text.** `api_url` accepts any HTTP host. Every request sends the key. The error path also prints up to 200 characters of a server-controlled body, so a server can echo the key into a CLI error or status warning. | Permit plain HTTP only for literal loopback addresses. Require HTTPS elsewhere. Drop raw error bodies from displayed errors, or redact secrets before truncating. `lib.rs:238–251,400–404`, `api.rs:47–65,80–88`, `manifest.toml:49–57`, `dev/rest.rst:12–20`. |
| 2 | **A mutation can succeed in Syncthing and fail on replay.** Syncer records the reply after the HTTP change. A dropped response, crash, or record-write error can leave an applied change with no durable reply. The visitor resends the same job ID after a worker crash. Adds and removes can then fail with `AlreadyExists` or `NotFound`. A second request with the same job ID can also receive the first request’s reply. | Write a durable intent with the target, request fingerprint, and desired change before sending it. On replay, read back the affected config and reconcile before writing again. Use a fixed-length record key. `lib.rs:275–293,597–618,622–656,711–729`, `crates/lib/au-core/src/serve.rs:405–442`, `TODO.md:66–69,141–150`. |
| 3 | **Concurrent config edits can be lost.** Add checks for an existing ID, then uses collection `POST`, which replaces an existing object with that ID. Share and unshare read the device array, then replace the whole array. A GUI edit or another REST client can write between those steps. Syncer’s lock covers its own jobs only. | Serialize syncer writers that share the same server. Use one config writer across tools where possible. The supplied API docs specify no conditional write for these endpoints, so a fresh read or a final read-back alone cannot close the race. `lib.rs:275–287,597–618,633–645,660–707`, `rest/config.rst:13–18,35–48`. |
| 4 | **Status can claim too much.** The byte ratio measures local data. `connected` measures the device connection, even if the peer has paused the folder or never accepted it. `in_sync` ignores required directories, symlinks, and deletions. Missing or ill-typed counts silently become zero. The code also adds an undocumented `errors` number to `pullErrors`. | Label the existing fields as local. Validate required counts, use `needTotalItems` for item debt, and use the documented `pullErrors` field. To report peer progress, query `/rest/db/completion` with both `folder` and `device`, and show `remoteState`. `lib.rs:381–440`, `rest/db-status-get.rst:10–42,46–73`, `rest/db-completion-get.rst:4–14,38–63`. |
| 5 | **`conflicts` can inspect the wrong filesystem.** It walks paths supplied by the API on the machine running ava-utils. A remote Syncthing, container, different service home, or symlink at the root can point the walk at unrelated local files. A filename containing `.sync-conflict-` anywhere is reported as a conflict. | Require an explicit local folder mapping for servers in another filesystem or home. Match the documented filename structure before reporting a candidate. `lib.rs:451–489,498–534`, `users/config.rst:354–358`, `users/syncing.rst:84–102`. |

### Other fixes

| Finding | Smallest fix |
|---|---|
| **The key helper can stall or panic.** It waits for exit before draining stdout. A full pipe can block the child. A descendant can hold stdout open after the direct child exits and block the read past the timeout. An oversized timeout can panic after the helper has already started. Output past 4,096 bytes is truncated silently if the helper manages to exit. | Check a bounded deadline before spawning. Drain under that deadline, reject excess output, and close the pipe and clean up the helper on timeout. `lib.rs:209–218`, `api.rs:108–150`, `TODO.md:70–74`. |
| **Folder creation drops template shares.** It fetches the template, then overwrites `devices`, even when no `--device` was given. It also replaces the template label with the ID when no `--label` was given. The device template otherwise survives apart from ID and name. | Preserve the template’s device entries when no override is given. Define and document whether explicit `--device` flags replace or extend that list. Document the label fallback or preserve the template label. `lib.rs:607–618,639–645`, `users/config.rst:1433–1455`, `rest/config.rst:50–56`. |
| **Valid paths and device IDs can be refused.** A full path is capped at 255 bytes. Device validation accepts only the dashed modern form, after uppercasing, and checks the shape without checking the check digits. Syncthing documents additional valid formats. | Give paths their own validation and let the filesystem enforce its limits. Normalize device IDs with `/rest/svc/deviceid` and handle its `id` or `error` reply. `lib.rs:541–574`, `users/config.rst:354–358`, `dev/device-ids.rst:75–90`, `rest/svc-deviceid-get.rst:4–19`. |
| **Mutation success can hide a pending restart.** Syncer reports success after the write. The docs say changes apply immediately except when a restart is required. They give a check but do not list a restart requirement for each mutation here. | Query `/rest/config/restart-required` after a write and report the result. `lib.rs:618–658,702–708`, `rest/config.rst:6–11,27–33`. |

## HTTP audit

**Common to every call.** `X-API-Key` **matches** the docs. GET and DELETE send no body. POST and PATCH send JSON with `Content-Type: application/json`. JSON config bodies **match** the documented format. A mandatory `Content-Type`, an `Accept` header, and exact error codes are **not documented** for these calls. The client accepts any `2xx`, maps an empty or whitespace body to JSON `null`, and otherwise requires valid JSON, even for a write whose reply is ignored. Other status codes return a numeric code and a body excerpt, subject to the read succeeding and the 8 MiB cap. Exact success codes and mutation reply bodies are **not documented** for the endpoints below. The mocks choose `200` and empty write replies, plus `403`, `404`, and `500` in selected cases. Those choices are test fixtures. `api.rs:25–33,41–92`, `tests.rs:56–103,1133–1146`, `dev/rest.rst:4–20`, `rest/config.rst:6–11,35–56`.

| Call | Verdict and contract | Docs and code |
|---|---|---|
| `GET /rest/config/folders` | **Matches.** No query or body. Returns an array of objects. Syncer reads `id`, `label`, `path` as strings and `devices` as an array of objects with string `deviceID`. It requires `id`, but substitutes empty values or skips malformed entries for the rest. | `rest/config.rst:35–40`, `rest/system-config-get.rst:14–27` (JSON example), `lib.rs:309–353,362–365`. |
| `GET /rest/config/devices` | **Matches.** No query or body. Returns an array of objects. Syncer reads string `deviceID` and string `name`. It requires the ID and defaults the name to empty. | `rest/config.rst:35–40`, `rest/system-config-get.rst:65–72`, `lib.rs:309–328,355–359,368–378`. |
| `GET /rest/system/connections` | **Matches.** No query or body. The consumed field is `connections`, an object keyed by device ID, with Boolean `connected` in each record. A missing record or malformed Boolean becomes `false`. The default is **not documented**. | `rest/system-connections-get.rst:1–9,13–53`, `lib.rs:387–391,431–440`. |
| `GET /rest/db/status?folder=<encoded-id>` | **Matches** the method, path, and required `folder` query. No body. The response example has string `state` and integer `globalBytes`, `inSyncBytes`, `needBytes`, `needFiles`, and `pullErrors`. The extra integer `errors` is **not documented**. It is **wrong** to treat this reply and a device connection as evidence that a peer has synced. | `rest/db-status-get.rst:1–42,46–73`, `rest/db-completion-get.rst:4–14,57–63`, `lib.rs:397–430`, `api.rs:96–106`. |
| `GET /rest/config/defaults/folder` | **Matches.** No query or body. Returns a folder template object. Syncer checks for an object and passes its fields through to the create request, subject to the overrides below. | `rest/config.rst:50–56`, `users/config.rst:1444–1455`, `lib.rs:607–617`. |
| `POST /rest/config/folders` | **Matches** the single-object body. No query. Sends the template with string `id`, `label`, `path`, and a replacement `devices` array of objects with string `deviceID`. This is an upsert that **replaces** an existing object. Dropping template shares is **wrong** if it is meant to honor the template. Syncer consumes no reply fields. | `rest/config.rst:6–11,35–40,50–56`, `rest/system-config-get.rst:14–27`, `users/config.rst:1444–1455`, `lib.rs:597–620`. |
| `GET /rest/config/defaults/device` | **Matches.** No query or body. Returns a device template object. Syncer checks for an object and keeps its fields except for ID and name. | `rest/config.rst:50–56`, `users/config.rst:1433–1442`, `lib.rs:639–644`. |
| `POST /rest/config/devices` | **Matches.** No query. Sends one template object with string `deviceID` and `name`. Existing IDs are **replaced**. Other fields, including the template addresses, pass through. Syncer consumes no reply fields. | `rest/config.rst:35–40,50–56`, `rest/system-config-get.rst:65–79`, `lib.rs:633–647`. |
| `PATCH /rest/config/folders/<encoded-id>` | **Matches.** No query. Sends `{"devices":[...]}`. Share adds a `deviceID` object. Unshare removes the selected object. Both preserve the other entries they read, with their fields. PATCH replaces the whole `devices` array and keeps other top-level fields. Syncer consumes no reply fields. | `rest/config.rst:13–18,42–48`, `rest/system-config-get.rst:21–26`, `lib.rs:660–707`, `api.rs:96–106`. |
| `DELETE /rest/config/folders/<encoded-id>` | **Matches.** No query or body. Removes the folder from the addressed Syncthing’s config. Syncer consumes no reply fields. Exact cleanup of the marker and index is **not documented** on this endpoint. | `rest/config.rst:42–48`, `lib.rs:622–631`. |
| `DELETE /rest/config/devices/<encoded-id>` | **Matches.** No query or body. Removes the device from the addressed Syncthing’s config. Syncer consumes no reply fields. Exact timing of disconnect and share cleanup is **not documented** on this endpoint. | `rest/config.rst:42–48`, `users/config.rst:419–432`, `lib.rs:649–658`. |

**Call order.** `list` reads folders then devices. `status` reads folders, devices, connections, then one DB status per selected folder. `conflicts` reads folders then walks disk. Add-folder reads folders, devices, and folder defaults before POST. Add-device reads devices and device defaults before POST. Each remove reads its collection before DELETE. Share reads folders and devices. Unshare reads folders. Share and unshare skip PATCH when the requested membership already holds. `lib.rs:263–274,381–408,451–475,579–707`.

**PUT, POST, and PATCH.** `PUT /rest/config` replaces the full config. Collection PUT takes an array and upserts the supplied IDs, replacing each existing object in that array. Collection POST does the same for one object. Item PUT replaces the whole item. Item PATCH keeps omitted top-level fields and replaces supplied children. Defaults PUT resets omitted values to hard-coded defaults. Defaults PATCH replaces supplied children. Syncer uses no PUT. The granular endpoints date from Syncthing 1.12.0. `rest/config.rst:4–18,22–56`.

## Behavior and TODO checks

- **Conflicts.** Syncthing names a copy `<filename>.sync-conflict-<date>-<time>-<modifiedBy>.<ext>`. The older modification normally loses. The docs give a device-ID tie-break and describe a deletion case. Conflict copies then sync like ordinary files. Syncer finds the marker substring, skips child directories named `.stfolder` or `.stversions`, and uses ava-utils’ `HOME` for `~`. It reports sorted paths and makes no edits. The marker matches. The loose match and local path assumption need the fixes above. `users/syncing.rst:84–102`, `users/config.rst:528–532`, `lib.rs:451–538`.
- **Status and completion.** Today `in_sync` requires `idle`, zero needed bytes and files, and zero summed errors. The percentage is `floor(100 × inSyncBytes / globalBytes)`, capped at 100, with 100 for zero global bytes. Empty files, directories, or pending deletions can leave work at 100%. All-folder status warns and skips a failed DB read. A named folder’s DB failure fails the command. Syncthing’s completion endpoint gives a numeric percentage and item counts, with local, per-peer, and aggregate modes. The local device can appear in the configured membership and show `connected: false` through syncer’s fallback. `lib.rs:381–448`, `rest/db-status-get.rst:10–42,46–73`, `rest/db-completion-get.rst:4–14,38–63`, `users/config.rst:428–432,663–666`.
- **Removal.** Folder removal stops local management of that share. The FAQ explicitly describes removing a folder and then moving its files on disk, which supports the manifest’s file-retention claim. Device removal acts on local config. Shares are expected to lose the removed peer and local copies should remain. Verify that cascade, disconnect, and remote config in the live test. The docs require folder members to have device entries, but give no DELETE cleanup contract. A configured introducer can re-add a removed peer or share. The docs also describe auto-adding the local device, so protect the local ID or verify it is absent before reporting it removed. `rest/config.rst:42–48`, `users/faq-parts/usage.rst:36–46`, `users/config.rst:419–432,663–673`, `users/introducer.rst:15–23`, `lib.rs:622–658`, `manifest.toml:29–39`.
- **Key and adapter.** Syncthing exposes the key in its GUI or `configuration/gui/apikey`. It also supports a CLI override. Syncer runs the configured command once per new API session, splits on whitespace, uses no shell, trims UTF-8 stdout, and rejects empty values and control characters. Its default `secret-tool lookup application syncthing` is an ava-utils convention. A user must supply the matching secret or override the command. The manifest’s keyring wording is too narrow for custom commands. The adapter and manifest agree on all nine command forms. The adapter passes strings through, accepts repeated `--device` flags, rejects repeated `--label`, and returns the serialized crate result. `dev/rest.rst:9–20`, `users/config.rst:907–909`, `users/syncthing.rst:152–154`, `lib.rs:191–218,263–287`, `api.rs:25–26,108–151`, `crates/files/syncer/README.md:7–13`, `crates/files/syncer/manifest.toml:13–62`, `crates/app/ava-utils/src/syncer_adapter.rs:16–87`.

**TODO item 7.** All five bugs are real. The list is incomplete. [TODO.md](../TODO.md#L63)

| Item 7 bug | Qualification |
|---|---|
| Reply saved after mutation | Intent alone is insufficient. Recovery must reconcile with Syncthing. Share and unshare usually replay as no-ops if the requested membership still holds. The existing replay test covers a saved result. `lib.rs:275–293,660–693`, `tests.rs:900–937`. |
| Child stdout fills its pipe | Also test a descendant that retains stdout after the direct child exits, plus output over the read cap. `api.rs:114–145`. |
| Timeout overflow | A positive `u64` can exceed the range of `Instant`. The unchecked addition runs after spawn. `lib.rs:209–218`, `api.rs:114–131`. |
| Plain HTTP leaks the key | All verbs send it. The raw error-body path is another leak. Redirects and proxies are already disabled in this client. `api.rs:25–32,47–88`. |
| Whole path capped at 255 bytes | The limit is crate-side and rejects ordinary nested paths with short components. `lib.rs:558–574`. |

The additional API and behavior gaps are the config write races, status semantics, discarded default shares, restart reporting, permissive conflict matching and path assumptions, and device ID handling. TODO items 33 and 39 already cover request identity, record filename length, and the blocking job lock. `TODO.md:141–150,204–215`, `lib.rs:276–284,711–729`.

</details>

## Isolated live test plan

Allow about **10 minutes** with prebuilt Linux binaries. These commands include the corrected setup and expectations. The corrected script is ready for a new isolated run. They assume Bubblewrap with working namespace isolation and a Syncthing build with the supplied `generate` and `serve` flags. The sandbox uses private network and PID namespaces, a temporary `/tmp`, and two fake API keys. It has no host home or session bus mount. If Bubblewrap fails, stop at that step.

### 1. Enter the sandbox

Run from the repo root. This assumes a prebuilt `target/release/ava-utils`.

```bash
au_bin=$(realpath -e target/release/ava-utils) &&
st_bin=$(realpath -e "$(command -v syncthing)") &&
bwrap --unshare-all --die-with-parent --clearenv \
  --ro-bind /usr /usr \
  --ro-bind /bin /bin \
  --ro-bind-try /lib /lib \
  --ro-bind-try /lib64 /lib64 \
  --ro-bind "$au_bin" /ava-utils \
  --ro-bind "$st_bin" /syncthing \
  --dev /dev --proc /proc --tmpfs /tmp --dir /run \
  --setenv PATH /usr/bin:/bin --setenv HOME /tmp/user \
  --chdir /tmp /bin/bash --noprofile --norc
```

### 2. Generate and start both instances

Run the remaining blocks **inside** that shell. The settings are applied to the generated XML before either server starts. A’s device template points to B’s sync port, and B’s points to A’s. That lets `add-device` work with discovery disabled. `users/syncthing.rst:12–24,43–51,91–107,143–154,308–313`, `users/config.rst:728–742,1084–1172,1314–1318,1491–1493`.

```bash
set -euo pipefail
umask 077
mkdir -p /tmp/{user,st-a,st-b,au-a,au-b,files-a,files-b}

STNODEFAULTFOLDER=1 /syncthing generate --home=/tmp/st-a --no-port-probing
STNODEFAULTFOLDER=1 /syncthing generate --home=/tmp/st-b --no-port-probing

python3 - <<'PY'
import xml.etree.ElementTree as ET

def replace(parent, tag, value):
    for old in parent.findall(tag):
        parent.remove(old)
    ET.SubElement(parent, tag).text = value

for node, own_port, peer_port in (("a", 22491, 22492), ("b", 22492, 22491)):
    path = f"/tmp/st-{node}/config.xml"
    tree = ET.parse(path)
    root = tree.getroot()
    for folder in root.findall("folder"):
        root.remove(folder)
    options = root.find("options")
    for tag, value in {
        "listenAddress": f"tcp4://127.0.0.1:{own_port}",
        "globalAnnounceEnabled": "false",
        "localAnnounceEnabled": "false",
        "relaysEnabled": "false",
        "natEnabled": "false",
        "urAccepted": "-1",
        "crashReportingEnabled": "false",
        "reconnectionIntervalS": "5",
    }.items():
        replace(options, tag, value)
    device = root.find("defaults/device")
    replace(device, "address", f"tcp4://127.0.0.1:{peer_port}")
    device.set("compression", "always")
    folder = root.find("defaults/folder")
    folder.set("rescanIntervalS", "0")
    folder.set("fsWatcherEnabled", "false")
    tree.write(path, encoding="utf-8")
PY

/syncthing serve --home=/tmp/st-a --gui-address=http://127.0.0.1:18491 \
  --gui-apikey=lab-key-a --no-browser --no-port-probing --no-restart --no-upgrade \
  >/tmp/st-a.log 2>&1 &
/syncthing serve --home=/tmp/st-b --gui-address=http://127.0.0.1:18492 \
  --gui-apikey=lab-key-b --no-browser --no-port-probing --no-restart --no-upgrade \
  >/tmp/st-b.log 2>&1 &

printf '%s\n' lab-key-a > /tmp/key-a
printf '%s\n' lab-key-b > /tmp/key-b
for node in a b; do
  case $node in a) port=18491 ;; b) port=18492 ;; esac
  cat >"/tmp/au-$node/config.toml" <<EOF
[syncer]
api_url = "http://127.0.0.1:$port"
api_key_command = "/usr/bin/cat /tmp/key-$node"
request_timeout_seconds = 3
EOF
done

au_a() { AU_HOME=/tmp/au-a /ava-utils syncer "$@"; }
au_b() { AU_HOME=/tmp/au-b /ava-utils syncer "$@"; }
api() {
  local node=$1 port path=$2
  shift 2
  case $node in a) port=18491 ;; b) port=18492 ;; *) return 2 ;; esac
  curl -fsS --max-time 2 --noproxy '*' -H "X-API-Key: lab-key-$node" \
    "$@" "http://127.0.0.1:$port$path"
}
wait_for() {
  local attempt
  for ((attempt=0; attempt<60; attempt++)); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep 1
  done
  printf 'Timed out waiting for %s\n' "$*" >&2
  return 1
}
ready() { api "$1" /rest/system/status | jq -er '.myID'; }
connected() {
  api "$1" /rest/system/connections |
    jq -e --arg id "$2" --argjson want "$3" \
      '(.connections[$id].connected // false) == $want'
}
expect_fail() {
  local rc=0
  "$@" || rc=$?
  test "$rc" -eq 1
}

wait_for ready a
wait_for ready b
A=$(ready a)
B=$(ready b)
test "$A" != "$B"
for node in a b; do
  case $node in a) peer_port=22492 ;; b) peer_port=22491 ;; esac
  api "$node" /rest/config/defaults/device |
    jq -e --arg addr "tcp4://127.0.0.1:$peer_port" \
      '.compression=="always" and .addresses==[$addr]'
  api "$node" /rest/config/defaults/folder |
    jq -e '.rescanIntervalS==0 and .fsWatcherEnabled==false'
done
```

Expected result is two distinct IDs and authenticated replies on both ports. If readiness times out, inspect the two logs inside the sandbox. `AU_HOME` isolates the app’s config, socket, and job files. `docs/configuration.md:22–26,74–76`, `crates/lib/au-core/src/locks.rs:24–32,47–67`.

### 3. Add, share, and sync

Each command has its expected result in the comment. The `jq` checks verify server state directly.

```bash
au_a list                              # Listed. No folders. A is the local device.
au_b list                              # Listed. No folders. B is the local device.
au_a status                            # Status with an empty folder list.
au_a conflicts                         # Conflicts with an empty list.

au_a add-device "$B" B                 # DeviceAdded.
au_b add-device "$A" A                 # DeviceAdded.
expect_fail au_a add-device "$B" Again # Already exists.
api a "/rest/config/devices/$B" |
  jq -e '.name=="B" and .compression=="always" and
         .addresses==["tcp4://127.0.0.1:22492"]'
wait_for connected a "$B" true

au_a add-folder lab /tmp/files-a --label "Lab A"    # FolderAdded, with no remote share yet.
au_b add-folder lab /tmp/files-b --device "$A"     # FolderAdded, shared with A.
expect_fail au_a add-folder lab /tmp/files-a       # Already exists.
au_a share lab "$B"                                # Shared. B joins the folder.
au_a share lab "$B"                                # Shared again. No duplicate member.
api a /rest/config/folders/lab |
  jq -e --arg b "$B" '.label=="Lab A" and .path=="/tmp/files-a" and
      .rescanIntervalS==0 and .fsWatcherEnabled==false and
      ([.devices[] | select(.deviceID==$b)] | length==1)'

printf 'base\n' >/tmp/files-a/note.txt
touch -d '2020-01-01 UTC' /tmp/files-a/note.txt
api a '/rest/db/scan?folder=lab' -X POST
wait_for cmp -s /tmp/files-a/note.txt /tmp/files-b/note.txt

settled() {
  api "$1" '/rest/db/status?folder=lab' |
    jq -e '.state=="idle" and .needTotalItems==0 and .pullErrors==0'
}
wait_for settled a
wait_for settled b
check_status() {
  jq -e --arg local "$1" --arg peer "$2" '
    .Status.local_device_id==$local and .Status.warnings==[] and
    (.Status.folders | length==1) and
    (.Status.folders[0] | .state=="idle" and .in_sync and
      .completion_percent==100 and .need_total_items==0 and .errors==0 and
      (.devices | length==1) and
      (.devices[0] | .id==$peer and .connected and .has_everything==true))'
}
au_a status lab | check_status "$A" "$B"
au_b status | check_status "$B" "$A"
api a "/rest/db/completion?folder=lab&device=$B" | jq .
api a /rest/config/restart-required | jq .
```

After both sides settle, expect peer completion of 100 and `remoteState: "valid"`. Record the restart reply and any difference between the returned config and the running behavior. Expect no restart for this basic sequence. The scan endpoint documents `200` with no body on success. `rest/db-completion-get.rst:35–63`, `rest/config.rst:6–11,27–33`, `rest/db-scan-post.rst:1–16`.

### 4. Create a real conflict and verify both kinds of removal

```bash
touch /tmp/files-a/ordinary.sync-conflict-fake.txt
au_a conflicts lab | jq -e '.Conflicts.conflicts==[]'
rm /tmp/files-a/ordinary.sync-conflict-fake.txt

pause_peer() {
  api "$1" "/rest/config/devices/$2" -X PATCH \
    -H 'Content-Type: application/json' --data "{\"paused\":$3}"
}
pause_peer a "$B" true
pause_peer b "$A" true
wait_for connected a "$B" false
au_a status lab | jq -e --arg peer "$B" '
  .Status.folders[0].devices[0] |
  .id==$peer and .connected==false and .has_everything==null'

printf 'older edit\n' >/tmp/files-a/note.txt
printf 'newer edit wins\n' >/tmp/files-b/note.txt
touch -d '2021-01-01 UTC' /tmp/files-a/note.txt
touch -d '2022-01-01 UTC' /tmp/files-b/note.txt
api a '/rest/db/scan?folder=lab' -X POST
api b '/rest/db/scan?folder=lab' -X POST
pause_peer a "$B" false
pause_peer b "$A" false

has_copy() { compgen -G "/tmp/files-$1/note.sync-conflict-*.txt" >/dev/null; }
wait_for has_copy a
wait_for has_copy b
wait_for settled a
wait_for settled b
test "$(cat /tmp/files-a/note.txt)" = 'newer edit wins'
test "$(cat /tmp/files-b/note.txt)" = 'newer edit wins'
au_a conflicts lab                     # A lists the real conflict copy.
au_b conflicts                         # B lists the propagated copy.

au_a unshare lab "$B"                  # Unshared. The folder and B both remain configured.
au_a unshare lab "$B"                  # Unshared again. No membership change.
api a /rest/config/folders/lab |
  jq -e --arg b "$B" 'all(.devices[]; .deviceID!=$b)'
au_a share lab "$B"                    # Shared again, so device removal tests share cleanup.

au_a remove-device "$B"                # DeviceRemoved on A.
expect_fail au_a remove-device "$B"    # Does not exist.
api a /rest/config/devices | jq -e --arg b "$B" 'all(.[]; .deviceID!=$b)'
api a /rest/config/folders/lab | jq -e --arg b "$B" 'all(.devices[]; .deviceID!=$b)'
au_b list                              # B still has lab and its A device entry.
test -f /tmp/files-a/note.txt
test -f /tmp/files-b/note.txt

au_a remove-folder lab                 # FolderRemoved on A.
expect_fail au_a remove-folder lab     # Does not exist.
expect_fail au_a status lab            # Does not exist.
expect_fail au_a conflicts lab         # Does not exist.
au_a list                              # No folders on A.
au_b list                              # B still has lab.
test -f /tmp/files-a/note.txt
test -f /tmp/files-b/note.txt
```

### 5. Confirm the regressions in the scratch environment

```bash
# A short path component repeated twice gives a valid full path over 255 bytes.
printf -v part '%0130d' 0
long_path="/tmp/$part/$part"
mkdir -p "$long_path"
au_a add-folder long "$long_path"                   # FolderAdded.
api a /rest/config/folders/long | jq -e --arg path "$long_path" '.path==$path'
au_a remove-folder long

# B still knows A. Use that ID to test B's default folder shares.
api b /rest/config/defaults/folder -X PATCH -H 'Content-Type: application/json' \
  --data "$(jq -cn --arg id "$A" '{devices:[{deviceID:$id}]}')"
mkdir /tmp/template-probe
au_b add-folder template-probe /tmp/template-probe # FolderAdded.
api b /rest/config/folders/template-probe |
  jq -e --arg a "$A" 'any(.devices[]; .deviceID==$a)'  # Template peer kept.
au_b remove-folder template-probe                  # FolderRemoved.

# Add an explicit peer while keeping the default peer A.
C=P56IOI7-MZJNU2Y-IQGDREY-DM2MGTI-MGL3BXN-PQ6W5BM-TBBZ4TJ-XZWICQ2
au_b add-device "$C" 'Extra test device'
au_b add-folder template-probe /tmp/template-probe --device "$C"
api b /rest/config/folders/template-probe |
  jq -e --arg a "$A" --arg c "$C" \
    'any(.devices[]; .deviceID==$a) and any(.devices[]; .deviceID==$c)'
au_b remove-folder template-probe
au_b remove-device "$C"

# A valid device ID without dashes.
au_a add-device "${B//-/}" B | jq -e --arg b "$B" '.DeviceAdded.id==$b'
au_a remove-device "$B"

printf '%s\n' wrong-lab-key >/tmp/key-a
expect_fail au_a list 2>/tmp/auth-error           # Original lab got 403.
grep -F 'Syncthing API answered HTTP 403' /tmp/auth-error
if grep -Eq 'wrong-lab-key|CSRF Error' /tmp/auth-error; then exit 1; fi
printf '%s\n' lab-key-a >/tmp/key-a
au_a list                                          # Auth works again.

cat >/tmp/key-spam <<'EOF'
#!/bin/sh
head -c 1048576 /dev/zero
EOF
chmod 700 /tmp/key-spam
mkdir /tmp/au-spam
sed 's|/usr/bin/cat /tmp/key-a|/tmp/key-spam|' \
  /tmp/au-a/config.toml >/tmp/au-spam/config.toml
expect_fail env AU_HOME=/tmp/au-spam /ava-utils syncer list 2>/tmp/key-spam.err
grep -F 'printed too much output' /tmp/key-spam.err
```

Use a fault-injection harness for same-job recovery. Run `au_a add-folder replay /tmp/replay` through a loopback test proxy that forwards the POST and holds its successful reply. Kill the sandbox syncer worker after the proxy sees upstream success. Let the visitor resend, and let subsequent requests through. Expect `FolderAdded` and one applied mutation. The fake server regression test covers the lost-reply case for all six write commands. Running the CLI command a second time by hand creates a fresh ID and cannot test replay.

Exit the sandbox with `exit`. Its temporary filesystem and both Syncthing instances disappear with the namespace.

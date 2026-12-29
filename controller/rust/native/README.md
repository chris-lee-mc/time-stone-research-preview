# Disposable release proof

`time-stone-document` is a local execution profile for one synthetic native document. It uses the application-owned `document.tsdoc.sqlite3` as the saved artifact. A permanently enrolled receiver (`local`, `freefall` or `hermes`) gets a distinct disposable workspace. The only model-selectable mutation is `approve_draft`, which changes the saved state from `draft` to `approved`. The host can authorize the compensating `restore_draft` at a newly observed revision. Neither operation edits arbitrary content.

## Trust and setup

Run the CLI in a private test container, using the bundled SQLite dependency. The host chooses the fixed workspace and can read the host key. The client gets a fixed observation and proposal interface, with no shell, filesystem tool, general desktop dispatch, raw SQL, host key, permit, or command-line access. This is a capability boundary in the host process and its client tool profile. The filesystem permissions do not isolate two arbitrary programs running as the same UID. A host that requires that isolation must enforce it externally.

The profile is disabled unless the host explicitly uses `--enable-execution` and supplies its private credential with `--host-key-file`. For initialization, choose a new workspace path and a new credential path under an existing private directory outside the workspace. The CLI creates the workspace and its document exclusively without replacing an existing workspace, document, or credential. Use physical paths without symlinks. On macOS, temporary paths often need the `/private` prefix.

```sh
cargo build --locked --bin time-stone-document
private="$(mktemp -d /private/tmp/time-stone-proof.XXXXXXXX)"
chmod 700 "$private"
printf '%s' '{"command":"init","receiver":"local"}' |
  target/debug/time-stone-document --workspace "$private/work" \
    --enable-execution --host-key-file "$private/key"
```

Use a system temp directory on Linux. A failed initialization can leave a partial new workspace or credential. Leave those for inspection and choose fresh paths for a retry. Revocation is permanent for a workspace. The published rc5 inspection programs use their existing enrollment and entry points.

## Command contract

Send one JSON object on stdin, at most 8 KiB. Successful stdout is `{"ok":true,"result":...}` with exit status zero. Rejected stdout is `{"ok":false,"error":"..."}` with a nonzero exit. Any missing, failed, or malformed acknowledgement leaves the disposition uncertain until the host reconciles the intent.

| Command | Fields | Authority and result |
| --- | --- | --- |
| `init` | `receiver` | Host. Creates one draft at revision 1 under an exclusive workspace. |
| `observe` | None | Read-only. Returns application ID, document ID, enrolled receiver, revision, state, title, body, and offered operation IDs. |
| `render_html` | None | Read-only Linux presentation. Returns self-contained HTML plus application ID, document ID, revision, and state. |
| `propose` | `operation_id`, `revision` | Read-only for `approve_draft`. Host for `restore_draft`. Returns a candidate plan with current scope and fingerprints. |
| `authorize` | `plan` | Host. Pass the exact proposal object. Returns the pending `intent_id`, short-lived opaque `permit`, and `expires_at_ms`. Keep intent and permit inside the host boundary. |
| `commit` | `intent_id`, `permit`, `receiver` | Host. Advances the revision and returns `committed_unverified`. A commit acknowledgement does not establish completion. |
| `reconcile` | Optional `intent_id` | Host. Independently reopens the database and reports durable status, optional receipt, and current-state match. Omit the ID to discover an active intent after a lost authorization reply. |
| `verify` | `intent_id` | Host. Independently reopens and checks the saved artifact against the receipt, then records a verified checkpoint after rechecking under the write lock. |
| `cancel` | `intent_id` | Host. Cancels or settles an expired pending intent without a document change. |
| `revoke` | None | Host. Disables subsequent permits and commits and durably revokes pending intents. |

The host controls capture freshness and confirmatory evidence outside the CLI. Give the planner the image and AX data as observation content, keep its response to one host-issued operation ID or an explicit hold, and allow authorization only after the separate host policy decision. Regenerate the proposal from the fixed workspace and the captured revision. The CLI checks a 60-second proposal window and a 30-second permit window against the host clock. Treat a clock discontinuity as a reason to halt the fixture. The trusted host supplies enrollment context, the expected operation and the fixture path. The model cannot provide them as raw CLI parameters. A no-op hold requires no permit and leaves no new intent.

A previously known intent ID survives process restarts. A pre-commit crash leaves a pending intent with no receipt, while an after-commit lost response leaves `committed_unverified` with a receipt. On `unknown` or inconsistent readback, pause and keep the artifact. If a pending intent is still current, the original permit can finish it after reconciliation. Cancel a stale or expired pending intent before proposing again. Repeated delivery of a committed permit has no effect. Resume from a `verified` receipt with `current_matches_receipt: true`, and require fresh observation before any compensation. An older verified receipt remains in the ledger and reports `current_matches_receipt: false` after a later revision.

Independent readers can use read-only SQLite to examine `document(id,revision,state,title,body)` and `receipts(intent_id,document_id,before_revision,after_revision,before_sha256,after_sha256,verified_at_ms)`. The SHA-256 values hash deterministic compact UTF-8 JSON using the field order `id,revision,state,title,body`. Keep this external readback with the app's verified receipt. The SQLite document state, intent transition and receipt share one transaction.

### Layout with native approval

Use `--approved-layout-fixture --dry-run` for a separate disposable Layout database. Its fixture editor can set one approval value to `set_compact`, `set_spacious` or `NULL` in the fixed `layout_approval` row. A changed value advances the document revision in the same SQLite transaction. Changing the approval and then restoring it advances the revision twice.

While the layout is balanced, the observer offers the approved action once it is present. Proposal, authorization and commit check that action against the current approval. Authorization and commit take the write lock before reading approval or revision. The host can separately authorize `restore_compact` or `restore_spacious` after verifying delivery against the still-current saved artifact. A later approval change makes the delivery revision stale for rollback. Use this profile with the disposable Layout editor and the same private filesystem boundary described above.

## Native view and evidence

On macOS, build with Apple Swift and AppKit.

```sh
swiftc -parse-as-library native/ReleaseProof.swift -o target/ReleaseProof
target/ReleaseProof "$PWD/target/debug/time-stone-document" "$private/work" \
  --capture "$private/proof.png" > "$private/proof.ax.json"
```

Run without `--capture` to open a native window. Each invocation reopens the saved artifact using the read-only application backend. Capture writes the AppKit view bitmap and reports the AppKit accessibility roles and labels on stdout with document ID, revision, and timestamp. This is capture of the participating view. It does not require system-wide screen capture, global AX permissions, or synthetic input. Keep each capture at a distinct destination.

On headless Linux, write the CLI's `render_html` result to a local HTML artifact and use the installed Chromium to capture the document with the same revision and state. This route provides a browser-rendered document view. AppKit-specific AX evidence is available only on the Mac route.

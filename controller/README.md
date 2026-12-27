# Time Stone controller preview

An installable offline reference for the scoped accessibility controller and completion gate from Time Stone R3. The wheel also includes saved-artifact verification and inspection-only resume planning through Hermes MCP and Freefall's structured decider. Python 3.11 or later is required. The wheel has no runtime dependencies.

## Try the controller

Create and activate a fresh virtual environment. Install the source with a suitable local build backend, or run the modules with `PYTHONPATH=src`. The previously published rc1 wheel does not contain the integration entry points.

```sh
python -m venv .venv
source .venv/bin/activate
python -m pip install --no-build-isolation --no-deps .
time-stone-preview --adapter freefall
time-stone-preview --adapter hermes
```

On Windows PowerShell, activate using `.venv\Scripts\Activate.ps1`, or run `.venv\Scripts\python.exe -m time_stone_preview.demo --adapter hermes` after installation. Each run provisions and removes a fresh temporary database. The two adapters feed the same R3 controller with a Freefall-shaped table or a Hermes-shaped AX capture. Use `--scenario` to run one example.

| Example | Expected result |
| --- | --- |
| Clean settings update | Verifies after reopening the fixture store. |
| Stale frame | Refuses the proposal and preserves both records. |
| Account switch | Refuses the proposal after the fixture changes active scope. |
| False acknowledgment | Reports the outcome unverified and leaves both records unchanged. |
| Premature completion | Rejects the early claim and verifies only after a real fixture update and reopen. |
| Post-close rollback | Withholds completion when reopened state contradicts the live readback. |

## What runs

The host fixture enrolls an explicit account, record, and task, and supplies control IDs from its own rendering map. The R3 controller grounds all requested settings and issues one proposal. The fixture applies the proposal through the R3 conditional SQLite writer, which checks scope and revision in the application transaction. A fresh store instance verifies saved state. The completion gate requires both the initial durable readback and a second read after the fixture closes.

The AX examples project observations under `time_stone_preview`. The host must independently supply identity, capture freshness, application closure and durable state. The fictional AX example uses no screenshot or native UI input.

The two embedded AX heads are small logistic classifiers from R3. The training helper fits them again from generated examples:

```sh
python -m time_stone_preview.fit
python -m unittest discover -s tests -v
```

The [P28 benchmark preview](https://github.com/chris-lee-mc/time-stone-research-preview) reports a separate four-workflow interactive study. That study used a full private R3 Freefall wheel, additional desktop runners and the external Qwen checkpoint. The offline reference demonstrates a narrower controller contract. See [provenance](PROVENANCE.md) and the [model card](MODEL_CARD.md).

## Verify and plan inspection-only resume

Use a private new directory for the local authority. Populate it with a disposable SQLite draft and a grant for one receiving client. The source command prints the grant ID. Use that ID in place of `GRANT_ID` in the examples.

```sh
study_dir=$(cd "$(mktemp -d)" && pwd -P)
time-stone-inspection --authority-dir "$study_dir/authority" seed-demo --receiver hermes
time-stone-inspection --authority-dir "$study_dir/authority" verify --receiver hermes --grant-id GRANT_ID
time-stone-inspection --authority-dir "$study_dir/authority" plan-resume --receiver hermes --grant-id GRANT_ID
```

Verify checks the enrolled SQLite snapshot against its byte and row contract. Resume planning reports `would_inspect` for an eligible grant. It is a dry run with `executed: false`. The grant remains available for a trusted-host inspection. That separate API durably consumes the grant before inspecting and records the receipt in the same authority. A failed or interrupted attempt after the claim stays spent. The inspection code uses one owner-controlled POSIX authority on a local filesystem. Receiver names are configured by the host. Keep the same authority across runs and out of copied output folders.

### Optional FFmpeg fixture

Use `seed-media-demo` in place of `seed-demo` to enroll the synthetic `wide_sidecar` video. Set `TIME_STONE_FFMPEG` and `TIME_STONE_FFPROBE` to absolute paths to native, trusted binaries on the host running the adapter. For Hermes stdio, set these in the MCP server's `env` mapping. The wheel keeps the binaries external.

The `wide_sidecar` profile binds the video, exact caption sidecar and exact contract bytes to one grant. FFprobe checks the single silent MPEG-4 stream. FFmpeg independently decodes all five 160×90 frames and checks the expected blue fixture pixels. Missing tools, changed files, additional streams and content outside the fixture contract cause refusal. Verify and resume planning expose the same two read-only operations in either client. Host-only inspection records a receipt bound to the manifest that covers all three files.

### Hermes MCP

Point a disposable Hermes profile at the installed wheel's stdio command. Only `verify` and `plan_resume` are exposed. Each takes a `grant_id` string. Use the grant issued for `hermes`.

```yaml
mcp_servers:
  time_stone:
    command: /absolute/path/to/venv/bin/time-stone-verify-mcp
    args: [--authority-dir, /absolute/path/to/authority]
```

### Freefall structured decider

Issue a separate grant with `seed-demo --receiver freefall`. Start the loopback server with the authority and the Freefall grant ID. The backend supports the `inspection_ready` predicate and the `resume_action` choice with `inspect` and `decline` options.

```sh
time-stone-verify-decider --authority-dir "$study_dir/authority" --grant-id GRANT_ID --port 8767 --dry-run
```

```toml
decider = "structured:openai-compatible:time-stone-inspection"

[base_urls]
openai-compatible = "http://127.0.0.1:8767/v1"
```

Save the sample in a separate config and pass its explicit path to Freefall's `load_config` in a targeted dry-run harness. The [qualification harness](tools/qualify_freefall_decider.py) shows the exact questions and scopes both the connection and provider to the local fixture. Keep the ordinary decider for general Freefall sessions.

## Build the wheel

From the source root, with the pinned build backend already in the local uv cache:

```sh
uv build --wheel --offline
```

The package CI workflow describes intended checks on Linux, macOS and Windows; a workflow definition does not establish that each platform passed this source revision. The owner-only inspection authority requires POSIX; Windows CI continues to cover the original controller and transport serialization. Local runtime evidence applies to the operating system and client revisions recorded with the candidate.

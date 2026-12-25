# Time Stone controller preview

An installable offline reference for the scoped accessibility controller and completion gate from Time Stone R3. The examples use a fictional settings app, two observation formats, a local SQLite transaction and an independent readback. Python 3.11 or later is required. The wheel has no runtime dependencies.

## Try the controller

Create and activate a fresh virtual environment. Install the supplied wheel from its directory.

```sh
python -m venv .venv
source .venv/bin/activate
python -m pip install --no-index --no-deps ./time_stone_controller_preview-0.1.0rc1-py3-none-any.whl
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

The source exposes the AX controller, host enrollment, conditional write, and completion gate under `time_stone_preview`. The adapter examples project observations only. They do not establish host identity, capture freshness, application closure, or durable state. The host must supply that evidence independently. The offline package has no native input, provider registration, hosted service, or model endpoint. The examples contain no actual screenshot or GUI.

The two embedded AX heads are small logistic classifiers from R3. The training helper fits them again from generated examples:

```sh
python -m time_stone_preview.fit
python -m unittest discover -s tests -v
```

The [P28 benchmark preview](https://github.com/chris-lee-mc/time-stone-research-preview) reports a separate four-workflow interactive study. That study used a full private R3 Freefall wheel, additional desktop runners and the external Qwen checkpoint. The offline reference demonstrates a narrower controller contract. See [provenance](PROVENANCE.md) and the [model card](MODEL_CARD.md).

## Build the wheel

From the source root, with the pinned build backend already in the local uv cache:

```sh
uv build --wheel --offline
```

The included workflow defines a future Linux, macOS and Windows package check. Local verification applies only to the interpreter and platforms recorded with the candidate. The package is intended for reproducible fixture evaluation.

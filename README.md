# Time Stone research preview

Time Stone is an experimental controller for computer-use agents. It pairs structured task context with checks on proposed actions and independent verification of saved results. The goal is to help an agent recognize stale or out-of-scope actions and avoid declaring a task finished before the result is actually saved. It is intended for researchers and developers exploring agent reliability; it is not a production desktop agent or a general-purpose model.

![Time Stone research preview illustration](images/time-stone-preview.jpg)

This repository includes an offline controller and fixture, a score replay, and research summaries. The controller's Freefall-shaped and Hermes-shaped observations demonstrate a shared contract; the separate integration entry points expose narrow, read-only verification and inspection planning to Freefall's structured decider and Hermes MCP. They do not provide unrestricted desktop control. The interactive studies used additional private runners, pinned clients and external models that are not included here.

## Get started

Python 3.11 or later is required. From a checkout, run the controller directly without installing dependencies:

```sh
cd controller
PYTHONPATH=src python3 -m time_stone_preview.demo --adapter freefall
PYTHONPATH=src python3 -m time_stone_preview.demo --adapter hermes
PYTHONPATH=src python3 -m unittest discover -s tests -v
```

The full test suite also exercises optional media verification when trusted FFmpeg and FFprobe binaries are configured; otherwise those tests skip. The examples create a disposable SQLite fixture and exercise scope, stale observations and completion readback. The [read-only rc5 GitHub prerelease](https://github.com/chris-lee-mc/time-stone-research-preview/releases/tag/controller-v0.1.0rc5) includes the tested wheel and source. See [installation and rollback](releases/controller-v0.1.0rc5/INSTALL.md) and the [dry-run qualification summary](releases/controller-v0.1.0rc5/QUALIFICATION.md).

From the repository root, `python3 replay.py` recalculates the previously published P28 aggregate scores and checks a fictional desk-task fixture. `shasum -a 256 -c SHA256SUMS` checks the listed replay files and this README.

## What we measured

These are synthetic, authored tasks using scoped menus and independent checks of saved outputs; they are not a measure of unrestricted computer use. Freefall and Hermes are two client episodes per workflow, not independent workflow families.

| Study | Result | Interpretation |
| --- | --- | --- |
| Matched real-app shadow pilot, four Mac and Linux workflow families | Stock Qwen 5/8; worksheet 6/8; full Time Stone 6/8 | The structured worksheet gained one episode over stock; the controller added no completion gain in this small pilot. |
| Real-app shadow subset, hosted Gemini 4 Hydrogen | Gemini worksheet 0/4; Qwen stock 2/4, worksheet and full 3/4 each | Different transports and budgets make this descriptive only. |
| Native Rust, CAD and Blender menu-mediated retest | Qwen stock, worksheet and Time Stone each 24/24; Nemotron Decision worksheet and Time Stone each 24/24 | Both arms reached the ceiling; this does not establish a controller improvement. |
| Same panel, Nemotron Diffusion after response-transport repair | Worksheet 11/24; Time Stone 12/24 | One additional paired delivery was verified; several artifacts lacked a valid completion response. |

The Mac and Linux shadow used native AppKit/PDFKit and Linux Xfce applications with synthetic fixtures; client workers ran on macOS. The Rust, CAD and Blender panel used local macOS fixtures and menu choices, with independent durable artifact checks. Models and transports differ: Qwen was multimodal, whereas the Nemotron tests used text. The studies are small and do not establish production reliability or cross-platform support. [Results and methods](RESULTS.md) gives counts, controls and source references. The earlier [P28 methods](METHODS.md) and [aggregate data](evidence/p28.json) remain available.

## How the integration works

1. A trusted host enrolls an artifact and issues a receiver-specific grant in a local authority.
2. The Hermes MCP stdio server exposes `verify` and `plan_resume`. The latter is advisory and returns `executed: false`.
3. A loopback-only Freefall structured-decider bridge answers two narrowly defined inspection questions for a fixed grant. It is not a general model endpoint.
4. Actual inspection, if separately invoked by a trusted host, consumes the grant and records a receipt. The client-facing planning operations do neither.

The host remains responsible for identity, scope, freshness and independent readback. See [integration instructions](controller/README.md#verify-and-plan-inspection-only-resume), [source provenance](controller/PROVENANCE.md), and [model card](controller/MODEL_CARD.md). The controller carries its [MIT license](controller/LICENSE).

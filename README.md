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

## Rust host-first prerelease and LibreOffice Calc

The [Rust host-first prerelease](https://github.com/chris-lee-mc/time-stone-research-preview/releases/tag/controller-v0.1.0rc5-rust.host-first.1) includes native macOS arm64 and Linux x86-64 packages. The Rust router and warm Clef 2 connector are opt-in for dry-run workflows. Use the [install and rollback guide](https://github.com/chris-lee-mc/time-stone-research-preview/releases/download/controller-v0.1.0rc5-rust.host-first.1/INSTALL.md) to try the preview.

The exact published binaries passed a matched LibreOffice Calc workflow through Freefall and Hermes. The test used Calc 26.8.4.1 on Apple silicon macOS and native Calc with X11 in an offline x86-64 Linux guest. The Linux clients used the Mac inference server through a private bridge. Each model ran three cases for each client and platform.

| Calc dry-run outcome | Stock Qwen | Warm Clef 2 |
| --- | ---: | ---: |
| Verified deliveries | 12/12 | 12/12 |
| Verified rollbacks on unchanged workbooks | 8/8 | 8/8 |
| Rollback refusals that preserved an intervening edit | 4/4 | 4/4 |

Calc saved the approved quantity, recalculated the linked total, and reopened the saved workbook before Time Stone marked delivery verified. An independent audit reopened 72 ODS snapshots. Both providers used the same warm Qwen base on Sushi `0cd8e329`, and the Rust host kept authority over delivery and rollback. The result covers disposable workbooks and fixed Calc operations. [Calc qualification](https://github.com/chris-lee-mc/time-stone-research-preview/releases/download/controller-v0.1.0rc5-rust.host-first.1/CALC-QUALIFICATION.md)

## Depth-based look-ahead

In the research planner, each level of depth is one modeled subgoal, such as preparing a migration, running a compatibility check, or exporting a scene. A depth of six lets the planner forecast up to six subgoals ahead from the current state. When the host can reliably model alternative outcomes, the planner can compare the routes those outcomes leave open, including whether there is enough budget to finish and verify the result. At each decision in the live experiments, the planner selects one next action from a bounded menu. The host checks and runs that action, reads back the actual result, and supplies the new state for replanning.

- **Deeper search helped when the consequence appeared several steps later.** In a Rust and Blender diagnostic, depth six improved both the opening choice and verified completion in 8 of 12 synthetic cases compared with depths one through three. The planner chose each route in the model before it was replayed with the native tools. In seven of those eight cases, the score for unfinished routes lacked compatibility information until the goal check. When a follow-up supplied that information early, all four depths scored 10/10 on both measures in the tested subset. In a recoverable Rust case in the original panel, depth six chose a five-step direct migration and the shallower routes missed the repair needed after their opening.
- **Good early evidence often made depth unnecessary.** In six bounded Rust and Blender workflows run through Freefall and Hermes, every tested depth reached 12/12 verified completions with the same routes. Depth six evaluated 1,540 modeled successors across the panel, compared with 124 at depth one. In a separate Blender panel, scoring whether required delivery and inspection could fit the remaining budget raised full deliveries from 2/16 to 8/16, with all four depths tied afterward. Runs with a correct saved project and export fell from 14/16 to 8/16.
- **Which futures the planner considers can matter more than how far it looks.** In one SQLite transfer pilot with a late contract read and a tight action budget, a depth-six forecast of only the most likely outcome completed 2/4 episodes. Checking both outcomes exhaustively or at the consequential decision completed 4/4, as did a structured depth-one rule using the known repair costs. All arms completed 4/4 when the read came earlier or one more action was allowed.

The depth experiments used a private runner with authored workflows, scoped action menus and independent checks of native artifacts. Freefall and Hermes carried decisions from the same deterministic planner in the client experiments. The public integration provides read-only verification and advisory inspection planning.

## What we measured

These are synthetic, authored tasks using scoped menus and independent checks of saved outputs; they are not a measure of unrestricted computer use. Freefall and Hermes are two client episodes per workflow, not independent workflow families.

| Study | Result | Interpretation |
| --- | --- | --- |
| Matched real-app shadow pilot, four Mac and Linux workflow families | Stock Qwen 5/8; worksheet 6/8; full Time Stone 6/8 | The structured worksheet gained one episode over stock; the controller added no completion gain in this small pilot. |
| Real-app shadow subset, hosted Gemini 4 Hydrogen | Gemini worksheet 0/4; Qwen stock 2/4, worksheet and full 3/4 each | Different transports and budgets make this descriptive only. |
| Native Rust, CAD and Blender menu-mediated retest | Qwen stock, worksheet and Time Stone each 24/24; Nemotron Decision worksheet and Time Stone each 24/24 | Both arms reached the ceiling; this does not establish a controller improvement. |
| Same panel, Nemotron Diffusion after response-transport repair | Worksheet 11/24; Time Stone 12/24 | One additional paired delivery was verified; several artifacts lacked a valid completion response. |
| Checkpoint router after export fix, through Freefall and Hermes | One-pass-only 4/16; Time Stone router 8/16; always-thinking 8/16 | The router used 26 thinking calls versus 112. It saved four additional correct artifacts that stopped at receipt sealing. [Method, hardware, and timings](RESULTS.md#export-readiness-retest-2026-12-27) |

The Mac and Linux shadow used native AppKit/PDFKit and Linux Xfce applications with synthetic fixtures; client workers ran on macOS. The Rust, CAD and Blender panel used local macOS fixtures and menu choices, with independent durable artifact checks. Models and transports differ: Qwen was multimodal, whereas the Nemotron tests used text. The studies are small and do not establish production reliability or cross-platform support. [Results and methods](RESULTS.md) gives counts, controls and source references. The earlier [P28 methods](METHODS.md) and [aggregate data](evidence/p28.json) remain available.

## How the integration works

1. A trusted host enrolls an artifact and issues a receiver-specific grant in a local authority.
2. The Hermes MCP stdio server exposes `verify` and `plan_resume`. The latter is advisory and returns `executed: false`.
3. A loopback-only Freefall structured-decider bridge answers two narrowly defined inspection questions for a fixed grant. It is not a general model endpoint.
4. Actual inspection, if separately invoked by a trusted host, consumes the grant and records a receipt. The client-facing planning operations do neither.

The host remains responsible for identity, scope, freshness and independent readback. See [integration instructions](controller/README.md#verify-and-plan-inspection-only-resume), [source provenance](controller/PROVENANCE.md), and [model card](controller/MODEL_CARD.md). The controller carries its [MIT license](controller/LICENSE).

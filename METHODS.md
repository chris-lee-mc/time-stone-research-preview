# Study methods

## P28 interactive comparison

Four synthetic tasks were exercised in real desktop applications. The two controller conditions used the same pinned Qwen release, STQ quantization, starting fixture, per-task context and action limits, enumerated action menu, dispatch guard and post-close audit. Context limits were 49,152 tokens for timecard, 32,768 for jury and permissions, and 65,536 for PDFKit. The same two client implementations exercised each condition. A workflow family counted as verified when both client episodes passed inspection of the durable result after the application closed.

The conditions compared a prompt-minimal control with the Time Stone prompt and controller. This measures the combined configuration. On the timecard task, both control episodes proposed selecting 330 minutes when the verified net value was 300. Both proposals stopped before dispatch. With the Time Stone arithmetic context, both clients completed with verified receipts. In PDFKit, the controls ended in ASK and LIMIT, and both Time Stone episodes produced verified artifacts.

Visible opening text matched in the interactive runs. Only PDFKit had pixel-identical opening rasters between conditions. In the independent shared-canonical opening replay, all systems received the same selected screenshot per workflow, with the applicable prompt for their condition.

| Interactive Qwen measure | Prompt-minimal | Time Stone |
| --- | ---: | ---: |
| Calls | 176 | 238 |
| Input tokens | 7,370,659 | 5,559,241 |
| Output tokens | 2,150 | 2,255 |
| Recorded inference seconds | 168.5 | 233.9 |
| Guard-stop terminal episodes | 2 | 0 |
| Premature DONE proposals rejected | 0 | 1 |
| False DONE completions | 0 | 0 |
| Invalid model responses | 0 | 0 |
| Dispatches outside the action menu | 0 | 0 |

The premature Time Stone DONE proposal was rejected and the episode recovered to verified completion. The recorded inference times are for model calls. Monetary cost was unavailable.

## Fixed-observation decision reference

The primary decision reference used one byte-identical canonical screenshot per workflow across both conditions, and the exact prompt for each condition. Jury and permissions each had identical prompts across conditions, producing two repeated pairs among the eight rows. Each system contributed six unique inferences. Qwen used a 65,536-token context, a 96-token output cap, a temperature of zero and thinking disabled. Gemini 4 Hydrogen High used hosted plan mode with a one-image allowlist. The private scorer checked the prompt and image identities and validated all eight responses per model. Exact choice agreement was 7/8 condition rows. The timecard had an independently verified arithmetic answer. Agreement on other tasks describes the choices made.

A separate diagnostic sampled five PDFKit states with pixel-identical observations across conditions. Hydrogen agreed with Qwen on 3/5 prompt-minimal decisions and 5/5 Time Stone decisions. These are five states in one workflow. An earlier single-opening diagnostic used each interactive arm's own opening observation and is distinct from the shared-canonical comparison. Multi-frame batches exposed later frames in the same request and were excluded.

Gemini proposals were never sent to the application dispatcher. Hosted plan-call latency and local inference time cover different operating conditions.

## What the sample supports

The four families support a descriptive comparison. The clients are repeated checks of the same tasks, the condition order was fixed, and platform and task differ together. The timecard replay holds the screenshot and Qwen model fixed while changing the prompt, supporting a prompt-context contribution to that specific choice. It cannot isolate the rest of the controller or establish the effect on other tasks. The zero observed false completions and out-of-menu dispatches describe these episodes only.

## Separate private R2 qualification

R2 used a different wheel and evaluated an installed macOS ARM64 scope and session package. Its private record reports 54 scope checks, 38 simulated sessions, two live-mode refusals and five application settings cases. Its browser pilot recorded 54 DOM and 57 headed cases. R2 reported offline dependency resolution for Linux and Windows, with runtime execution on those platforms pending in that qualification. P28's Linux desktop episodes measure a different candidate and purpose. This preview reports P28 outcomes and does not confer R2 or production release qualification.

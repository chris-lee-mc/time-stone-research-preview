# Research results and scope

## Matched real-application shadow pilot (2026-12-25)

Four authored workflow families were run through pinned Freefall and Hermes transports with the same local Qwen pack (`beamster/Qwen4-35B-A3B-Sushi-STQ-4bpw`, revision `93fefae4e57761f7e94aba4ad495b13886a3b794`). Each family contributed two client episodes per arm. Stock, structured worksheet and full Time Stone verified 5/8, 6/8 and 6/8 episodes respectively. The worksheet and full arm took the same actions and had the same outcomes in every pair. The full arm therefore showed no incremental completion gain in this pilot.

The macOS workflows used native AppKit/PDFKit on synthetic handoff and proof fixtures. The Linux workflows used Thunar and XTerm in an offline Alpine ARM64 QEMU guest; both client workers ran on macOS. Saved files were reopened or compared independently. Actions came from a scoped menu, with a fresh observation at each turn. The study did not test unrestricted desktop control or Linux-native client execution. Source: internal study `time-stone-shadow-20261225/README.md`, Qwen audit and parity audit. Raw traces and fixtures are not published here.

On a separately scored two-family subset (four client episodes), hosted Gemini 4 Hydrogen with the worksheet verified 0/4; local Qwen verified 2/4 stock and 3/4 with either worksheet or full Time Stone. Gemini used a hosted CLI, a different image encoding boundary and deadline. This is a descriptive subset, not a controlled model ranking.

## Native artifact response retest (2026-12-26)

A sealed panel used synthetic Rust, CAD and Blender workflows on local macOS fixtures. Each condition had 12 Freefall and 12 Hermes client episodes. A verified delivery required a durable artifact and a valid DONE. The Freefall response prompt was repaired after baseline failures; this is a retest on the same sealed workflows, not a held-out evaluation.

| Configuration | Freefall | Hermes | Verified DONE |
| --- | ---: | ---: | ---: |
| Qwen stock | 12/12 | 12/12 | 24/24 |
| Qwen worksheet | 12/12 | 12/12 | 24/24 |
| Qwen Time Stone | 12/12 | 12/12 | 24/24 |
| Nemotron Decision worksheet | 12/12 | 12/12 | 24/24 |
| Nemotron Decision Time Stone | 12/12 | 12/12 | 24/24 |
| Nemotron Diffusion worksheet, initial bridge | 4/12 | 0/12 | 4/24 |
| Nemotron Diffusion Time Stone, initial bridge | 5/12 | 0/12 | 5/24 |
| Nemotron Diffusion worksheet, terminator fix | 4/12 | 7/12 | 11/24 |
| Nemotron Diffusion Time Stone, terminator fix | 5/12 | 7/12 | 12/24 |

The Nemotron conditions shared the worksheet; Time Stone added bounded action vetoes and durable completion checks. The repaired Diffusion bridge removed a trailing response marker only for an otherwise exact legal choice or terminal response. Nine correct artifacts in each repaired Diffusion arm were saved without valid DONE. The net completion difference is one paired workflow, not a general performance estimate. Decision revision `23d5cfcfa6df559b92b1d4be81c7d980055f829e`; Diffusion revision `16c67f0560b912e93e0cabb6e0c4f5c3086d95fc`. Both ran locally in BF16 with text; Qwen used a multimodal transport. The panel seal SHA-256 was `9bb5b92fe337f59bdba0122437bb72486f3969824a7eb40782c6f230f5b206f2`. Source: internal `time-stone-native-cohort-20261226/RESPONSE-RETEST.md` and corresponding audit and evidence manifests. The underlying private panels and raw evidence are not distributed.

## Package qualification

An rc4 candidate wheel, SHA-256 `77220f71e39ea0c47581f94959796cb75fec611d7156e2989a047f63af325eab`, passed 32 installed tests on macOS arm64 with Python 3.12, 3.13 and 3.14 and in an offline x86-64 Linux guest with Python 3.12. Its media decoder cap fixed seven Linux failures in the preceding rc3 candidate. Freefall and Hermes guest probes accepted four positive and refused 26 negative cases per client, without creating claims or receipts. Windows and Linux Python 3.13/3.14 were not established by this qualification. Source: internal `time-stone-roadmap-implementation-20261226/RESULTS.md`. The wheel itself is not a new release in this repository; this source update should not be presumed byte-identical to that wheel.

## Fresh late-evidence native panel (2026-12-26)

Nine new synthetic native artifact workflows (three Rust, three parametric CAD in Blender and three Blender authoring) were run with Freefall and Hermes. A detached check inspected the artifact and handoff; each episode was limited to eight actions and 12 calls. These are menu-mediated, headless macOS dry runs, The first Qwen and Decision conditions used shared text observations; the later Qwen diagnostic used visual observations.

| Model and condition | Verified completion |
| --- | ---: |
| Qwen worksheet | 6/18 |
| Qwen Time Stone | 6/18 |
| Qwen visual diagnostic worksheet | 15/18 |
| Qwen visual diagnostic Time Stone | 15/18 |
| Nemotron Decision worksheet | 16/18 |
| Nemotron Decision Time Stone | 16/18 |

For Qwen, correct artifacts increased from 7/18 to 8/18: Time Stone vetoed a stale Rust index plan and recovered the correct artifact, but the action limit prevented the handoff manifest, so it did not count as a completion. Decision asked at the opening of the same Rust parcel-index case in both clients and both conditions. Source: internal `time-stone-native-replan-20261226` audited run. The Qwen visual condition was added after text-only response stops, as a transport diagnostic. Both visual arms produced 16/18 correct artifacts with valid manifests, but one Hermes episode asked after saving a correct artifact and manifest instead of returning valid DONE. All 108 episodes used seal SHA-256 `54b34b55b30f357cf3f544bda30ec6c0f2491a194ff38c0c2dddd3468e24c14a` and recorded zero swap growth. This is a small panel with two client episodes per family; results do not establish unrestricted desktop capability.

## Application-derived checkpoint routing

The Time Stone router verified **8/16** handoffs, compared with **4/16** for thinking-off-only Qwen and **6/16** for always-thinking Qwen. It used 26 thinking calls compared with 104, a 75% reduction in the initial study. Both Freefall and Hermes independently reproduced the same completion counts.

| Qwen 4 35B-A3B Q4_K_M policy | Freefall | Hermes | Verified DONE | Thinking calls | Median wall time on verified episodes | Model seconds per verified DONE |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Thinking off only | 2/8 | 2/8 | 4/16 | 0 | 7.00 s | 6.14 s |
| Time Stone router | 4/8 | 4/8 | 8/16 | 26 | 13.09 s | 29.71 s |
| Thinking on every call | 3/8 | 3/8 | 6/16 | 104 | 24.03 s | 73.34 s |

Model time per verified DONE includes inference on failed or held episodes. Wall time includes native inspection, recovery and grading. On the four jointly verified router versus always-thinking episodes the median paired wall time was 42.3% lower with routing. Router won four pairs, lost two, and tied ten. Against one-pass it won eight and lost four, with four shared failures and no joint successes. One-pass was cheaper on its own completions. It held in eight openings and four restore stages. Always-thinking produced two further correct artifacts without receipts. Those did not count as delivered.

The host read actual checkpoints and recovery sources in SQLite, Git, Blender and FFmpeg. It computed six fixed workflow operations plus one restore for each required component absent from the native checkpoint and present in the donor. The restore operations attached a SQLite table, fetched a local Git ref, appended a Blender object, or remuxed a silent video stream, and each was independently read back. All 16 native route and outcome witnesses matched the computed reachability. Changing native inventory under the same checkpoint label changed the certificate on all four controls. Both possible approvals used identical opening observations. The realized approval remained hidden until the checkpoint was committed and the approval was read.

The live router used a certificate to redirect four valid fast proposals and skipped the opening thinking call on those four episodes. It escalated the other twelve openings. Eight fast openings returned HOLD despite an available certificate, and four openings lacked a certificate covering both approvals. Four fallback thinking choices agreed with the certificate and four chose a different checkpoint. Those fallback requests count as thinking calls. All eight router non-completions held at export. The result depends on the availability of trustworthy native facts and on the fast model returning an admissible action.

Median live router inventory time was under 1 ms for SQLite, 142 ms for Git, 1.95 s for Blender, and 53 ms for FFmpeg. All three arms read the same native state and computed the same costs. The common operation count is the fixture's public application contract. It does not estimate arbitrary GUI click counts. Four synthetic app workflows exercised both possible late approvals through both clients, producing 48 episodes with matched model, prompt budget, action budget and MTP. The timings were measured on a Mac Studio (Mac17,15) with Apple M5 Ultra, a 30-core CPU, a 64-core GPU, and 96 GB of unified memory, running macOS 27.2.1.

The run used pinned Qwen 4 35B-A3B Q4_K_M on llama.cpp b13368 with the same vision projector and MTP. Seal SHA-256 `5e0e19ce382710fe0ae108c5c56d81d08a5369379562a34b0dfa8ec3ac8dca88`. Independent audit SHA-256 `f5cb9680a09d9337534b76d51f5f119936b30c825296211e112e60a4cfd708fa`.

## Export readiness retest (2026-12-27)

The initial router run held at export in eight episodes. Four had a correct candidate and enough budget to export and seal its receipt. The export screen showed the working checkpoint's contents, which could differ from the measured candidate. The other four had one operation left and needed two. On four distinct recorded screens, replaying the original prompt reproduced every HOLD. Showing the measured candidate alone made Qwen select export even when the budget was insufficient. Supplying readiness and the remaining operation count yielded the intended choice on all four screens.

The shared export guard checks the approval, measured contents, current candidate bytes, destination availability and budget before dispatch. Eight fresh native controls covered a ready and a blocked case in each application. The guard rejected a modified SQLite candidate, insufficient Git budget, missing Blender geometry and an occupied FFmpeg destination. Both clients and both thinking modes passed all 32 model checks across those controls.

The three policies were rerun on the same four synthetic workflow families in SQLite, Git, Blender and FFmpeg. Each arm covered two late approvals and both clients, for 16 episodes per arm and 48 total. All arms used the same pinned Qwen 4 35B-A3B Q4_K_M, vision projector and MTP configuration on llama.cpp b13368, with seven native operations and 12 model calls per episode. One-pass calls had a 96-token output cap. Thinking calls had a 2,048-token output cap and a 1,536-token thinking limit. Opening prompts and screenshots matched the initial run for all 48 episodes.

| Policy | Freefall verified | Hermes verified | Verified handoffs | Correct exports without receipts | Thinking calls | Median wall time on verified episodes | Model seconds per verified handoff |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| One-pass only | 2/8 | 2/8 | 4/16 | 0 | 0 | 6.58 s | 6.00 s |
| Time Stone router | 4/8 | 4/8 | 8/16 | 4 | 26 | 12.58 s | 28.70 s |
| Always thinking | 4/8 | 4/8 | 8/16 | 6 | 112 | 24.50 s | 59.95 s |

All 30 eligible export decisions dispatched, and all six blocked decisions held. The independent audit reopened saved artifacts and checked receipts. The router saved the correct artifact in all four previously eligible HOLDs. Each stopped at receipt sealing, keeping verified handoffs at 8/16. All four previously budget-blocked router episodes still held before export.

The router made 77% fewer thinking calls than always-thinking Qwen. Each policy won two paired episodes. On the six episodes verified by both policies, the median paired wall time was 44.4% lower with routing. This timing comparison applies to that shared subset. Model seconds per verified handoff includes inference spent on all episodes in the arm. The panel contains four authored workflow families, with each late outcome repeated through two clients.

Timings were measured on a Mac Studio (Mac17,15) with Apple M5 Ultra, a 30-core CPU, a 64-core GPU, and 96 GB of unified memory, running macOS 27.2.1. The swap guard recorded zero growth.

Run seal SHA-256 `29389328930dba09de849fffe55ab67155848e99402a5ff362f2700adbee2996`. Independent audit SHA-256 `7c8e341edff29b458a56be4498beabf1aaa0a9065866006bc4b9fe6a7af3fe22`. Aggregate summary SHA-256 `79c9310986c6b18fc1c600279ed18eae92671fb268370259729e468c9a5df1f4`.

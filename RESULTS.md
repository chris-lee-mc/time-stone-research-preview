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

The Time Stone router verified **8/16** handoffs, compared with **4/16** for thinking-off-only Qwen and **6/16** for always-thinking Qwen. It used 26 thinking calls compared with 104, a 75% reduction. Both Freefall and Hermes independently reproduced the same completion counts.

| Qwen 4 35B-A3B Q4_K_M policy | Freefall | Hermes | Verified DONE | Thinking calls | Median wall time on verified episodes | Model seconds per verified DONE |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Thinking off only | 2/8 | 2/8 | 4/16 | 0 | 7.00 s | 6.14 s |
| Time Stone router | 4/8 | 4/8 | 8/16 | 26 | 13.09 s | 29.71 s |
| Thinking on every call | 3/8 | 3/8 | 6/16 | 104 | 24.03 s | 73.34 s |

Model time per verified DONE includes inference on failed or held episodes. Wall time includes native inspection, recovery and grading. On the four jointly verified router versus always-thinking episodes the median paired wall time was 42.3% lower with routing. Router won four pairs, lost two, and tied ten. Against one-pass it won eight and lost four, with four shared failures and no joint successes. One-pass was cheaper on its own completions. It held in eight openings and four restore stages. Always-thinking produced two further correct artifacts without receipts. Those did not count as delivered.

The host read actual checkpoints and recovery sources in SQLite, Git, Blender and FFmpeg. It computed six fixed workflow operations plus one restore for each required component absent from the native checkpoint and present in the donor. The restore operations attached a SQLite table, fetched a local Git ref, appended a Blender object, or remuxed a silent video stream, and each was independently read back. All 16 native route and outcome witnesses matched the computed reachability. Changing native inventory under the same checkpoint label changed the certificate on all four controls. Both possible approvals used identical opening observations. The realized approval remained hidden until the checkpoint was committed and the approval was read.

The live router used a certificate to redirect four valid fast proposals and skipped the opening thinking call on those four episodes. It escalated the other twelve openings. Eight fast openings returned HOLD despite an available certificate, and four openings lacked a certificate covering both approvals. Four fallback thinking choices agreed with the certificate and four chose a different checkpoint. Those fallback requests count as thinking calls. All eight router non-completions held at export. The result depends on the availability of trustworthy native facts and on the fast model returning an admissible action.

Median live router inventory time was under 1 ms for SQLite, 142 ms for Git, 1.95 s for Blender, and 53 ms for FFmpeg. All three arms read the same native state and computed the same costs. The common operation count is the fixture's public application contract. It does not estimate arbitrary GUI click counts. Four synthetic app workflows exercised both possible late approvals through both clients, producing 48 episodes with matched model, prompt budget, action budget and MTP. The exclusive MacEngine lease ran for 14 minutes 38 seconds with zero swap growth and at least 52% free memory.

The run used pinned Qwen 4 35B-A3B Q4_K_M on llama.cpp b13368 with the same vision projector and MTP. Seal SHA-256 `5e0e19ce382710fe0ae108c5c56d81d08a5369379562a34b0dfa8ec3ac8dca88`. Independent audit SHA-256 `f5cb9680a09d9337534b76d51f5f119936b30c825296211e112e60a4cfd708fa`.

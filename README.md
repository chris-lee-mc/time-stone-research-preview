# Time Stone research preview

**Try the offline controller.** Install the wheel from the [controller prerelease](https://github.com/chris-lee-mc/time-stone-research-preview/releases/tag/controller-v0.1.0rc1). The package runs the R3 scoped accessibility controller against a disposable SQLite fixture. It includes Freefall and Hermes observation examples and requires no model or desktop driver. See the [controller source and install guide](controller/README.md).

![Doctor Strange levitates with a glowing green Time Stone spell in a ruined interior](images/time-stone-preview.jpg)

## P28 benchmark preview

Time Stone combines task-specific decision context with a controller that checks proposed desktop actions before dispatch and verifies stored results after closing the application. This preview covers P28, a small matched comparison using the same pinned quantized Qwen model in two controller conditions.

| Synthetic workflow in a real application | OS | Prompt-minimal Qwen | Time Stone Qwen |
| --- | --- | ---: | ---: |
| Timecard | macOS | 0/2 | 2/2 |
| Jury shortlist | Linux | 2/2 | 2/2 |
| Permissions handoff | Linux | 2/2 | 2/2 |
| PDFKit release packet | macOS | 0/2 | 2/2 |
| **Verified client episodes** | | **4/8** | **8/8** |
| **Workflow families verified by both clients** | | **2/4** | **4/4** |

Each client episode had an independent post-close check of the stored result. The two clients repeated each workflow family, so the study covered four workflow families. The improvement occurred on the two macOS tasks. Both Linux tasks completed in both conditions. The prompt-minimal condition ran first in a fixed order, and three of the four opening screenshots differed at the pixel level despite matched opening visible text and fixtures.

On a shared canonical timecard screenshot, prompt-minimal Qwen selected 330 minutes. Time Stone-prompted Qwen and Gemini 4 Hydrogen each selected the correct 300 minutes. Gemini agreed with Qwen on 7/8 prompt-condition rows in the shared-image opening replay. Gemini made fixed-observation proposals only. Its workflow completion, safety and end-to-end latency remain unmeasured.

## Try the offline score replay

Run from the checkout root with Python 3.9 or later.

```sh
python3 replay.py
shasum -a 256 -c SHA256SUMS
```

The replay recalculates the aggregate episode scores and opening decision agreement. It also checks an original fictional desk-task fixture that includes a blocked dispatch, a confirmed completion and a completion claim contradicted by the reopened record. It runs on local JSON with the Python standard library. Re-running the original interactive trials would require the private study inputs.

[Study methods and limitations](METHODS.md) · [Aggregate evidence](evidence/p28.json) · [Provenance and package scope](PROVENANCE.md)

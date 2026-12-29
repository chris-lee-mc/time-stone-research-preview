# Time Stone Rust host-first dry-run qualification

`controller-v0.1.0rc5-rust.host-first.1` ships the exact native CI binaries tested on macOS arm64 and Linux x86-64. The controller source is pinned to `380386410f4cee03bdba031da5721495d4f6e2f3`, with Git controller tree `0abd638603412576c2a611e43d9b902bb23da674`. The source archive accompanies both binary archives. Native CI passed formatting, strict Clippy, 55 Rust tests per platform, and release-binary probes for the default-off and dry-run gates.

| Platform | Install lifecycle probes | Verified Layout deliveries | Verified document rollbacks | Rollbacks refused after an edit |
| --- | ---: | ---: | ---: | ---: |
| macOS arm64 | 10/10 | 12/12 | 8/8 | 4/4 |
| Linux x86-64 guest | 10/10 | 12/12 | 8/8 | 4/4 |
| Total | 20/20 | 24/24 | 16/16 | 8/8 |

Freefall and Hermes each exercised clean installation, upgrade from the published Rust rc5 prerelease, and package rollback. Revoked grants stayed revoked after rollback. The inspection probes produced zero claims and receipts. The separate Layout workflow used disposable documents. The audit independently reopened 48 SQLite snapshots and verified the saved state, revisions, fingerprints, and delivery or rollback receipts. All eight conflict cases preserved the intervening edit.

The Layout panel used stock Qwen and optional warm Clef 2 on one resident Qwen 4 STQ-4bpw base at revision `93fefae4e57761f7e94aba4ad495b13886a3b794`. Sushi was pinned to `0cd8e3291c223a623cf7381ae9d96f4077924464e22c99ecce5b588c9ea1fa09`. Stock chat used fixed-depth two MTP. The Linux clients and X11 fixture ran in an offline guest, with a private inference bridge to the Mac serving process. The Mac was a Mac Studio with Apple M5 Ultra, 30 CPU cores, 64 GPU cores, 96 GB unified memory, and macOS 27.2.1. The guarded run took 10m 21s, with zero swap growth and at least 60% free memory.

The qualification covers bounded, disposable Layout execution in dry-run mode. The Rust router and Clef connector require explicit opt-in. Clef proposes action IDs from the allowed menu, and the host independently admits and verifies actions. The compatible Sushi runtime and the model and adapter assets are provisioned separately.

The final run followed a test-relay correction for Sushi token metadata and an X11 readiness check for the Linux fixture. The archive bytes stayed the same throughout the retests. See `qualification.json` for the exact binary checksums, test summary, and provider pins. See `INSTALL.md` for instructions to install or roll back while retaining the authority state.

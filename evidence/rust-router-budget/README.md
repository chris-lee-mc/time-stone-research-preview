# Rust Time Stone delivery-budget qualification

Candidate `664a15c4e29623c0915adce5d5fb5225cc024c87` was compared with the exact published macOS and Linux routers from `controller-v0.1.0rc5-rust.host-first.1`. The test verified the release archives and the binaries inside them against their published SHA-256 values. [Release](https://github.com/chris-lee-mc/time-stone-research-preview/releases/tag/controller-v0.1.0rc5-rust.host-first.1) · [Pinned results](qualification-summary.json)

## Results

| Platform and client | Matched pairs | Published deliveries | Candidate deliveries | Published unnecessary reads | Candidate unnecessary reads |
| --- | ---: | ---: | ---: | ---: | ---: |
| macOS arm64, Freefall | 8 | 4 | 4 | 4 | 0 |
| macOS arm64, Hermes | 8 | 4 | 4 | 4 | 0 |
| Linux x86-64 guest, Freefall | 8 | 4 | 4 | 4 | 0 |
| Linux x86-64 guest, Hermes | 8 | 4 | 4 | 4 | 0 |
| **Total** | **32** | **16** | **16** | **16** | **0** |

Each platform and client used newly seeded SQLite inventory extracts and ZIP delivery packages. Both arms copied the same pristine inputs, received equal initial observations and used the same slot budget. Execution order was balanced. Early-read cases started with five or six slots. Late-read cases started with four or five. The shorter cases could not reach delivery even after reading the approval. The published router spent one read and then held in each such case. The candidate held immediately. Neither arm wrote an artifact in those cases.

Every exact-budget case produced a matching artifact and receipt across both arms. The harness reopened each SQLite database or ZIP package and verified the payload and artifact hash. A separate audit reopened the retained Mac files and recomputed the Mac and Linux receipt hashes. Re-admission refused stale revisions and the other receiver in every dispatch check. The offline Rust suite passed 59 tests with one subprocess helper marked ignored and exercised by the crash test.

Freefall used its pinned structured decider and a local scripted response. Hermes used its pinned MCP registry and one-call test consent. Automatic MCP negotiation failed before scoring in the first Linux setup. The matched runs used the explicit legacy handshake on both platforms. The Linux VM had no network interface beyond loopback. Router flags were set to explicit opt-in and dry-run. The test used zero model calls and scoped all writes to disposable artifacts. Live Chrome qualification remains deferred.

## Reproduce

Use separate environments with the Freefall and Hermes dependencies for the source revisions in `qualification-summary.json`. Supply verified router binaries for the host architecture and a JSON file containing the two `client_pins` entries. Run the harness with the Hermes Python environment and pass Freefall’s interpreter separately.

```sh
hermes-python -IB controller/tools/qualify_host_router_budget.py --dry-run \
  /absolute/path/to/new-output-dir /absolute/path/to/published-router \
  /absolute/path/to/candidate-router /absolute/path/to/freefall-source \
  /absolute/path/to/freefall-python /absolute/path/to/hermes-source \
  /absolute/path/to/client-pins.json
```

[Qualification harness](../../controller/tools/qualify_host_router_budget.py)

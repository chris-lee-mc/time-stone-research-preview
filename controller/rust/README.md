# Time Stone controller in Rust

This crate ports the rc5 offline controller and inspection authority. It uses
the same SQLite authority versions, grant manifests, artifact files, and receipt
hashes as the Python controller. The inspection and enrollment commands share
one authority with the MCP, advisory HTTP, and mutual-TLS adapters.

## Build and run

From the repository root, use Rust 1.89 or newer and a native C compiler for
bundled SQLite and the Unix TLS provider.

```sh
cargo build --manifest-path controller/rust/Cargo.toml --release --locked
cargo test --manifest-path controller/rust/Cargo.toml --locked
cargo install --path controller/rust --locked
```

The crate installs seven entry points.

| Command | Function |
| --- | --- |
| `time-stone-preview` | Run the synthetic R3 settings scenarios with the Freefall or Hermes AX adapter. |
| `time-stone-inspection` | Seed disposable SQLite or media examples, verify snapshots, and plan dry-run resume. |
| `time-stone-enrollment` | Manage local operator-provisioned credentials. |
| `time-stone-verify-mcp` | Serve Hermes Verify and dry-run planning over MCP stdio. |
| `time-stone-verify-decider` | Serve the fixed-grant Freefall structured-decider bridge on IPv4 loopback. |
| `time-stone-freefall-inspection` | Open a protected Freefall client session on a short-lived bridge. |
| `time-stone-remote-inspection` | Operate an mTLS authority or connect its Freefall and Hermes clients. |

The offline preview uses a disposable fixture. Inspection and enrollment
require Unix and a trusted local POSIX filesystem, including for a broker's
private authority directory. The local setup and mutual-TLS setup use the rc5
commands and flags. See [local enrollment](../ENROLLMENT.md) and
[remote identity](../REMOTE_IDENTITY.md).

```sh
work=$(cd "$(mktemp -d)" && pwd -P)
time-stone-inspection --authority-dir "$work/authority" seed-demo --receiver hermes
time-stone-inspection --authority-dir "$work/authority" verify --receiver hermes --grant-id GRANT_ID
time-stone-inspection --authority-dir "$work/authority" plan-resume --receiver hermes --grant-id GRANT_ID
time-stone-preview --adapter freefall --scenario all
```

Replace `GRANT_ID` with the fixture's reported grant ID. For the silent
wide-sidecar example, configure trusted absolute FFmpeg and FFprobe paths using
`TIME_STONE_FFMPEG` and `TIME_STONE_FFPROBE`, then use `seed-media-demo`.

## Host authority and client lifecycle

Give the authority operator a dedicated account and its own private directory.
Keep revoked or claimed state with the authority when switching versions. The
Rust and Python controllers can use the same rc5-format authority under the
same operator. Initializing another authority creates independent enrollment
and claim state. SQLite authority and artifact snapshots reject WAL and follow
the rc5 rollback-journal recovery rules.

Verify and plan calls only inspect a registered snapshot. The separate Rust
library operation `authority::consume` is for trusted host callers on legacy
fixture authorities. It durably claims an eligible grant before semantic
inspection. If inspection fails, the claim stays spent. Managed and remote
authorities expose only advisory operations.

The two Freefall session commands call the installed Freefall structured-decider
client. Use the interpreter that has that client installed, selected with
`--freefall-python /absolute/path/to/venv/bin/python`. The fixed default is
`/usr/bin/python3`. The Rust process owns the authority, transport, local
loopback session, and long-lived credentials. The small client helper receives
the private profile text and a temporary bridge credential through stdin. It
runs in a private home and working directory with an isolated environment.
Freefall still checks `FREEFALL_DECIDER` and `FREEFALL_DRY_RUN` overrides
against the dedicated profile. The helper validates the effective profile and
then asks the two advisory questions, each of which checks current authority
state.

A managed or remote verification keeps its SQLite read transaction open
through semantic verification so the authorization and pinned artifact are
checked together. Each media Verify or plan has one four-second budget shared
by FFprobe and FFmpeg. A request can fail sooner if its transport deadline
approaches. A slow tool run results in a refusal. The broker also bounds slow
TLS and HTTP reads within the connection's five-second deadline.
A concurrent rotation or revocation can wait for an in-flight read and can
report a busy authority if it reaches SQLite's 10-second limit. Retry the operator command after that read finishes and confirm the
result. While a private journal is present, read-only clients fail closed.
Use the matching recovery command if an interrupted write leaves that journal
behind.

For receipt interoperability tests, set `TIME_STONE_REFERENCE_PYTHON` to
an interpreter that can import the pinned rc5 Python controller. With the
configured FFmpeg and FFprobe binaries, the test compares canonical receipt
bytes and hashes in both directions for SQLite and silent-media snapshots.

The Rust mTLS broker and clients negotiate a fresh TLS 1.3 handshake for each
connection. Enrollment checks that the operator's PEM contains a currently
valid client leaf certificate. The broker still verifies certificate trust
and binds the verified peer's exact leaf fingerprint for every call.

## Opt-in host-first dry-run evaluator

Build the `time-stone-host-router` binary for the private disposable study profile. It requires both `--enable-host-first` and `--dry-run`. The trusted host sends one JSON request on stdin. The `route` request classifies an observed phase and returns a route mode, reason, and admissible action IDs. The `admit` request recomputes the route from an independently refreshed observation and checks the exact proposed action. A changed observation or out-of-route action is refused.

An early approval read uses the same slot as the later approval read already included in the checkpoint cost. The router offers that read only if at least one possible approval still has an offered checkpoint within budget. A late approval read requires at least five steps for the read, build, measurement, export, and receipt. Checkpoint costs must be positive when supplied, and restore action IDs must be unique.

The published and revised routers were compared on 32 matched disposable workflow pairs through Freefall and Hermes on macOS and Linux. [Delivery-budget qualification](../../evidence/rust-router-budget/README.md)

The evaluator takes no paths or credentials and performs no application mutations. The host obtains the application evidence and owns the locked check and dispatch, action budget, independent artifact verification, and durable receipt. The disposable harness feeds selected model IDs through the pinned Freefall and Hermes client transports. Keep the evaluator private to the host. Do not expose it to a model as a general-purpose tool.

The disposable Calc approval profile uses the opt-in `resolve_calc_approval` request. The trusted host supplies the scope enrolled for the read, the scope observed at the read, and up to eight rows from the fixed `Approvals` range. The scope binds the receiver, workbook, saved revision, order and line. Exactly one active row for that order and line resolves the approved literal quantity. The profile maps 12 and 18 to its two existing checkpoint IDs. A missing, duplicate, unsupported or stale approval holds.

The host budgets one scoped approval read, constructs the post-read route from the returned approval, and uses `admit` on refreshed state before dispatch. The adapter must pass formulas and noninteger quantities as unavailable. The resolver does not accept an OCR result or model answer as native evidence. The host independently verifies and receipts each saved delivery before it offers a rollback.

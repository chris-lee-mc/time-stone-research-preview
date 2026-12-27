# Read-only Time Stone rc5 qualification

This prerelease includes the tested `0.1.0rc5+identity.2` wheel. The controller code is from commit `65f47fcb1f0f87650b5d1bdda79859537480ab57`. The wheel SHA-256 is `4111dfd229c055d63323705b566a26977f694dcec816b188bbf5460cfaa6ed4b`. Its installed Python modules match the source archive.

| Check | Result |
| --- | --- |
| Installed package suite on native Mac arm64 | 47 tests passed |
| Exact-wheel Freefall and Hermes integration | Both clients passed on hosted macOS 15 arm64 and Ubuntu 24.04 x86-64 |
| Enrollment, rotation, revocation and broker restart | Both hosted jobs passed. Each broker and its two clients ran under three separate OS accounts |
| Bidirectional TCP/TLS | Both clients passed with native macOS hosting the broker and with a separately booted Linux QEMU guest hosting the broker. Both OS endpoints ran on one physical Mac |
| Offline Mac package lifecycle | Fresh rc5 install, rc1-to-rc5 upgrade, and rollback to rc1 passed |

On both hosted systems, each client was denied access to the other client's private key and to the broker authority files. The broker refused unauthenticated clients, untrusted certificate issuers and legacy authorities. The client rejected a mismatched broker hostname. In the bidirectional run, both clients accepted enrolled identities and active replacements after restart. Retired and revoked identities stayed refused. Client calls left authority files unchanged during the probes. All checks ran in dry-run mode with zero inspection claims or receipts.

Hosted integration pinned [Freefall](https://github.com/walidboulanouar/freefall/tree/58036f2a533be71d8ed27b0179b8b2abb2c1945e) and [Hermes Agent](https://github.com/NousResearch/hermes-agent/tree/03425d7634dfdbb7975386bcf4d44bbd205a4d08) and used their structured-decider and MCP adapter paths. Hermes consent responses were simulated. The bidirectional run used separate client snapshots from an earlier local qualification. All fixtures used disposable data and credentials.

## Release boundary

The qualification covers saved-artifact verification and advisory inspection planning on macOS and Linux. Two-physical-machine deployment, isolation between processes that share one OS account, authority-volume rollback, Windows inspection authority and live desktop actions are outside this qualification. The original offline demo has a separate platform scope.

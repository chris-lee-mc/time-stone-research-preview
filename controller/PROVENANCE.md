# Source and artifact provenance

| R3 input | SHA-256 |
| --- | --- |
| `freefall-0.3.1-3stone-py3-none-any.whl` | `6f09647d8af100bd0ce2f59aad6d85094ef63ee937447447a3be3c998e9c9b7a` |
| R3 source archive | `780168ecc5e4352b12ba034d73ca82f2e4c602928d517a063d76b2554e8b66a5` |

[R3-FILES.json](R3-FILES.json) maps each copied file to its member name and its original and exported hashes. [The importer](tools/import_r3.py) uses an explicit allowlist. Relative imports allow the runtime subset to keep the R3 bytes under the new `time_stone_preview` namespace. The minimal config retains only the R3 names needed by its error redactor. The fit script and the completion contract test change their imports to the new namespace. The adapter projections, fixture CLI, and packaging tests are new.

The upstream MIT notice travels in [LICENSE](LICENSE) and in the wheel. [Freefall](https://github.com/walidboulanouar/freefall) provided the source interfaces and package base. This repository is prepared for release review. The rights and notices for the exact combined distribution, including the new preview files, are a separate publication decision.

If you have both exact R3 archives, verify the source export from this checkout:

```sh
python tools/import_r3.py --check --wheel /path/to/r3.whl --source /path/to/r3-source.tar
```

The installable slice contains R3 AX settings, host enrollment, one-use conditional apply and completion checks. The native point provider, the full Freefall desktop client, the installed Hermes plugin, historical research logs and unrelated checkpoint experiments belong to separate artifacts.

## Inspection integration source update

The inspection authority, CLI, Freefall structured-decider bridge, Hermes MCP stdio bridge, media fixture verifier and their tests were developed as an extension of the offline preview. The media verifier includes the rc4 padded-pixel cap. The two qualification scripts exercise pinned external clients when separately available; those clients and the original private study artifacts are not included. The rc4 candidate wheel and platform qualification are described in [the research results](../RESULTS.md); this checkout is a source update and is not asserted to be byte-identical to that wheel.

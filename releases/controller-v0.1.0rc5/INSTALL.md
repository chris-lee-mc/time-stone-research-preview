# Install and roll back the read-only Time Stone rc5 preview

This GitHub prerelease ships Time Stone `0.1.0rc5+identity.2`. It exposes artifact Verify and dry-run inspection planning through Freefall's structured decider and the Hermes MCP profile. Start with disposable data and isolated client profiles. The wheel has no Python runtime dependencies of its own. Freefall and Hermes use their existing client environments.

## Install

Use Python 3.11 or later on macOS or Linux. The inspection authority requires an owner-controlled POSIX filesystem and Python's SQLite deserialize support. The mutual TLS path also requires TLS 1.3.

Download the release wheel, source ZIP, `INSTALL.md`, `QUALIFICATION.md`, and `SHA256SUMS` into the same directory. Verify the downloaded files before installation.

```sh
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum -c SHA256SUMS
else
  shasum -a 256 -c SHA256SUMS
fi

python3 -m venv .venv-time-stone-rc5
. .venv-time-stone-rc5/bin/activate
python -m pip install --no-index --no-deps \
  ./time_stone_controller_preview-0.1.0rc5+identity.2-py3-none-any.whl
time-stone-preview --adapter freefall
time-stone-preview --adapter hermes
```

The two offline demos use synthetic observations. For actual client qualification, install the same wheel in the isolated Python environments used by your client fixtures. Follow the [protected local enrollment guide](https://github.com/chris-lee-mc/time-stone-research-preview/blob/controller-v0.1.0rc5/controller/ENROLLMENT.md) for private Freefall and Hermes profiles, or the [mutual TLS guide](https://github.com/chris-lee-mc/time-stone-research-preview/blob/controller-v0.1.0rc5/controller/REMOTE_IDENTITY.md) for certificate enrollment, rotation and revocation. Both guides are included in the source ZIP. Create a fresh authority appropriate to the authentication mode and keep its enrollment history intact.

## Upgrade or roll back

Install in a new virtual environment when you want to keep the old preview immediately available. For an in-place upgrade of the existing preview environment, stop its fixture processes, activate the environment, and run the same install with `--upgrade`.

To roll back an in-place upgrade, stop the rc5 fixture processes and restore the previous dedicated client config. Download the verified rc1 wheel from the [rc1 prerelease](https://github.com/chris-lee-mc/time-stone-research-preview/releases/tag/controller-v0.1.0rc1). Its SHA-256 is `0f93f7476849e3885427d9c4a8287aacc9691233661e1b90e4ef2a706acb1390`. Check that digest before running the following commands in the environment you upgraded.

```sh
python -m pip install --no-index --no-deps --force-reinstall \
  ./time_stone_controller_preview-0.1.0rc1-py3-none-any.whl
time-stone-preview --adapter freefall
time-stone-preview --adapter hermes
```

For complete removal, use `python -m pip uninstall time-stone-controller-preview` after removing the fixture profile entries. Package rollback and removal leave authority data and its revocation history in place. Keep each authority with its original mode rather than restoring an older copy over it.

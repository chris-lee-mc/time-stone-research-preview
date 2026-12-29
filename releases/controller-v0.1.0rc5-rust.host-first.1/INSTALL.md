# Time Stone Rust host-first prerelease

The Apple silicon macOS and x86-64 Linux archives contain the offline inspection tools, the optional Rust host-first router, and the disposable Layout executor. Start with a private installation prefix and disposable workspaces. Both execution and Clef require an explicit opt-in and dry-run. The installer requires Python 3.12 or later.

## Clean installation and upgrade

Put the selected archive, `SHA256SUMS`, and `install.py` in one local directory. Verify the installer against `SHA256SUMS` before running it.

```sh
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) platform=macos-arm64 ;;
  Linux-x86_64) platform=linux-x86_64 ;;
  *) exit 1 ;;
esac
archive="time-stone-rust-host-first-$platform.tar.gz"
prefix="$HOME/.local/share/time-stone/host-first-preview"
awk '$2 == "install.py"' SHA256SUMS | shasum -a 256 -c -
checksum=$(awk -v name="$archive" '$2 == name { print $1 }' SHA256SUMS)
python3 install.py "$prefix" "$archive" "$checksum"
stone="$prefix/current/bin"
"$stone/time-stone-preview" --adapter freefall --scenario all
"$stone/time-stone-preview" --adapter hermes --scenario all
```

On Linux, `sha256sum -c -` can substitute for `shasum -a 256 -c -`. Keep grants, profiles and workspaces outside the installation prefix. Activate upgrades with the same installer and the new archive and checksum. The installer verifies the archive, stages into a hash-named directory and updates only the managed `current` link. Reconfigure a separate client profile if an existing profile uses an absolute path to an earlier installation.

## Freefall and Hermes

The rc5 inspection interfaces remain available. Follow the [rc5 Freefall TOML and Hermes MCP setup](https://github.com/chris-lee-mc/time-stone-research-preview/releases/download/controller-v0.1.0rc5-rust.1/INSTALL.md), pointing the connector paths to `current/bin`. The Freefall connector takes an absolute interpreter where Freefall is installed. Hermes starts `time-stone-verify-mcp` using its normal MCP registry. Use separate credentials and leave dry-run enabled.

To use the new router, a trusted fixture host runs `time-stone-host-router --enable-host-first --dry-run` with one JSON request on stdin. Send a `route` request with fresh typed state and offer only the returned action IDs to the Freefall structured decider or the Hermes custom-provider profile. Use an `admit` request to recheck the selected ID against an independently refreshed observation before acting. On malformed replies, stale observations or missing authority, hold. Only the host can authorize, commit, reconcile and verify. Use the documented disposable `time-stone-document` contract under `controller/rust/native/README.md` in the source archive.

For the synthetic Layout demo, a Hermes stdio tool entry can invoke `current/layout_mcp.py` using the Hermes Python interpreter, with arguments pointing to `current/bin/time-stone-document` and one already initialized disposable Layout workspace. Allow `observe_layout` and `propose_layout`. They inspect and propose. Keep the execution key outside that profile. The Freefall structured path proposes the same allowlisted operation from an isolated local profile in dry-run.

## Optional warm Clef 2

Use one Apple silicon Sushi `0cd8e329` process for the pinned Qwen 4 STQ-4bpw base and the warm Clef 2 adapter. Keep one ordinary chat slot, fixed MTP depth two, and the Clef CPU head behind a private local SystemOne sidecar. Serving inputs are listed in `RELEASE.json`; the runtime and model assets are provisioned separately. Pin the actual Sushi executable using the full checksum in that file. The installed connector requires a local sidecar at `/v1/systemone` and an owner-only key file. A Linux client may use a separately controlled inference bridge while the qualified Sushi binary runs on the Mac.

After Rust has returned an eligible `fast` route, send `clef_choice.py` one object with the full `route`, the current typed `state` string, and a `menu` mapping the permitted action IDs to descriptive labels. Enable it explicitly with `--enable-clef --dry-run --sushi-binary PATH --sidecar-port PORT --key-file PATH`. The reply is one action ID or `hold`. Re-admit the action with fresh host evidence. Leave Clef disabled for host-resolved actions, approvals, execution, and receipt verification.

## Rollback

Activate the exact previous archive by passing its verified checksum to the same installer. For example, use the corresponding published `time-stone-rust-rc5-<platform>.tar.gz` and its release checksum. Relaunch the disposable client profiles against the reverted `current/bin`. Keep the persisted authority directory to retain revocations. Application rollback is a distinct host-authorized transaction. It requires a still-current verified delivery and verifies the restored artifact after saving it.

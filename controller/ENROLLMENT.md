# Provision a read-only Time Stone client

The protected rc5 candidate provisions an operator-owned credential for one client label, receiver, and saved artifact grant. The clients expose Verify and dry-run resume planning. Credential administration stays with the authority owner.

## Create a managed authority and credential

Use a local POSIX filesystem and the installed candidate. Create a fresh owner-only directory for the authority, credential files and profiles. Select a folder without shared or inherited ACL grants. Existing rc4 authorities retain their fixture behavior. Use a fresh managed authority and new grants for deployment.

```sh
work=$(cd "$(mktemp -d)" && pwd -P)
authority="$work/authority"
time-stone-enrollment init --authority-dir "$authority"
time-stone-inspection --authority-dir "$authority" seed-demo --receiver hermes

# Use the grant_id printed by seed-demo.
time-stone-enrollment provision --authority-dir "$authority" \
  --grant-id "$grant_id" --host-id local-hermes-profile \
  --credential-file "$work/hermes.credential"
```

Provisioning exclusively creates a mode-0600 credential file and flushes it before activating the credential in the authority transaction. Command output contains enrollment status and the nonsecret grant and host identifiers. The authority stores credential digests and retains retired digests to prevent reuse. Keep credential paths in the operator's private profile. Keep the file contents out of tool arguments, model prompts, shell variables and logs.

### Hermes

In a disposable Hermes profile, provision a Hermes receiver grant and use the ordinary stdio MCP configuration. The child reads the credential from the protected file at server startup. Tool calls carry only the grant ID. Keep Hermes's usual consent handling.

```yaml
mcp_servers:
  time_stone:
    command: /absolute/path/to/time-stone-verify-mcp
    args:
      - --authority-dir
      - /absolute/path/to/authority
      - --credential-file
      - /absolute/path/to/hermes.credential
    trust: untrusted
    lazy: false
    tools:
      include: [verify, plan_resume]
```

### Freefall

Seed and provision a separate grant with receiver `freefall`. In the environment containing the pinned Freefall Python client, create a mode-0600 profile with these settings.

```toml
decider = "structured:openai-compatible:time-stone-inspection"
dry_run = true
```

```sh
time-stone-freefall-inspection --authority-dir "$authority" \
  --grant-id "$freefall_grant_id" --profile "$work/freefall.toml" \
  --credential-file "$work/freefall.credential"
```

The dedicated connector loads Freefall's profile and checks dry-run and decider selection before reading the private file. It creates and owns a temporary IPv4 loopback bridge, hands the bearer to the local structured decider in memory, and asks only the two inspection questions. It rejects an endpoint override and HTTP clients configured to use ambient proxies or follow redirects. The credential is omitted from the process environment, TOML, command arguments and structured output. This connector has its own inspection lifecycle. Freefall's ordinary desktop profiles use their configured deciders.

## Replace, reconcile or revoke

Use a new path for a replacement credential.

```sh
time-stone-enrollment replace --authority-dir "$authority" \
  --grant-id "$grant_id" --credential-file "$work/replacement.credential"
time-stone-enrollment status --authority-dir "$authority" \
  --grant-id "$grant_id" --credential-file "$work/replacement.credential"
time-stone-enrollment revoke --authority-dir "$authority" --grant-id "$grant_id"
```

Reconfigure the connector to use the replacement file after status reports `credential_active: true`. Restart the Hermes MCP server to load it. Retirement and replacement commit together in the authority database, and existing sessions refuse the retired credential. The old file stays available for operator reconciliation. If provisioning or replacement is interrupted, the new path can hold an inactive staged file. Check it with `status`. The command can identify an active file after a lost reply without exposing its digest or secret. Do not reuse an inactive staged path for another provisioning operation.

Revocation is permanent and safe to repeat. An already-authorized read can finish before revocation commits. New reads refuse the retired credential, including after reconnect. If a private SQLite rollback journal remains after an interrupted operator write, run `time-stone-enrollment recover --authority-dir "$authority"` under the authority owner. Use `status` to reconcile the outcome.

## Deployment scope

The credential identifies its operator-provisioned connector in a trusted local account. The protected files are owner-readable bearer credentials stored on the local filesystem. A compromised account or a rollback of the authority volume requires separate controls. Keep one authority per deployment and preserve its revocation history. Identity attestation across machines, shared-user deployments, public endpoints and live actions are outside this candidate's scope.

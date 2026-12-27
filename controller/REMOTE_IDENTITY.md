# Run an isolated Time Stone remote inspection authority

The rc5 identity candidate uses mutual TLS. A trusted operator enrolls the exact client leaf certificate for an issued grant. The grant pins the receiver and the saved artifact manifest. The broker obtains the caller certificate from the verified TLS peer and checks enrollment in the same read transaction as the artifact. Client request fields select an operation, grant and receiver. They do not establish caller identity. [Python TLS certificate validation](https://docs.python.org/3/library/ssl.html#ssl.CERT_REQUIRED)

## Accounts and credentials

Run the authority under a dedicated OS account. Run Freefall and Hermes under separate unprivileged OS accounts if their operators share a host and you need isolation between them. Give each account a private directory and its own client certificate and key. Keep the issuer's signing key offline from the client and broker accounts. Give the broker its server certificate and key and the trust bundle for client issuers. Give each client the trust bundle for the broker and use an HTTPS name present in the broker certificate. The adapters use TLS 1.3, explicit trust roots and hostname verification.

Certificate and key paths must be under owner-only directories controlled by the account that reads them. Use regular owner-only, single-link files on a trusted POSIX filesystem. Check the directory has no inherited ACL grants to other identities. When an operator enrolls a leaf certificate, the operator uses an owner-only copy of the **public certificate**. Leave the client private key in its account. The broker stores a certificate fingerprint and manages its grant association. The certificate subject or operator-assigned host label alone does not authenticate a caller.

This is separate-UID isolation on a shared host. To isolate processes that must share a UID, use an OS or VM boundary with separate credential storage. File permissions within one UID are not such a boundary.

## Enroll and operate

Create a fresh authority. Existing bearer-based authorities retain their original schema and cannot be used with the remote broker. The legacy Verify, plan and inspect paths refuse remote-only grants.

```sh
time-stone-remote-inspection init --authority-dir "$authority"
time-stone-inspection --authority-dir "$authority" seed-demo --receiver freefall
time-stone-remote-inspection enroll --authority-dir "$authority" \
  --grant-id "$freefall_grant" --host-id freefall-operator \
  --cert "$operator_copy_of_freefall_certificate"
time-stone-remote-inspection serve --authority-dir "$authority" \
  --ca "$client_trust_bundle" --cert "$server_cert" --key "$server_key" \
  --listen-address 127.0.0.1 --port 8768 --dry-run
```

Set `freefall_grant` from the grant ID returned by `seed-demo`. Repeat issuance and enrollment with a Hermes receiver and its own credential. Use the default loopback listener for local acceptance. For remote deployment the authority operator chooses its listening IPv4 address, firewall rules, and certificate hostname. The broker offers Verify and dry-run planning.

For Freefall use the normal, owner-private inspection TOML with `decider = "structured:openai-compatible:time-stone-inspection"` and `dry_run = true`. The protected Freefall connector owns its ephemeral local bridge and checks its in-memory session token. The connector, rather than the Freefall profile, uses the client TLS private key.

```sh
time-stone-remote-inspection freefall --endpoint https://localhost:8768 \
  --ca "$broker_trust_bundle" --cert "$freefall_cert" --key "$freefall_key" \
  --profile "$freefall_profile" --grant-id "$freefall_grant"
```

For Hermes, register `time-stone-remote-inspection` as a stdio MCP command with arguments `hermes --endpoint https://localhost:8768 --ca CA_PATH --cert HERMES_CERT_PATH --key HERMES_KEY_PATH`. Keep the normal untrusted-tool consent setting and include only `verify` and `plan_resume`. The MCP request carries the grant ID. Credentials stay outside tool arguments and the model context.

## Rotate and revoke

Stage a new certificate and private key in the caller's account. Provide the operator with the new public certificate. Rotate using the operator-owned public copy, then restart the connector with the caller's replacement cert and key.

```sh
time-stone-remote-inspection rotate --authority-dir "$authority" \
  --grant-id "$grant" --cert "$operator_copy_of_new_certificate"
time-stone-remote-inspection revoke --authority-dir "$authority" --grant-id "$grant"
```

Rotation retires the old fingerprint and enrolls the replacement in one commit. Revocation permanently retires the grant association. Calls using the old certificate are refused when the broker checks enrollment. This application revocation is independent of certificate validity at other services. After an interrupted database write, the operator can run `time-stone-remote-inspection recover --authority-dir "$authority"` to let SQLite recover a private rollback journal. Preserve the authority's durable enrollment history. A storage rollback or compromised authority account requires separate controls.

The hosted qualification uses generated certificates and actual TCP/TLS between distinct OS users on each disposable runner. A connection between separate physical machines and any live inspection execution are outside the qualification.

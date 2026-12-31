# Session CLI

Use an HTTPS origin and the path of a private file issued for this client.

```sh
cli --endpoint "$SERVICE_ORIGIN" --credential-file "$CREDENTIAL_PATH" list
cli --endpoint "$SERVICE_ORIGIN" --credential-file "$CREDENTIAL_PATH" wait "$SESSION" "$PROMPT"
```

Supply a DNS name, optionally with a port. The file must be a regular file
owned by the invoking user, readable by that user alone (mode 0400 or 0600).
Use one bearer token with an optional final newline. Keep the token out of
command lines. The client verifies the service certificate with native trust
roots and refuses redirects. The service determines the caller's permissions.

For a local fake only, pass its bare loopback socket address without a
credential file. See the [service guide](../service/README.md) for commands,
exit codes and handling of uncertain outcomes.

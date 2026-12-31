# Session notifications

Omit `push` in the service configuration to leave both delivery and the
subscription route off. To enable, set these fields in the `push` object.

- `private_key_file` is the absolute path to a private, regular file holding
  the new sender's 32 raw P-256 secret bytes. Keep it outside the page tree.
- `subject` is a VAPID contact URI using `mailto` or `https`.
- `origins` lists the exact HTTPS origins of the allowed push services,
  without paths, wildcards or trailing slashes. Redirects and HTTP retries
  are disabled.

A signed-in browser reads `GET /v1/push` for the base64url `public_key`,
then posts a `subscribe` or `remove` request to the same path. Use a new
operation ID for each edit and the same ID and body after a lost reply.
See `contract.tsp`. A subscription's endpoint and keys are private.
The journal stores up to 16 subscriptions. Removal cancels queued work.
An already claimed request may still arrive.

An accepted permission request produces an approval. A turn ending produces
finished or failed. The encrypted body contains only the session and kind.
The service claims a delivery once per device before network I/O. If it stops
after that commit, or the push service fails, the device can miss the notice.
The session history remains authoritative. On sender key or identity change,
or after releasing a restored database and restarting, subscribe again with
a fresh operation ID. A blocked database starts without the push route.

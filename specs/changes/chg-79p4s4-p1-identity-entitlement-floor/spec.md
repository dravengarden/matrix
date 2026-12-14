# P1 Identity and Entitlement Floor

## Goal

Give each existing Credential an independent Identity, Entitlement and Quota
Pool for future grouping. Preserve owner scope, animal handles and all existing
references. This change follows chg-x6anpd. It introduces no link editor, quota
enforcement, pricing inference, new credential writer or placement decision.

## Decisions

### Storage boundary

The existing provider_accounts Rust module persists a strict JSON Registry
(`components/store/src/store/provider_accounts.rs:22-59,602`). There is no
SQL provider_accounts table to alter. `migrations/0131_agent_reader_floor.sql:3-16`
stores account_metadata separately. Create the requested provider_accounts
relation as a narrow extension keyed to that metadata. Do not add an unknown
field to Registry, duplicate credential state or create another admission source.

Append numbered PostgreSQL and SQLite migrations. Use TEXT identifiers, BIGINT
revisions (SQLite INTEGER), explicit NOT NULL except where stated and composite
owner-scoped references. Every new table includes owner_user_id. Use the existing
owner key from provider_account_registries. For each generated ID use model::short_id
with distinct prefixes idn-, ent- and qpl- and eight lowercase Crockford symbols.
Retry primary key collisions. Never derive public IDs from credentials or handles.

| Relation | Columns besides owner and constraints |
|---|---|
| identities | identity_id, vendor, handle nullable, display_label, source_account_id, revision positive. PK (owner, identity_id), unique (owner, source_account_id), unique (owner, identity_id, vendor). |
| entitlements | entitlement_id, identity_id, vendor, kind (subscription or api_key), source_account_id, revision positive. PK (owner, entitlement_id), unique (owner, source_account_id), FK (owner, identity_id, vendor) to identities. |
| quota_pools | quota_pool_id, entitlement_id, meter_kind (unknown initially), revision positive. PK (owner, quota_pool_id), unique (owner, entitlement_id, meter_kind), FK (owner, entitlement_id) to entitlements. Unknown means no measured limit. |
| provider_accounts | account_id, entitlement_id nullable. PK and FK (owner, account_id) to account_metadata. FK (owner, entitlement_id) to entitlements. Index that pair for reverse lookup. |

Use ON DELETE CASCADE only from account_metadata to its extension so older
deletion paths still succeed. Other references restrict deletion. Source IDs
are immutable provenance, never authorization. Detached groups cannot be read
through a missing Credential. A changing label is projected from the registry.
Copy account_metadata, identities, entitlements, quota_pools, then provider_accounts
in `components/store/src/store/copy.rs` (table list near line 163), reverse for
cleanup. Check all columns, FK consistency and both copy directions. Preserve
NULLs and IDs byte-for-byte. Only a P1-aware copier may copy new databases.

### Reader and backfill protocol

1. Install readers first. Existing chg-9vwvqw metadata and chg-2jrrag's initiation
   policy remain authoritative. Read absent extension and NULL link identically.
   Deploy writers only after every active reader can tolerate additive state.
2. After metadata reconciliation, scan each owner by stable account_id keyset
   in bounded batches of 100, including disabled records. Revisit on startup
   and after account mutations. Skip missing, ambiguous, retired-without-schema
   or revoking rows with a typed, content-free diagnostic. Count deferred rows
   separately and reconcile again after repair. Never infer Vendor from a name.
3. In a short transaction per Credential lock the registry row on PostgreSQL
   or reserve the SQLite writer. Recheck revision, membership, Vendor, schema
   and kind against current metadata. On change abort and retry from a fresh read.
   Insert the nullable extension if missing. A complete validated link is a
   no-op. Never rewrite a non-null conflicting link. Report corruption and
   suppress only its enrichment.
4. Create or reuse one Identity and one Entitlement by (owner, source_account_id)
   and one unknown pool by (owner, entitlement_id, meter_kind). Check provenance
   and Vendor on conflict before reuse. Copy the original label exactly and
   preserve any recorded animal handle verbatim. With only a label, retain it
   as the initial handle too. Duplicate handles are allowed. Never merge on
   label (including Personal), email, fingerprint, handle or Vendor.
5. Attach with UPDATE guarded by owner, account_id and entitlement_id IS NULL.
   Require one affected row or roll back and reread. Commit all related inserts
   and the link together. Committed links are the checkpoint. Restart scans at
   the beginning, skip completed rows and rescan for concurrent earlier inserts.
   No session, Agent, grant, default, browser, generation, secret, registry
   revision, usage history or binding is rewritten.

### Projection and rollback

Extend the existing owner-authorized Account list/detail response with optional
`group` containing identity_id, vendor, handle, entitlement_id, kind and
quota_pool_ids sorted by ID. Omit absent optional values and the whole group on
a pending or inconsistent join. Preserve all old fields, order and pagination.
Join by authenticated owner and existing authorized Credential before projecting
any identifiers. No extra calls, raw identity evidence, tokens or vault paths.
Use the same projector for UI and existing MCP Account reads with their current
visibility limits. Do not widen agent access. Linking or merging waits for P6.

Class A rollback stops the writer, restores the previous Controller and leaves
new tables intact. Old readers use unchanged registry and metadata. Re-upgrade
reconciles new, renamed and removed Credentials before surfacing groups. Do
not run down migrations or resurrect orphaned credentials.

## Delta

### ADDED req-v2e001: Identity reader floor preserves Credential identity

In `specs/domains/accounts/provider-accounts-and-isolation.md`, require additive
owner-bound Identity, Entitlement and Quota Pool reads with nullable
provider_accounts.entitlement_id. Backfill one independent triple per existing
eligible Credential, preserving all IDs and handles without auto-merging.
Both databases and the copier must agree. Missing enrichment has no admission
effect. Readers must tolerate legacy rows and Class A rollback.

- Verified-by: manual:Require migration fixtures and copy round trips on both engines before enabling writers

## Verification

Run check-compact and test-postgres. Rehearse on isolated copies without
vendor traffic. Compare registry bytes, credential IDs, binding and generation
digests before and after. For N eligible rows assert N distinct triples and
zero missing links, plus explicit deferred counts. Test two owners with equal
labels, duplicate Personal, animal handles, NULLs, malformed metadata, interrupted
transactions after each write, concurrent writers, stale revisions, deletion,
copy and a second pass with zero writes. Check owner isolation, old-client
decoding, old Controller startup and re-upgrade after an old-writer mutation.
Block activation on unexplained differences.

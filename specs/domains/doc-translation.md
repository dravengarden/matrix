---
description: Read before changing block translation, viewport scheduling, deterministic verification or the Controller translation cache.
---

# Document translation

Translation is a derived reading view of canonical English, not an edit or
a parallel spec. Approval conditions belong to [Spec review](../ui/spec-review.md).

### req-9d4t6a: Canonical block segmentation

The reader segments Markdown by AST, retaining canonical source for quotes
and translation requests.

- Headings, list items and GFM table cells are translation units; table
  cells retain their logical row. Opaque blocks do not enter translation, nor
  do units with no words outside code, addresses and anchors.
- Identical blocks have source-order occurrences. Fenced examples cannot
  become headings; long prose splits deterministically without breaking
  inline code.
- Reference links and footnotes share document-level definitions; a
  declared verification anchor is not evidence of a passing test.

- Verified-by: `test:web/src/desktop/docReview/blockSegmenter.test.ts::AST segmentation preserves headings, list items, GFM cells and opaque blocks`
- Verified-by: `test:web/src/desktop/docReview/blockSegmenter.test.ts::identical blocks receive source-order occurrences; fenced examples cannot become headings`
- Verified-by: `test:web/src/desktop/docReview/blockSegmenter.test.ts::long prose splits deterministically at sentence boundaries without breaking inline code`
- Verified-by: `test:web/src/desktop/docReview/blockSegmenter.test.ts::definitions inside list containers remain document-scoped`
- Verified-by: `test:web/src/desktop/docReview/blockReferences.test.ts::reference links share canonical definitions and repeated footnotes point to one canonical row`
- Verified-by: `test:web/src/desktop/docReview/blockReferences.test.ts::verification anchors expose declared type and file hints, not a fabricated pass`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::table cells are units in their logical row, opaque blocks never enter translation`
- Verified-by: `test:web/src/desktop/docReview/blockSegmenter.test.ts::units without words outside code, addresses and anchors are not translated`

### req-9d4t6b: Viewport work and result identity

Translation is lazy and must not gate reading the canonical text.

- English-only mode and a hidden reader dispatch nothing. A reader has one
  active batch; scrolling replaces queued work with viewport work, not already
  dispatched work. Dispose drops UI ownership, not the HTTP request.
- Cached translations of the whole document are requested first, the
  viewport's before the rest, through a lookup that calls no provider and
  charges no budget. A lookup that fails or takes longer than 1.5 s does not
  hold back translation.
- Uncached work follows the reader: rows on screen, then the nearest rows
  within two screens in the scroll direction. The first batch is smaller
  (about 400 tokens) than later ones. The rest of a document of at most
  27,000 tokens follows when nothing nearer waits, until a batch fails as a
  whole; longer documents translate only around the reader.
- A row that intersects the selection keeps its text until the selection is
  released. While the reader scrolls, only rows below the screen change.
- Untranslated text shows its English source, in place, in Chinese mode. A
  note quotes a translation only when it is verified.
- A response must match the unit ID and source hash; missing, mismatched
  or empty verified results fail rather than marking the unit verified.
- Degradation stops automatic dispatch; retry is explicit. Full-document
  verification requires every translatable unit to be verified, including
  table cells not yet visible.

- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::viewport changes cancel only queued batches, enabled EN never calls, dispatched work completes`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::mismatched and unverified results stay non-verified; degraded retries are explicit`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::table cells are units in their logical row, opaque blocks never enter translation`
- Verified-by: `test:web/src/desktop/docReview/apiContracts.test.ts::translation batches send exact canonical source and hashes, never abort dispatched work`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::cached text of the whole document comes first and is never sent to the provider`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::a failed lookup translates as usual, in viewport priority order with a small first batch`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::unattended work skips long documents and stops after a batch that failed as a whole`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::lookup pages respect the Controller's unit and byte limits`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::a row that may not change keeps its text until the reader settles`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::a note quotes only verified translations`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::a_cache_only_lookup_returns_hits_and_calls_no_provider`

### req-9d4t6c: Deterministic verification

Verification compares exact multisets of protected source fragments, not
semantic equivalence. Nonempty translations are checked for:

- Inline code and verbatim RFC 2119 keywords outside code (negative phrases
  matched before their positive prefixes).
- Vasco requirement/change/decision IDs and legacy CR IDs.
- Declared verification anchors and HTTP(S) URLs.

A line wrap inside a code span or keyword phrase equals a space.

A mismatch produces an unverified result and must not enter the persistent
translation cache. Verified means these structural checks passed, not that a
human assessed linguistic accuracy.

- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::validator_catches_inverted_rfc2119_and_mismatched_ids`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::validator_accepts_a_rewrapped_code_span_and_keyword`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::unverified_blocks_are_not_cached_and_single_flight_dedupes`

### req-9d4t6d: Route-scoped verified cache

Cache identity binds exact source Markdown, target language, prompt version
and route identity. Route identity includes provider kind, endpoint, model and
normalized reasoning effort: equal model names on different endpoints must
not share entries.

- Concurrent requests for the same cache key share one upstream flight.
- Verified cache hits remain usable even when the budget disallows uncached
  work; unverified blocks must be translated again rather than reused as hits.
- The quota bucket of the Codex route is the resolved named account
  (`codex:account:<account_id>`); an API-key route's is provider kind plus
  endpoint. Neither is a model. The UTC-day counter is in memory and records
  completed upstream usage; it is an admission budget, not a hard token
  reservation.
- Cache writes preserve the first entry for a key. Hit timestamps are
  debounced for 24 hours; an LRU trim after every 32 writes targets 256 MiB
  and 500,000 rows. A trim measures the cache without a write lock and evicts
  in short transactions of at most 100 rows; Controller shutdown ends it
  between two of them. Clear supports one route or all entries.

- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::route_hash_isolates_same_model_across_endpoints`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::unverified_blocks_are_not_cached_and_single_flight_dedupes`

- Verified-by: `test:components/store/src/store/doc_translation_cache.rs::sqlite_doc_translation_cache_contract`
- Verified-by: `test:components/store/src/store/doc_translation_cache.rs::a_trim_within_the_caps_and_a_lookup_take_no_write_lock`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::a_trim_stops_on_shutdown_and_does_not_start_after_it`
- Verified-by: `check:test-postgres`

### req-9d4t6e: Translation is opt-in and refresh-free

Translation is disabled by default. The default Codex route is
`codex/gpt-6-luna:low` (a requested `none` effort is normalized to `low`) on
the owner's default named Codex account, executed on a Machine in that
account's vault replica scope at the vault's current generation, on a private
copy of the sealed credential that the Machine removes on every exit.

- The Controller reads, copies or spawns with no Provider credential file;
  there is no Controller-side Codex fallback.
- Translation never redeems a refresh token: the Machine runs only a release
  whose signed declaration offers refresh-free usage and
  `"translation": "ephemeral_turn"`, sends `"token_refresh": false`, and the
  collector's app-server can reach no refresh endpoint whatever the request
  says. An expired or rejected credential degrades with `sign_in_required`,
  naming the account, and is never retried with a refresh.
- The generic Plugin host route never starts a translation; only the
  account-admitted `TranslatePortableBlocks` (Machine protocol 75) does. A
  credential wipe, account fence or removal kills a running translation and
  drains it before its own receipt, or fails closed: its slot is released
  only once the collector's process group is gone and its private copy is
  removed. The group is settled before its leader is reaped, so no signal
  can reach a recycled group ID, and a cancel never waits for an unrelated
  Plugin lifecycle holder. Serialized (contained) accounts do not translate.
- A Machine-produced translation is untrusted input to the deterministic
  validator ([req-9d4t6c](#req-9d4t6c-deterministic-verification)).
- An OpenAI-compatible endpoint's HTTP 401 degrades with `invalid_api_key`.

- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::disabled_preference_is_default_and_route_label_remains_stable`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::route_hash_isolates_same_model_across_endpoints`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::no_translation_code_path_reads_a_credential_file`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::the_codex_route_never_runs_without_a_machine_dispatch`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::a_machine_translation_still_passes_the_validator_and_records_its_machine`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::machine_refusals_map_to_closed_degraded_reasons`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::an_openai_compatible_401_is_an_invalid_api_key`
- Verified-by: `test:components/wire/src/machine_protocol/portable_usage.rs::a_portable_translation_needs_protocol_75_and_never_the_generic_route`
- Verified-by: `test:components/wire/src/machine_protocol/portable_usage.rs::a_portable_translation_request_round_trips_and_is_closed`
- Verified-by: `test:components/wire/src/machine_protocol/portable_usage.rs::translation_needs_refresh_free_usage_and_a_known_mode`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::translation_runs_on_a_private_copy_without_refresh_and_removes_it`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::translation_refuses_before_starting_what_it_cannot_admit`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_release_without_the_translation_declaration_never_translates`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_wipe_during_a_turn_kills_the_collector_and_drains_the_slot_first`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_fence_or_removal_drain_kills_the_collector_and_holds_the_slot`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_drain_returns_only_after_a_sigterm_ignoring_descendant_is_gone`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_private_copy_that_cannot_be_removed_fails_the_drain_closed`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_cancel_does_not_wait_for_an_unrelated_lifecycle_holder`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_serialized_account_is_refused_before_starting`
- Verified-by: `test:src/plugin_process/settled.rs::a_run_returns_only_after_its_whole_group_is_gone`
- Verified-by: `test:src/plugin_process/settled.rs::a_cancelled_run_settles_its_group_before_returning`
- Verified-by: `test:src/plugin_process/settled.rs::a_settled_pin_never_signals_again`
- Verified-by: `test:src/plugin_process/settled.rs::a_lost_leader_is_never_signalled`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_lost_group_is_never_retried_and_the_copy_is_still_removed`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::the_observation_fence_stops_waiting_when_a_translation_is_cancelled`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_fenced_account_controlled_account_never_translates`
- Verified-by: `test:components/wire/src/machine_protocol/portable_usage.rs::translation_codes_survive_the_closed_classification`
- Verified-by: `test:components/machine/src/machine_cli/command_sessions.rs::renewal_and_translation_are_refused_on_the_generic_host_route`
- Verified-by: `test:plugins/collector-sidecars.test.js::Codex translate runs one ephemeral read-only turn that can reach no refresh endpoint`
- Verified-by: `test:plugins/collector-sidecars.test.js::Codex translate maps a rejected or unrefreshable token to authentication required without retry`

### req-9d4t6f: Translation account and Machine selection

The owner chooses the Codex account and, optionally, the Machine.

- An unset account follows the owner's Codex default account
  (`registry.defaults.codex`) at request time. An explicit account must be a
  Codex account the owner owns when written; a disabled, revoking, blocked,
  removed or not-`ready` account degrades (`account_unavailable`,
  `sign_in_required`) and never falls back to another account.
- The Machine command is enqueued under the owner's account lock after
  ownership, the kill switch, revocation, admission revision, identity and
  the current vault generation are rechecked.
- Candidates are connected Machines speaking protocol 75 with an exact
  active Codex release whose declaration offers translation, passing the
  serialized account admission and host runtime policy. A pinned Machine is
  the only candidate and never fails over (`machine_unavailable`,
  `machine_update_required`, `machine_not_allowed`). Automatic placement
  orders by the Service setting `doc_translation.machine_order`, which has a
  built-in default, then Machine ID, and moves a batch to the next Machine at most
  once, only on an offline, busy or replica-pending refusal of a turn that
  certainly did not start (nothing was sent, or the Machine answered
  `started: false`). A turn that may have run, such as after a lost or late
  reply, is never run again automatically: it fails with an explicit retry.
  Authentication failures never fail over.
- On a Machine one translation runs per account at a time (a second is
  refused `account_busy`); the account's credential guard is held only while
  staging the private copy and rechecking the generation, at most 2 s each.
- Account resolution and budget admission precede the single-flight lookup,
  whose key binds owner, resolved account, Machine choice and cache key: one
  owner's or account's flight or failure never reaches another.
- Only the owner edits the `doc_translation` preferences; agents receive
  `owner_only_preference`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/translation.rs::the_default_account_follows_the_codex_default_at_request_time`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/translation.rs::automatic_placement_follows_the_service_order_then_the_machine_id`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/translation.rs::host_policy_and_updates_filter_automatic_candidates`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/translation.rs::a_pinned_machine_never_fails_over_and_names_its_refusal`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/translation.rs::only_local_retryable_refusals_fail_over_and_authentication_degrades`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::a_pinned_machine_never_fails_over_and_automatic_moves_once`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::a_turn_that_may_have_run_never_moves_to_another_machine`
- Verified-by: `test:src/usage/portable.rs::a_translation_failure_keeps_whether_the_turn_may_have_run`
- Verified-by: `test:src/usage/portable.rs::a_translation_that_is_not_answered_in_time_may_have_run`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::in_flight_sharing_never_crosses_owner_or_account`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/tests.rs::an_unresolved_account_fails_uncached_blocks_and_still_serves_the_cache`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::one_translation_per_account_and_the_guard_is_free_during_the_turn`
- Verified-by: `test:components/machine/src/machine_plugins/native_usage/portable/translation/tests.rs::a_held_credential_guard_refuses_account_busy_within_two_seconds`
- Verified-by: `test:components/server/src/doc_translation_preference_tests.rs::doc_translation_preferences_are_person_only_and_validated`
- Verified-by: `test:components/server/src/doc_translation_preference_tests.rs::translation_account_resolution_never_falls_back`
- Verified-by: `test:web/src/desktop/docReview/apiContracts.test.ts::translation settings round-trip the Codex account and Machine choices`

### req-9d4t6g: Failure reasons are visible

Every failure names its reason in the reader.

- A failed block shows `Translation failed · <reason>` with its explicit
  retry; an HTTP-level failure shows its status.
- Verified translations stay visible when the route degrades; the notice says
  English only when there are none.
- A degraded route shows a notice with its closed reason (naming the account
  where it applies) and an explicit retry on every reader surface that
  renders translated rows: the standalone Doc reader, the in-session review
  tab and the Mobile sheet.

- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::every failed block names its reason and the degraded notice names the account`
- Verified-by: `test:web/src/desktop/docReview/translationModel.test.ts::every closed degraded code has reader text and the retired Codex refresh advice is gone`
- Verified-by: `manual:Run the spec-review browser conformance suite (web/src/desktop/docReview/specReviewBrowserConformance.isolated.ts) in pinned Firefox and Chromium: its in-session review tab case requires the degraded notice naming the account.`

### req-9d4t6h: Document translation services are Plugins

A `document_translator` Plugin describes a service that translates whole
documents and streams the result, such as
[Torres](https://github.com/dravengarden/torres). The package is signed data
for the Controller: it names a protocol the Controller implements and the
target languages, and cannot carry an endpoint, a credential or a host bundle.
Its releases use release schema 10, which older readers skip.

- A translator takes effect only when the host activation policy selects its
  exact release. With two selected translators none is used.
- The reader uses the service only when a translator is selected and the
  Controller has a connection to it; otherwise the block route translates.
- The connection is one file, `plugins/connections/<plugin id>.json` in the
  Controller's data directory, with the service's `address` and a `token`. It
  must be a regular file of the Service account with mode 0600, and the address
  loopback, because the token travels over plain HTTP. The Controller follows
  no redirect and uses no proxy. It reads the file for every request, so
  replacing the token or removing the file needs no restart; a reader that is
  refused asks for the state again and falls back to the block route. Neither
  reaches a log, an API or a Plugin package.
- The Controller names the signed-in user on every request and forwards only
  the five document operations, for a user who enabled translation. Leaving a
  document is forwarded for everyone.
- The service's address, headers and refusals of the Controller never reach
  the browser. Any answer but a stream must be complete within 20 seconds, or
  the browser gets a 502. Events pass as they arrive; a stream ends after
  15 minutes or with the Controller, and the reader's next one is authorized
  again.
- Text that is still arriving is shown as a draft only beside its source.
  Chinese-only mode keeps the English until the translation is verified.
- After an edit, the previous translation stays, marked as updating, until the
  new one is verified.
- The reader reports a lost service after 5 seconds and reconnects by itself.

- Verified-by: `test:components/plugin-sdk/src/document_translator.rs::the_first_party_translator_is_valid_and_controller_only`
- Verified-by: `test:components/plugin-sdk/src/document_translator.rs::a_translator_must_match_its_manifest_and_name_its_languages`
- Verified-by: `test:components/plugin-sdk/src/document_translator.rs::an_endpoint_or_credential_cannot_be_packaged`
- Verified-by: `test:src/plugin_catalog.rs::a_document_translator_needs_an_exact_and_single_selection`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/translator/tests.rs::only_a_translation_id_and_a_plain_reader_reach_the_service`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/translator/tests.rs::a_connection_needs_a_private_file_with_a_loopback_address`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/translator/tests.rs::a_request_names_its_owner_and_the_service_headers_stay_behind`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/translator/tests.rs::a_refused_controller_does_not_sign_the_reader_out`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/translator/tests.rs::an_answer_that_never_finishes_is_unavailable`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/translator/tests.rs::an_unreachable_service_is_unavailable_without_its_address`
- Verified-by: `test:components/server-runtime/src/server/doc_translation/translator/tests.rs::events_pass_as_they_come_and_end_with_the_controller`
- Verified-by: `test:web/src/desktop/docReview/torresModel.test.ts::a block or cell is put together from the translator's finer units`
- Verified-by: `test:web/src/desktop/docReview/torresModel.test.ts::a unit across the edge of a block leaves that block in English`
- Verified-by: `test:web/src/desktop/docReview/torresModel.test.ts::the reader opens with the exact source, focuses its screen and streams results`
- Verified-by: `test:web/src/desktop/docReview/torresModel.test.ts::a lost connection is reported only when it lasts, a refusal at once`
- Verified-by: `manual:Run the spec-review browser conformance suite (web/src/desktop/docReview/specReviewBrowserConformance.isolated.ts) in pinned Firefox and Chromium: a translator disconnected mid-document hands over to the block route.`

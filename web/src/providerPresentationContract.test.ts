import { readProviderSurfaceSource, readProviderManagementSource } from "./appSource.test.ts";
import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";

const managementSource =
  (await readProviderManagementSource()) +
  "\n" +
  (await readFile(
    new URL("./providerManagement/ProviderManagementCards.tsx", import.meta.url),
    "utf8",
  )) +
  "\n" +
  (await readFile(
    new URL("./providerManagement/providerManagementCopy.ts", import.meta.url),
    "utf8",
  ));
const identitySource = await readFile(
  new URL("./ProviderAccountIdentity.tsx", import.meta.url),
  "utf8",
);
const subscriptionSource = await readFile(
  new URL("./SubscriptionManagement.tsx", import.meta.url),
  "utf8",
);
const authenticationOwnerSource = await readFile(
  new URL("./providerAuthenticationOwner.ts", import.meta.url),
  "utf8",
);
const surfaceSource = await readProviderSurfaceSource();
const transcriptPresentationSource = await readFile(
  new URL("./ProviderTranscript.tsx", import.meta.url),
  "utf8",
);
const signInPageSource = await readFile(
  new URL("./ServiceSignInPage.tsx", import.meta.url),
  "utf8",
);
const authorizationSource = await readFile(
  new URL("./SubscriptionAuthorization.tsx", import.meta.url),
  "utf8",
);
const grokProviderSource = await readFile(
  new URL("../../plugins/grok/provider.json", import.meta.url),
  "utf8",
);

test("dedicated Provider pages list cards without a Hide summary", () => {
  assertEquals(managementSource.includes("const [detailsOpen"), false);
  assertEquals(managementSource.includes('? "Hide"'), false);
  assertEquals(managementSource.includes("hidden={!embedded && !detailsOpen}"), false);
  assertEquals(managementSource.includes('display: "grid"'), true);
  assertEquals(managementSource.includes("borderTop:"), false);
});

test("ready credentials progressively disclose destructive management actions", () => {
  assertEquals(/const readyCredential =\s*scope === "service"/u.test(managementSource), true);
  assertEquals(managementSource.includes("expandedCredentialScopes.has"), true);
  assertEquals(managementSource.includes("data-provider-credential-management"), true);
  assertEquals(managementSource.includes('{credentialManagementOpen ? "Done" : "Manage"}'), true);
});

test("Codex management identity uses the same authored mark as session chrome", () => {
  assertEquals(managementSource.includes('appearance={entry.provider_id === "codex"'), false);
  assertEquals(surfaceSource.includes('appearance?: "plain" | "accentBadge"'), true);
});

test("incompatible Provider lifecycle actions are omitted instead of looking actionable", () => {
  assertEquals(surfaceSource.includes("if (blocked) return null;"), true);
  assertEquals(surfaceSource.includes("disabled={busy || blocked"), false);
});

test("Machine compatibility renders once in the Matrix warning shell", () => {
  assertEquals(managementSource.includes('(scope === "machine" ? releaseError : "")'), true);
  assertEquals(managementSource.includes("data-provider-release-warning"), true);
  assertEquals(managementSource.includes("error || entry.release_detail"), false);
  assertEquals(managementSource.includes("{error || !releaseReady"), false);
  assertEquals(managementSource.includes("error || compatibilityDetail"), false);
});

test("Provider management cards keep geometry in the Matrix component library", () => {
  for (const source of [managementSource, subscriptionSource]) {
    assertEquals(source.includes("<ProviderAccountIdentity"), true);
    assertEquals(source.includes("providerAccountCardSx"), true);
  }
  assertEquals(identitySource.includes("data-provider-management-identity"), true);
  assertEquals(managementSource.includes('gridTemplateColumns: "auto minmax(0, 1fr)"'), false);
  assertEquals(managementSource.includes("data-provider-identity-item"), false);
  assertEquals(
    managementSource.includes('slot={scope === "service" ? "information" : "card"}'),
    false,
  );
  for (const slot of ['slot="setup"', 'slot="empty"', 'slot="settings"']) {
    assertEquals(managementSource.includes(slot), true);
  }
  assertEquals(
    managementSource.includes(
      'type ProviderManagementLifecycleSlot = "setup" | "empty" | "settings"',
    ),
    true,
  );
  assertEquals(identitySource.includes("data-provider-management-actions"), true);
  assertEquals(identitySource.includes("data-provider-management-footer"), true);
  assertEquals(identitySource.includes('overflowWrap: "anywhere"'), true);
  assertEquals(managementSource.includes("data-provider-session-actions"), true);
  assertEquals(managementSource.includes('width: { xs: "100%", sm: "auto" }'), false);
});

test("Provider authentication copy dispatches on typed presentation, not Provider id", () => {
  assertEquals(managementSource.includes('case "account"'), true);
  assertEquals(managementSource.includes('case "api_key"'), true);
  assertEquals(managementSource.includes('empty: "API key missing"'), true);
  for (const provider of ["claude-deepseek", "codex-deepseek"]) {
    assertEquals(managementSource.includes(provider), false);
  }
});

test("Service authentication keeps Matrix alive while Provider sign-in opens externally", () => {
  assertEquals(managementSource.includes("providerAuthenticationExecutorEntry("), true);
  assertEquals(managementSource.includes("authenticationPendingMethod"), true);
  assertEquals(managementSource.includes("authenticationError"), true);
  assertEquals(managementSource.includes('aria-label="Back to sign-in methods"'), true);
  assertEquals(managementSource.includes("useReliableTouchTap<HTMLButtonElement>(() =>"), true);
  assertEquals(
    managementSource.includes("openAuthenticationUrl(challenge.verification_url)"),
    true,
  );
  assertEquals(managementSource.includes("Update Matrix in TestFlight or the App Store"), true);
  assertEquals(managementSource.includes("closeAuthenticationBrowser()"), true);
});

test("device-code sign-in copies before opening and keeps a manual fallback", () => {
  const copyIndex = managementSource.indexOf("copyAuthenticationCode();");
  const openIndex = managementSource.indexOf("openAuthenticationUrl(challenge.verification_url);");
  assertEquals(copyIndex >= 0, true);
  assertEquals(openIndex > copyIndex, true);
  assertEquals(managementSource.includes("copyText(code)"), true);
  assertEquals(signInPageSource.includes('"Copy code & open sign-in"'), true);
  assertEquals(managementSource.includes("onClick={copyAuthenticationCode}"), true);
  assertEquals(managementSource.includes("navigator.clipboard.writeText"), false);
});

test("sign-in pages served by a Machine browser never open on this device", () => {
  // The device page is reachable only in the `device` branch, and its
  // opener refuses every other placement.
  assertEquals(managementSource.includes('if (signInBrowser?.kind !== "device") return;'), true);
  const machineBranch = signInPageSource.indexOf('browser?.kind === "machine"');
  const deviceBranch = signInPageSource.indexOf('browser?.kind === "device"');
  const pageButton = signInPageSource.indexOf("{...pageTap}");
  assertEquals(machineBranch >= 0 && deviceBranch > machineBranch, true);
  assertEquals(pageButton > deviceBranch, true);
  assertEquals(
    signInPageSource.slice(machineBranch, deviceBranch).includes("<LinkBrowserEntry"),
    true,
  );
  // A named account's sign-in dialog neither copies nor shows its link.
  for (const forbidden of [
    "copyText",
    "Copy sign-in link",
    "value={link}",
    "openAuthenticationUrl",
    "window.open",
  ]) {
    assertEquals(authorizationSource.includes(forbidden), false);
  }
  assertEquals(authorizationSource.includes("<LinkBrowserEntry"), true);
});

test("Provider sign-in success and expiry leave no stale browser controls", () => {
  assertEquals(
    authenticationOwnerSource.includes("response.status === 404 || response.status === 410"),
    true,
  );
  assertEquals(managementSource.includes("!loginSucceeded && !loginPromoting"), true);
  assertEquals(managementSource.includes("flow?.requestId && !loginSucceeded"), true);
  assertEquals(managementSource.includes('{loginSucceeded ? "Done" : "Close"}'), true);
  assertEquals(managementSource.includes("providerAuthenticationPromoting"), true);
  assertEquals(
    managementSource.includes("<AlertTitle>{flowCopy?.completeTitle}</AlertTitle>"),
    true,
  );
  assertEquals(
    managementSource.includes("current?.requestId === flow.requestId ? null : current"),
    false,
  );
});

test("session settings embed one focused Service authentication card", () => {
  assertEquals(managementSource.includes("export function SessionProviderAccess"), true);
  assertEquals(managementSource.includes("focusProviderId"), true);
  assertEquals(managementSource.includes("autoBeginAuthentication"), true);
  assertEquals(managementSource.includes("authenticationRequestId"), true);
  assertEquals(managementSource.includes("embedded"), true);
});

test("Service credential management renders one card per typed authentication scope", () => {
  assertEquals(managementSource.includes("groupProviderAuthentications(serviceEntries)"), true);
  assertEquals(managementSource.includes("data-provider-credential-card"), true);
  assertEquals(managementSource.includes("providerCredentialTitle(credentialGroup.entries)"), true);
  assertEquals(identitySource.includes("data-provider-credential-consumers"), true);
  assertEquals(managementSource.includes("data-provider-credential-consumer="), false);
  assertEquals(managementSource.includes("Used by ${"), false);
  assertEquals(identitySource.includes("labeled"), true);
  assertEquals(managementSource.includes("Shared Matrix Service credential"), true);
  assertEquals(
    managementSource.includes(
      "One Matrix Service credential shared by ${credentialEntries.length} Providers",
    ),
    false,
  );
  assertEquals(identitySource.includes("<ProviderMarkStack"), true);
  assertEquals(identitySource.includes('monochromeColor="inherit"'), true);
  assertEquals(identitySource.includes('color: "text.primary"'), true);
  assertEquals(managementSource.includes("ProviderCredentialMarks"), false);
  assertEquals(managementSource.includes("entries.slice(0, 4)"), false);
});

test("Machine credential status gives a typed Service-level recovery action", () => {
  assertEquals(managementSource.includes('case "current"'), true);
  assertEquals(managementSource.includes('case "pending"'), true);
  assertEquals(managementSource.includes('"Credentials missing · Add API key above"'), true);
  assertEquals(managementSource.includes('"Credentials missing · Sign in above"'), true);
});

test("Provider marks preserve host component classes and compact chip spacing", () => {
  assertEquals(surfaceSource.includes("className?: string | undefined;"), true);
  assertEquals(surfaceSource.includes("className={className}"), true);
  assertEquals(surfaceSource.includes("data-provider-mark-stack"), true);
  assertEquals(surfaceSource.includes('monochromeColor?: "accent" | "inherit";'), true);
  assertEquals(surfaceSource.includes("monochromeColor={monochromeColor}"), true);
  assertEquals(surfaceSource.includes("data-provider-identity-item"), true);
  assertEquals(surfaceSource.includes('flexWrap: "wrap"'), true);
  assertEquals(surfaceSource.includes("ml: index === 0 ? 0 : `-${pull}`"), false);
  assertEquals(identitySource.includes("data-provider-credential-consumers"), true);
});

test("Provider authentication dialog keeps monochrome marks in the title color", () => {
  const titleStart = managementSource.indexOf("data-provider-auth-dialog-title");
  const titleEnd = managementSource.indexOf("actions={", titleStart);
  const titleSource = managementSource.slice(titleStart, titleEnd);
  assertEquals(titleStart >= 0, true);
  assertEquals(titleEnd > titleStart, true);
  assertEquals(titleSource.includes('color: "text.primary"'), true);
  assertEquals(titleSource.includes('monochromeColor="inherit"'), true);
});

test("Provider actions stay visually distinct from read-only chips", () => {
  assertEquals(managementSource.includes("data-provider-management-root"), true);
  assertEquals(
    managementSource.includes('"& .MuiButton-root": {\n          borderRadius: 1,'),
    true,
  );
  assertEquals(managementSource.includes('"& .MuiButton-outlinedPrimary"'), true);
  assertEquals(managementSource.includes('"& .MuiButton-outlinedError"'), true);
  assertEquals(
    surfaceSource.includes('effect?.capability === "logout_service_authentication"'),
    true,
  );
  assertEquals(surfaceSource.includes("data-provider-destructive-action={destructive"), true);
});

test("Provider vector marks preserve edge antialiasing inside compact chips", () => {
  assertEquals(
    surfaceSource.includes("height: scaledSize,\n          minWidth: scaledSize,"),
    true,
  );
});

test("Provider activity renderer consumes only typed generic strategies", () => {
  for (const strategy of [
    'case "progress_ring"',
    'case "glyph_cycle"',
    'case "terminal_prompt"',
    'case "asset_signal"',
    'case "asset_pulse"',
    'case "asset_levitate"',
  ]) {
    assertEquals(surfaceSource.includes(strategy), true);
  }
  for (const provider of ["claude-code", "codex-deepseek", "grok"]) {
    assertEquals(surfaceSource.includes(provider), false);
  }
});

test("terminal activity keeps its Provider-defined prompt geometry", () => {
  assertEquals(surfaceSource.includes('node.indicator.kind === "terminal_prompt" ? TRANSCRIPT_LEADING.size'), true);
  assertEquals(surfaceSource.includes("provider-terminal-prompt"), true);
  assertEquals(surfaceSource.includes("provider-terminal-caret"), true);
  assertEquals(surfaceSource.includes("matrix-terminal-prompt"), true);
  assertEquals(surfaceSource.includes("matrix-terminal-caret"), true);
});

test("Provider Transcript renderer consumes only closed presentation variants", () => {
  for (const variant of [
    'case "timeline"',
    'case "workcell"',
    'case "signal"',
    'case "terminal"',
  ]) {
    assertEquals(transcriptPresentationSource.includes(variant), true);
  }
  assertEquals(
    transcriptPresentationSource.includes('gridTemplateColumns: `${TRANSCRIPT_LEADING.size} minmax(0, 1fr)`'),
    true,
  );
  assertEquals(transcriptPresentationSource.includes("paddingLeft: 10,"), false);
  assertEquals(
    transcriptPresentationSource.includes("pl: current && currentSurface ? 0.5 : 0"),
    true,
  );
  assertEquals(
    transcriptPresentationSource.includes("data-provider-thought-variant={presentation.variant}"),
    true,
  );
  for (const provider of ['"claude-code"', '"codex"', '"codex-deepseek"', '"grok"']) {
    assertEquals(transcriptPresentationSource.includes(provider), false);
  }
});

test("terminal thought rows use a composed icon instead of a raw prompt", () => {
  assertEquals(transcriptPresentationSource.includes("TerminalRounded"), true);
  assertEquals(transcriptPresentationSource.includes("CircularProgress"), true);
  assertEquals(transcriptPresentationSource.includes('<Box component="span">›</Box>'), false);
});

test("streaming thoughts show one active marker once a step exists", () => {
  assertEquals(
    transcriptPresentationSource.includes(
      "streaming && visible.length === 0 && presentation.active_label",
    ),
    true,
  );
});

test("Provider UI v1 loading uses a compact neutral compatibility fallback", () => {
  assertEquals(
    surfaceSource.includes('slot === "loading" && manifest.ui.schema_version === 1'),
    true,
  );
  assertEquals(surfaceSource.includes("<LegacyProviderActivity />"), true);
  assertEquals(surfaceSource.includes("const legacyResponsive"), true);
});

test("Provider activity keeps motion provider-authored and geometry renderer-owned", () => {
  assertEquals(
    surfaceSource.includes("data-provider-activity-indicator={node.indicator.kind}"),
    true,
  );
  assertEquals(surfaceSource.includes("data-provider-activity-effect={node.label.effect}"), true);
  assertEquals(
    surfaceSource.includes("readableProviderMarkColor(manifest.display.accent, theme)") ||
      transcriptPresentationSource.includes("providerVisual("),
    true,
  );
  // Motion and artwork remain Provider-owned. The host reserves the
  // same font-relative square for activity and thought indicators.
  for (const source of [surfaceSource, transcriptPresentationSource]) {
    assertEquals(source.includes('scaleWithFont="ui"'), true);
    assertEquals(source.includes("size={TRANSCRIPT_LEADING.brandPx}"), true);
    assertEquals(source.includes("data-transcript-leading-glyph"), true);
    assertEquals(source.includes("scaleWithFont={false}"), false);
  }
  assertEquals(surfaceSource.includes("...TRANSCRIPT_FIRST_LINE_GLYPH_SX"), true);
  assertEquals(transcriptPresentationSource.includes("...TRANSCRIPT_GLYPH_BOX_SX"), true);
  assertEquals(transcriptPresentationSource.includes('gridTemplateColumns: `${TRANSCRIPT_LEADING.size} minmax(0, 1fr)`'), true);
  assertEquals(surfaceSource.includes("transform: scale(0.96)"), false);
  assertEquals(surfaceSource.includes('effect === "none" ? { color: muted }'), true);
  assertEquals(transcriptPresentationSource.includes("borderRadius: 0"), true);
  const grok = JSON.parse(grokProviderSource) as {
    activity: {
      indicator: { kind: string; interval_ms: number };
      label: { effect: string; value: { value: string } };
    };
    host: { transcript: { thought: { active_label: string } } };
  };
  assertEquals(grok.activity.indicator, {
    kind: "mark_pulse",
    interval_ms: 1650,
  });
  assertEquals(grok.activity.label.effect, "shimmer");
  assertEquals(grok.activity.label.value.value, "Working…");
  assertEquals(grok.host.transcript.thought.active_label, "Working…");
});

test("contained ThoughtCards pair signal marks with cerulean lightbulb glyphs for timeline/workcell", async () => {
  assertEquals(
    transcriptPresentationSource.includes(
      'contained && (presentation.variant === "timeline" || presentation.variant === "workcell")',
    ),
    true,
  );
  assertEquals(transcriptPresentationSource.includes("TipsAndUpdatesOutlined"), true);
  assertEquals(
    transcriptPresentationSource.includes(
      'data-thought-bulb-glyph={current ? "active" : "settled"}',
    ),
    true,
  );
  assertEquals(transcriptPresentationSource.includes('data-thought-provider-mark="true"'), true);
  assertEquals(
    transcriptPresentationSource.includes(
      "const accent = readableProviderMarkColor(visual.primary, theme);",
    ),
    true,
  );
  assertEquals(
    surfaceSource.includes("...(isMonochromeVectorAsset(asset) ? { sx: { color: primary } } : {})"),
    true,
  );
  for (const id of [
    "antigravity",
    "claude-code",
    "codex",
    "deepseek-harness",
    "claude-deepseek",
    "codex-deepseek",
    "grok",
  ]) {
    const raw = await readFile(
      new URL(`../../plugins/${id}/provider.json`, import.meta.url),
      "utf8",
    );
    const parsed = JSON.parse(raw) as {
      display: { accent: string; mark_path?: string; mark_view_box?: string };
    };
    assertEquals(typeof parsed.display.accent, "string");
    assertEquals(Boolean(parsed.display.mark_path), true);
    assertEquals(Boolean(parsed.display.mark_view_box), true);
  }
});

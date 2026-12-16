# Apple native shell sources

The full shell and clean build entry are owned by [Matrix](../README.md)
(Bundle ID `xyz.stormbird.matrix`, custom URL scheme `xyz.stormbird.matrix`,
Home Screen display name `Matrix`, App Store Connect app name `Matrix AI`).
This directory is the source template; the builder stages it into a fresh
generated Apple project, including both native tweaks and the Passkey bridge.

Matrix's web bundle owns account state, server ceremonies, and the standard
WebAuthn request/response contract. Apple shells may contribute only a native
ceremony transport under `Sources/`; they do not own sessions or authentication
provider state.

Plugin presentation stays in the Controller-hosted Web surface on every Tauri
platform. The shell does not compile Provider cards or plugin views. The Web
client discovers each signed `host.json` slot and renderer selection through
`/api/plugins`, then resolves it against Matrix Web's closed renderer table.
No plugin module is downloaded or executed. Native-only effects
cross the versioned `window.__MATRIX_NATIVE_PLUGIN_HOST` ABI (retaining
`window.__COWBOY_NATIVE_PLUGIN_HOST` as an alias to the same frozen object). A
plugin can invoke
only a capability named in both its signed `native_capabilities` list and the
shell's advertised capability list; unknown or undeclared capabilities fail
closed.

`CowboyPasskeyBridge.mm` is included in Tauri's generated Apple project on every
iOS build. It reports native Passkeys as available only when the app's
`Info.plist` contains the exact relying-party ID in
`MatrixNativePasskeyRelyingPartyIdentifiers` (or legacy
`CowboyNativePasskeyRelyingPartyIdentifiers`). A production build that enables
that key must also be signed with the matching Associated Domains entitlement,
and the Matrix origin must publish the matching `webcredentials` association.
AuthenticationServices independently enforces both requirements.

The bridge advertises `webauthn` through native-host API `1.0.0`. The older
Passkey-specific globals remain during the shell compatibility window, but new
plugin integrations use the generic capability host rather than adding a new
global bridge per plugin.

Private tailnet iOS builds leave the key absent because Apple's Associated
Domains CDN cannot fetch AASA from a tailnet-only origin. The shared web transport
registry then uses Matrix's PKCE-bound system-Safari ceremony. This is an
intentional secure fallback, not a local-biometric substitute for WebAuthn.
The same bridge owns that fallback through `ASWebAuthenticationSession` so the
fixed Matrix callback closes the sheet after success or cancellation even when
the underlying WKWebView is suspended. Assertions start immediately from the
user's tap in Matrix, so the next visible interaction is the system Passkey
prompt rather than a second web-page button. Registration retains an explicit
gesture on the trusted Matrix page. Only an Associated-Domains-capable build
can omit the system authentication browser entirely and invoke
AuthenticationServices from the app.

The sibling `../tauri/tauri.macos.conf.json` is merged automatically by
Tauri's macOS build. Development bundles use Tauri's `-` pseudo-identity and
carry no restricted entitlement, so every default build remains launchable and
fails closed to the system-browser transport.

An official Passkey-enabled macOS release additionally merges
`../tauri/tauri.macos.passkeys.conf.json` and overrides the signing identity:

```sh
APPLE_SIGNING_IDENTITY="Developer ID Application: ..." \
  cargo tauri build --bundles app \
  --config tauri.macos.passkeys.conf.json
```

That opt-in layer applies the tracked Associated Domains entitlement. Once the
bundle is signed by the declared Apple team, its WKWebView uses the same direct
browser transport as the PWA. Apple rejects an ad-hoc app carrying this
restricted entitlement, so the two configurations must remain separate.

## Native capability conformance

From a clean committed Matrix worktree on an arm64 Mac with Xcode, run
`just native-plugin-conformance`. This owns a fresh temporary iOS Simulator and
compiles both production bridges into a minimal UIKit/WKWebView test app. Sixteen
checks cover the actual versioned ABI, immutable capability inventory,
unknown/malformed requests, unentitled Passkey rejection, foreign browser URL
rejection, idempotent browser close, native-tweak coexistence and foreign-origin
clipboard rejection. Root-scroll checks wait for the animated setter to settle,
then initiate DOM focus from native code to open the system keyboard over a
locked page and sample native root offsets
as well as JavaScript frames; child scrolling and the logical text selection
must survive the resize. The fixture adopts the UIKit scene lifecycle required
by current Apple SDKs. It neither opens a real login nor uses
an existing Simulator, app or keychain. The receipt lives in
`dist/native-plugin-conformance/receipt.json`; the temporary app/Simulator are
removed even on failure.

Pass an installed runtime ID to target a specific WebKit version, for example
`just native-plugin-conformance com.apple.CoreSimulator.SimRuntime.iOS-26-5`.
The test waits for the real viewport shrink instead of assuming a keyboard
duration. First-use keyboard loading can take longer than an animation.
The helper marks keyboard tutorials completed only in its new disposable guest,
following [Chromium's simulator setup](https://chromium.googlesource.com/chromium/src/+/93b31d4424cb0fddb7cb5a901f21eb9859270658/ios/build/bots/scripts/iossim_util.py),
so a first-use tutorial cannot hide the keyboard test controls.

This is native bridge acceptance, not full Tauri product or physical-device/
Associated Domains acceptance. The full shell source and build entry now live
in the [parent directory](../README.md); an unversioned remote directory is
never a release source.

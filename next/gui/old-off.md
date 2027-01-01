# Running the GUI after retirement

Keep the same origin and a complete copy of the joined shell, including its worker.
Keep the service, page assets, sign-in redirects and worker on the new side.
Do not forward unmatched paths to the retired service.

1. Build the classic browser bundle from `gui/install.ts`. In the shell replace
   the original module startup and joined adapter tag with one script. Substitute
   the actual hashed asset paths. Keep both assets in the shell's boot manifest.
   Do not also launch the module from another tag.

   ```html
   <script src="/assets/adapter.js" data-old="off" data-main="/assets/main.js"></script>
   ```

2. Prepend `gui/off-worker.js` to the root service worker before its first
   fetch listener. Use a fresh shell generation. Keep the three authentication
   navigation exceptions. Verify worker control and reload before retiring the
   joined endpoint. The page uses a local socket facade. The worker guard
   covers requests made by elements outside the page fetch adapter.
3. Check that a signed-out visit shows the login page of the GUI and asks
   only `/v1/me`. When a sign-in ends while the page is open, its lock sheet
   appears and typed text stays. Check that a signed-in visit calls `/v1/me` and never opens a remote socket
   or sends any request to the retired service. A previously joined browser
   reuses the dataset bound to that same person. A fresh browser gets its own
   stable local dataset. Confirm the same drafts and pending text on reload.
4. Check the **Device copy** label and confirm that only locally saved
   portions are available. Requests for missing pictures and earlier history
   must stop locally. Check that the saved rows and drafts survive reload.
5. Start with an empty browser profile and open New session. Check that
   only compatible provider, account and project combinations from
   `GET /v1/projects` appear. Change the list before submission and check
   that an unavailable placement offers Reload choices without a write.
   Drop a successful Create answer, reload and reopen New session. Check
   creation must look up the original operation without another Create.
6. For return, restore the joined endpoint and the complete joined shell with
   its original main module tag, device proof and `data-old="on"` adapter.
   Restore the joined worker without the guard under a newer generation.
   Verify controller replacement and reload. Check both lists, the dataset,
   drafts and pending operations. Never clear site data to change builds.

## Updates

An open page compares its main module with the deployed `index.html` when it
starts, connects or comes to the front, and once a minute. The assembled shell
names that module in an inert template, because its only script is the adapter.
The page has the running worker store the new release and then reloads once: by
itself while nothing is being typed or sent, otherwise from the update button.

The new worker does not call `skipWaiting`. It starts after the last page of
the old worker is closed. Chromium stops a busy old worker at the next
navigation and can lose that navigation, which then stays open for good. A new
page therefore has to work with the previous worker.

The page asks `/version` only for a diagnostic record. When About is enabled,
signed-in people get the same service version there.

## Optional notifications

Prepend `gui/push-worker.js` to the root worker in both builds, before its
existing push listener. Keep the existing notification click handler. Use a
new generation. With push enabled, check **Session notifications** in Settings,
Notifications: switch it on and off with a test sender. A
browser registered with another sender keeps its original subscription.
Without the service offer the control is visible and disabled in the old-off
page, and absent in the joined page.

## What the adapter may draw

Nothing. It answers the requests of the GUI with the data of the service, and
every form, dialog, button and notice is the GUI's own. `next/tools/check-ts`
refuses code in `gui/` that creates or changes elements.

## Functions the service does not have yet

The old-off page keeps every function in its place. One list,
`web/src/service/serviceFunctions.ts`, says which ones are held: visible,
disabled, with the reason on hover, tap and focus, and without any request.
To switch a finished function on, delete its line or name the offer the
service makes for it. In the joined page the same list holds only what belongs
to a new session.

## What the legacy page can ask

`next/tools/gap-audit/answers.json` holds one answer for every request, message,
session field and kind of update of the legacy page: real, refused by a named
decision, or a gap with what a person lacks. A test of `gui/` reports
what the legacy page gained since, and the run below fails until it has an answer. `CADDY=/path/to/caddy nix develop -c just -f next/justfile legacy-answers
/fresh/directory` asks the page of the real service, with the functions that are
live switched on. It fails for a refusal that nobody decided, for an empty list
the page made up without asking the service, and for a gap that has closed. Run
it for every release. When a function goes live, add it to
`next/tools/gap-audit/offers.json`. It proves that an answer comes, not that the
picture is right.

## Selection check

`PAGE=/path/to/assembled-page nix develop -c bash tests/session-choice/select.sh`
opens the page against a stand-in service whose list can be late. On phone and
desktop, in Chromium and WebKit, it creates, opens and reloads a conversation
that the saved list lacks. It compares the session of each arriving prompt with
the conversation on the screen. It also opens the page with 1.5 and 3 seconds
for every answer, with four seconds for every third answer, and with a list
that never comes. Run it for every changed page.

`PAGE_BEFORE=/path/to/the/previous/page` adds the updates from that page to
this one: idle, with text in the editor and a prompt whose answer was lost,
with a stored part missing, and with loads at random moments.

While the page connects, each answer of the service has 15 seconds. The
sign-in, the watch and the offers do not wait for each other. A sign-in that
was just confirmed is not asked for again. After three seconds without a live
list the page says that it is connecting. Without an answer in time it counts
as disconnected and tries again. It sends only after the live list.

In the pinned WebKit a second navigation during the first installation of a
service worker leaves that installation stuck until the browser restarts. A
page without any code of ours does the same. A check that opens the page twice
in a cold profile waits for `navigator.serviceWorker.ready` in between.

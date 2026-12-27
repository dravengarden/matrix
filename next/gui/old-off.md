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
3. Check that a signed-out visit offers sign-in and loads no GUI module.
   Check that a signed-in visit calls `/v1/me` and never opens a remote socket
   or sends any request to the retired service. A previously joined browser
   reuses the dataset bound to that same person. A fresh browser gets its own
   stable local dataset. Confirm the same drafts and pending text on reload.
4. Compare a known conversation with the archive, including an older page.
   Open a picture, an earlier fork segment and a helper with several pages.
   Verify both direct image loads and page fetches use the signed-in archive.
   Remove one of each in the fixture. Check the missing-part notices and
   the reason beside any excluded session retained on the device.
   Disable the archive in a fixture and check the **Device copy** label.
   Only previously saved portions can be available in that case. Neither
   source accepts writes. A partial archive must keep device-only rows.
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

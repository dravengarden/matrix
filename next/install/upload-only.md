# Replace the hourly upload unit independently

Use the verified service **program** store output as the reader, not the
installation or its mutable current link. Build in the release flake:

```nix
pkgs.callPackage (flake.outPath + "/next/install/upload.nix") {
  package = builtins.storePath reader;
  standalone = true;
}
```

Stage only the missing closure paths using the host's verified transfer.
Keep both outputs pinned through the next verified backup and while referenced.
Check test-upload-only.py with the current installation, the standalone output
and reader. Rehearse the new launcher with an encrypted copy and local bucket.
Keep the release decision and digest outside the service settings.

Once, during normal installation, point the root-owned
/opt/matrix-next/upload-active symlink at a pinned standalone output
with the current launcher. Verify it resolves to the installed launcher.
Install its unit and load the manager configuration before starting the
timer. Keep the timer, credentials, permissions and limits unchanged.
Pack with kit/upload_stage.py pack OUTPUT DIRECTORY PRESENT beside the
approved release.py and upload_switch.py. PRESENT lists store basenames on
the destination. Transfer that folder into private root-owned staging. Run
kit/upload.sh stage DIRECTORY DIGEST with the printed manifest hash. This
checks the archive and closure and registers a gcroot for this output.
Use kit/upload.sh bootstrap OUTPUT once before the first thin service
build with --thin --upload OUTPUT and live --unit matrix-next-upload.service.
Later builds keep the selection. A return across that first boundary installs
the legacy unit again. It follows current and uses the old service's uploader.
The separate link and roots stay for re-entry. Rehearse the actual pinned
reader on each candidate's fresh copy before switching the service.

Use kit/upload.sh forward OLD NEW or kit/upload.sh back NEW OLD.
For each change under the host gate lock, import upload_switch and call
switch(previous, candidate) with approved absolute standalone store Paths.
Record the selected path and returned launcher. The link is the boot decision.
Reconcile a lost receipt with the same pair. To return, reverse the arguments
and set returning=True after inspecting any failure. Neither direction clears
failures, starts a job or reloads systemd (a reload can shift the first deadline).
If busy, release the lock and defer. A timer racing the rename gets one complete
launcher. Keep both closures pinned for any such job and through rollback.

Verify the link, timer deadline and invocation, service and edge identities
and observe the next scheduled result. Keep job outcomes distinct from switch
receipts. Advance the reader before a new backup format and rehearse both
directions. Changes to unit policy or timer require normal installation.

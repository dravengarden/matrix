# Switch a verified page on the running service

Host gate integration, pending independent read. It uses the existing root-only
component socket and the same immutable file index as startup. No HTTP control
or new service binary. Enabling the socket once is a separate settings release
under the existing quiet rule. Use an empty, root-owned 0755 component_updates
directory on the pages filesystem, traversable by the service. Do not share it
with the Pack gate, a boot selection or an archive. The running service must
support the separate bundle list. Earlier pages still use the original path.

Keep the existing release scope, exact base and test receipt, adapter generated
with the service contract, asset publication, transfer hash and prior-generation
checks. Under the same host release and cleanup locks, refuse any interrupted
change. Stage and sync immutable root-owned directories first. Run the following
inside the independent gate unit, with trusted paths only.

1. Import page_switch from this installed directory alongside check-pages.py.
   Use switch(config, boot, pid, expected, target, preflight, verify). Supply the
   Path to the private source configuration, the parsed JSON credential **loaded
   at service start** (its page is the socket anchor), that unit's MainPID, the
   expected SHA-256 of the source configuration, and the absolute staged page
   directory. Keep the credential private. Do not use a newly read source file
   as a substitute for the boot credential.
2. preflight(path) must run the existing host preflight including placement,
   unit checks and the current service's --check-config as the service user
   with a private credential. Raise on failure. This runs for the return and
   candidate before the first change. Keep the browser smoke and compatibility
   checks against the actual service. No quiet, ledger copy or upload window.
3. verify(page) must raise on a changed service invocation, wrong index, worker
   or list bytes at the edge, failed health, counts or sign-in page. A failed
   check restores the prior shell with the new tab's files and checks it too.
   A failed return or uncertain reply leaves page.pending. Block other releases
   until switch with target=None and fresh unit evidence finishes recovery.
   It reconciles the durable configuration, even if the service restarted.
4. For manual return call the same function with the previous page. Keep the
   effective directory it returns pinned, along with its source and the return
   path. If page points at a generated payload, its sibling source names the
   original page for commit and predecessor lookup. Assemble from the effective
   files and history. Preserve that page across service releases. Record the
   usual release receipt only after success.

Run test_page_switch.py with PAGE_PAIR=/absolute/old:/absolute/new inside
unshare -Urn using two assembled copies with the same asset origin. Use a
private TMPDIR on that filesystem. The integration rehearsal uses the
slow_guest fixture and two actual old-off pages in a private network namespace.

# Observed Cargo targets during Session cleanup

Cleanup retains the directory opened during each successful bounded Cargo marker
probe, rather than retaining only its pathname. Collection admits at most 128
marked targets and finishes before any removal. Exceeding that limit preserves
all candidates and releases their handles; the existing directory traversal
limit remains separate.

The first complete scan is a bounded process-local retry plan shared by cloned
cleanup workspaces. Ordinary I/O errors retain all observed target handles and
the successful-target cursor. Retrying does not rescan, adopt same-path marked
replacements, or reconsider completed targets whose markers have been removed.
New targets appearing after admission are outside that plan. Successful overall
completion releases it; a later explicit invocation can observe a new Cargo
build. Failed collection admits no plan and has no cleanup effects. The plan is
not durable across resident restart and establishes no launch-time ownership.
A [durable continuation](plugin-session-cleanup-continuation.md) nominates only
the original root for a restarted writer-admitted Machine; it never serializes
this plan, and the restarted cleanup scans targets afresh.

Linux collection opens each pending directory and candidate relative to the held
Session-root descriptor using `openat2` with `BENEATH`, `NO_SYMLINKS` and
`NO_XDEV`. It enumerates each opened directory through its own descriptor and
retains only root-relative pending names. Linked ancestors, mount points
(including same-device bind mounts), missing paths and nondirectories are skipped
before marker reads. Other errors, including unsupported kernels, fail collection
before removal without a pathname fallback. These flags follow the
[Linux interface contract](https://man7.org/linux/man-pages/man2/openat2.2.html).
Non-Linux Unix keeps its explicitly weaker pathname fallback.

A filesystem regression replaces a pending ancestor with a link and refuses
linked and escaping paths. An ignored fixture runs explicitly in a private mount
namespace, binds same-device directories over both an ancestor and a direct
target, checks refusal, preserves their original Cargo artifacts and clears a
separate ordinary target. This is scan-time mount admission; the additional
removal-time rules below apply to candidate descendants.

Before removing contents, cleanup checks the candidate's pathname against its
retained directory handle and revalidates its markers through that handle. A
missing, symbolic or replacement directory, or withdrawn marker, produces a
distinct target-change refusal. The broker retires this cleanup instead of
retrying against the replacement. The original Session-root observation and
worker process-exit proof remain required.

Linux content access uses the candidate's `/proc/self/fd` directory, not its
mutable pathname. Identity checks surround child removals. A target rename after
a child check cannot redirect that child operation into a replacement target.
Previously the scan remembered only eligible pathnames, so a later replacement
could receive the recursive removal even when it carried no Cargo markers.
Returned cleanup paths still use the logical worktree location.

Linux recursively opens descendant directories with the same restricted
`openat2` flags. It compares each opened child with the observed device/inode,
then rechecks its original target-relative directory identity around entry
operations. Enumeration uses held directory handles; nondirectory unlink uses
`unlinkat` in the held parent, without following links or requesting directory
removal. A directory rename after a file check cannot redirect that unlink into
the replacement tree. Descendant replacement, missing directories and mount
crossings produce the target-change refusal and retire cleanup. A private mount
fixture covers a same-device descendant bind both before and after opening its
original handle, preserving foreign and original underlying artifacts.

Before unlinking a nondirectory entry, Linux retains an `O_PATH | O_NOFOLLOW`
handle opened with the restricted resolve flags. This observes the node itself,
including a final symlink, without reading contents, opening a device or waiting
for FIFO peers. While that handle is held, cleanup revalidates the parent and
opens the current name again to compare device, inode and file type. An observed
replacement, disappearance or file mount crossing retires cleanup before unlink.
The [Linux interface](https://man7.org/linux/man-pages/man2/openat2.2.html)
explicitly allows retaining the final symlink with these flags. Two transient
leaf handles do not retain an unbounded per-file registry.

Fixtures replace original files and links with new files, links, directories or
missing paths after the identity handle opens; original and replacement objects
remain intact. A FIFO-content fixture without a writer finishes under a bounded
test wait. Actual private-namespace mount fixtures also cover same-device file
binds before and after the identity open. The parent is checked again before the
leaf comparison, so the existing ancestor-rename fixture now preserves its
original artifact as well as replacement contents.

Linux defers the two root eligibility markers until the content walk finishes
successfully. The walk streams entries and skips root marker names; nested files
with those basenames remain ordinary content. After the walk, finalization pins
both regular marker objects with restricted `openat2`/`O_PATH` opens, validates
the bounded tag, and retains at most two extra handles for the current target.
A successful marker unlink is recorded before any later fallible check. Retry
can therefore finish cleanup's own partial marker removal without requiring
both markers to remain present, and without repeating the content walk.

Every finalization attempt checks that previously removed names remain absent
and pending names still identify the pinned original regular objects. It reads
the remaining tag through its pinned regular object and revalidates its bounded
signature. Recreated, replaced, linked, missing or mounted markers, changed
Session/target identity, and withdrawn tag eligibility refuse before additional
unlink effects. Newly inserted content after the walk is outside finalization
and is preserved. Returned paths describe completion of the original observed
walk, not a guarantee that concurrent writers have left the directory empty.

This is ordered process-local finalization, not a transaction or crash-resume
journal. Progress does not survive resident restart. Marker removals and the
final identity comparison/name unlink are not atomic; concurrent contents and
same-node marker mutations are not frozen. A hung filesystem call is outside this
guarantee (see the pass budget below). Non-Linux ordering and pathname fallback
remain unchanged.

Removal admits at most 64 descendant levels and one million content entries
across all candidate targets in one pass. It retains the target and descendant
directory structure: no final directory-name unlink follows an identity check.
Actual fixtures verify retained descendant inodes, removal of file links without
touching their referents, replacement after the leaf check, and the 64/65-level
boundary. Bounds can refuse after partial effects.

### Pass time budget

One cleanup pass has a wall-clock budget: 5 minutes for the read-only scan and 30
seconds for the removal phase. Time is checked only between bounded steps: before
each scanned directory, before each content entry, and before each target.
It is never checked inside marker finalization, so the two-marker progress record
cannot be cut between its steps. An expired pass fails with
`CleanupDeadlineExceeded`, which is an ordinary retryable failure and not a
`CleanupRootChanged`/`CleanupTargetChanged`: nothing is rolled back, the retry
plan and handles are kept, files already removed stay removed, and the broker
retries with its normal backoff, releasing the handles after eight consecutive
failures of a nominated Session. The scan keeps no progress between passes, which
is why its budget is generous: a short one could stop a very large tree from ever
being scanned. The budget bounds how long a pass holds the Session's lifecycle gate
and a blocking thread over a long walk. It does not interrupt a system call that
never returns (a dead network mount, say), and non-Linux pathname fallback checks
only the scan and the gaps between targets. Bounds count entries; this bounds time.

Cleanup clears eligible files and retains directory structure on Linux. Non-Linux
Unix retains only the target itself and its previous recursive pathname fallback.
The returned paths identify cleared targets, not removed directories. Both Cargo
markers are cleared with the other contents, so a second pass skips unmarked
directory structure; a
later Cargo build can recreate markers and artifacts in the same directory.
Real filesystem tests retain an open handle and check its device/inode against
retained directory after cleanup, repeat cleanup without markers, then recreate
ordinary Cargo contents and clean again.

Real-filesystem fixtures cover same-path marked and unmarked replacement,
ancestor replacement, disappearance, a symlink to the original object and marker
withdrawal. A deterministic unit seam replaces the target after the child check
and verifies that Linux leaves replacement contents intact. It is not exposed
through any production CLI, environment variable or IPC frame. A 129-target
fixture preserves all candidates; the exact 128-target limit succeeds. Ordinary
cleanup, root replacement, FIFO markers and reset/process-exit fixtures remain
part of the Machine gate.

This is a scan-time target observation, not continuous Session/worktree ownership
from launch or terminal deletion. It does not establish a reader/writer lease or
an atomic tree snapshot. Retaining directory structure avoids directory-name
unlink races. The final nondirectory identity comparison and name unlink are
still not atomic: a
replacement nondirectory in the original held parent can be unlinked. A rename
after verification may permit effects on the held original object before refusal;
there is no claim of an atomic tree snapshot or a freeze on mounts/renames.
A hung system call and continuous launch-time ownership remain separate gaps.
Non-Linux Unix targets retain pathname content access with identity checks and
do not claim Linux descriptor anchoring. A refusal may follow removal of some
original contents; prior effects are not rolled back.

Workshop activation, native conformance and process-preservation receipts are in the
October 5 release.
The subsequent retained-directory release
records adoption of content-only cleanup and removal of the final name unlink.
The bounded-scan release
records root-relative Linux scan admission and actual bind-mount acceptance.
The descendant-handle release
records recursive handle-based content removal, retained directory structure and
mounts introduced before/after child opens.
The leaf-identity release
records nondirectory handle retention, replacement refusal and actual file-mount
acceptance before unlink.
The marker-finalization release
records retention of eligibility across partial content I/O errors and successful
retry before root marker removal.
The retry-observation release
records process-local retention of original target handles and successful-target
progress across retries, replacement refusal and exact Workshop preservation receipts.
The marker-progress release
records resumption of cleanup's own partial marker removal, original-marker
identity checks, late-content preservation and actual marker file-mount refusal.

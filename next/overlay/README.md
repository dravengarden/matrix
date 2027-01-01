# Two systems on one main

Outside `next/`, main is the old system. Nothing there changes because of the
new one, so every old build keeps its inputs. The new system is the same tree
with `next/overlay/files` laid over it, and `next/`.

- **Repair the old system** as always: change files outside `next/`, run
  `just verify`, build, release.
- **Work on the new system** in a composed worktree. There `web/`, `src/`,
  `plugins/` and `tests/` are the new ones, and every command of `next/` and
  `tests/next-release` runs as it is written.

```sh
next/overlay/compose /absolute/new/directory     # a worktree of the new system
# work, commit, merge a branch of the new line, test and build in it
next/overlay/split COMMIT_OF_THAT_WORKTREE       # commits it here, on top of main
git worktree remove /absolute/new/directory
```

**A finished piece goes to main with one command**, from any checkout of main:

```sh
next/overlay/land matrix/next-my-piece        # several pieces at once work too
next/overlay/land --no-push matrix/next-my-piece
```

It takes the newest main, merges the piece, runs the quick tests that the
change reaches (`related`), commits under `next/` with `[skip ci]` and pushes
main forward. It refuses anything else, and says what to do. It runs no browser
case and builds no release: those belong to the piece and to its release.

`compose` gives the same commit for the same source on every host. It continues
the line of the new system, so a branch of that line merges in the composed
worktree like before. `split` wants a commit that holds what main has now. If
main moved on, it names the commit to merge first. The overlay stores each file as
`NAME.overlay`, so that no tool takes it for a manifest. `old` names the commit the
overlay was cut from and `new` the last commit of the new line.

For the page, its adapter and their shared inputs, landing and the release
type step run `next/tools/check-page`. Run that command in the composed
checkout to reproduce a failure. `next/overlay/test-related` checks selection
and rejection of a failing page check without building either product.

A change to an old file reaches the new system too, also when the overlay
holds that file: `compose` joins both changes. If they conflict it fails and
leaves the marks in the worktree. Resolve them there, commit and `split`.
A change that only the new system needs belongs in a composed worktree.

**Never run `git merge origin/main` in a worktree of the new system.** It
succeeds and puts the old text back in every file of the overlay. To bring in
main, run `next/overlay/compose` in a checkout of the new main and merge the
commit it prints (the second word) into your work:

```sh
git merge "$(next/overlay/compose /absolute/new/directory | cut -d' ' -f2)"
```

`split` refuses a commit that holds main itself, files that still hold conflict
marks, and files that went back to the old text (`OVERLAY_DROP=1` when meant).

`next/overlay/check [BASE]` says which side a change touches and compares the
derivations of the products.

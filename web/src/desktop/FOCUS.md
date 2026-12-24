# Desktop focus and keyboard contract

Desktop is a Vim-first productivity surface. Mobile does not load this focus
controller, command registry, or shortcut guide.

## Hierarchy

Keyboard focus has three levels:

1. pane: Sessions, Prompt, Conversation;
2. region: Top Bar, list/editor/transcript or Prompt's Plan, Queue, recovered Drafts (only when present) and Composer;
3. item: a session, queued prompt, draft, or transcript entry.

DOM integration uses `data-desktop-pane`, `data-desktop-region`, and
`data-desktop-item`. A region may mark its preferred real focus target with
`data-desktop-focus-default`. Mouse focus and keyboard navigation update the
same controller state.

The Top Bar is a workspace region, not a fourth pane. Its actions do not need
focus: `␣T` opens the Top bar group and the next key runs Run Configuration
(`R`), Usage (`U`), session verification (`A`), Provider update (`N`, only
while a newer compatible release waits) or Reload (`L`) directly; each
control shows its `␣TR`-style slot. Compact (including the context reading),
Clear and Stop belong to the Conversation's floating dock. `Mod+Shift+.`
and `Mod+Shift+L` target the focused Conversation or its bound Prompt
(editor included), and `Mod+.` stops from anywhere. The Prompt keeps a
disabled/active Stop slot only when its bound Conversation dock isn't
visible. `␣TF` opens the session's Replace or Fork form; Branches & lineage
also offers a new fork even when there are no related sessions yet. Focusing
the bar (`␣TT`, or Ctrl-K from a pane) is mutually exclusive with Sessions,
Prompt, and Conversation: pane-header chrome clears, the bar itself takes the
shared focus fill plus the universal zero-layout-shift perimeter focus frame,
and only the focused control receives the keyboard cursor. Do not set
`color: primary` on the Toolbar; `color="inherit"` children would then all look
selected. Ctrl-J returns to the last visible region of the pane that still owns
`focusedPane`.

## Core interaction laws

These rules are the canonical Desktop-mode primitive contract. New controls,
modals, product modes, and shortcut hints must reuse them rather than creating
component-local keyboard semantics.

**Keyboard first.** Desktop is designed from the keyboard outward: every
button, toggle, choice and menu entry has a keyboard path from one of the
primitives below, and its slot is drawn on the control (see "Shortcut slots
and bars"). A control whose keyboard path is not designed yet is not done.
Pointer affordances are a second way in, never the only one. When chrome is
tight, collapse a control family into one keyboard-reachable control (a
"Choice menu", below) rather than dropping its keys or its slot.

### The primitive set

Every Desktop surface is built from the same six primitives. Learning them is
learning Matrix; a new feature only picks which ones it uses.

1. **Modes.** A text field or Vim Insert owns its keys. `Esc`/`Ctrl-[` leaves
   it for Normal on the owning item or region; `i`/`Enter` goes back.
2. **Motions.** `J/K` vertical, `H/L` horizontal, `gg/G` ends,
   `Ctrl-D/U/F/B` pages, in every list, tree, reader, tablist and form.
3. **Item verbs.** On the focused item: `L`/`Enter` open, `I` edit or
   rename, `M` move (Move pick), `S` settings, `O` order mode, `Shift-J/K` reorder.
   Rename is an inline title transaction on the focused Session, folder, Draft
   row or work tab, not an exclusive modal (see “Inline rename” below).
   In Sessions, `gh` toggles details Peek and `za` toggles a linked parent's fold.
4. **Leader.** `␣` then one key for everything else (below). Its slots are
   drawn on the controls they run.
5. **Labels.** When a choice is among many visible targets, the targets get
   letter labels for the next key instead of fixed numbers: `␣␣` opens a
   session, `'` (Vim's mark jump) moves the cursor to a row of the focused
   list, and the leader inside a modal labels every control of that modal.
   Labels are scoped to one list or one modal, appear only while armed and
   are painted by `DesktopHintLayer`; there is no page-wide hint layer.
6. **Direct chords.** Only established semantics: `Mod+Enter` send/confirm,
   `Mod+S` save, `Mod+Z` Undo for a live notification outside text editors,
   `Mod+.` stop, `Mod+Shift+P` palette, `Mod+/` help. While an input,
   Composer or Draft editor owns focus (including Vim Normal), its own Undo
   keeps the key and the toast's cap dims. The Undo button is still clickable;
   `␣SU` opens Undo history even after the notice expires.

Components declare commands through `useDesktopCommand` (with a `sequence`
for leader keys) and draw slots with `LeaderKeycap`/`DesktopShortcut`; they
never read raw keys. `desktopKeyIntent` decides ownership first.

### Leader

`Space` (`␣`) arms the leader wherever Matrix owns the key: Vim Normal,
lists, the reader, tablists and chrome. `Cmd+K` (macOS) / `Alt+K` arms the
same layer from Insert and native fields, where Space must type. Space never
arms inside text fields or native toggles, during IME composition (Space picks
a candidate), on auto-repeat, with a modifier (`Ctrl/Cmd+Space` switch input
sources, `Shift+Space` pages), inside an exclusive modal or menu, or in Resize
mode. A consumed Space also swallows its keyup, so a focused button is not
activated; `Enter` still activates buttons.

Once armed, like which-key it waits: `Esc`, a pointer press, window blur or
the next key ends it; `Backspace` climbs out of a sub-layer. After 180 ms the
which-key panel (`DesktopLeaderMenu`) appears bottom-right with every key that
runs in the current focus, the focused surface's own actions first under
"Here". At the same instant every on-screen leader slot lights
(`data-shortcut-state="active"`), so the panel is optional for a user who can
already see the key. Entries are clickable.

Groups follow LazyVim: a group key (`␣T`) opens a which-key layer whose
commands run from any focus, because the group is their scope; `Backspace`
returns to the root. A grouped slot is drawn as one keycap (`␣TR`) and lights
both at the root and inside its group. New families of actions become groups
rather than taking the last free root letters.

A leader slot is one keycap holding the glyph and the key: `␣N`, never
`⌘K → N`. At rest it is `available` while its scope owns focus and
`inactive` otherwise; armed, it is `active`. A leader key has one meaning per page (a Session or a Draft, see "Context
keys" below);
scoped editors may each register it in disjoint regions (`␣/` in the Composer
and in a queued-message editor), and the focused one runs.

| Key | Meaning |
| --- | --- |
| `␣␣` | Switch session: rows get letter labels (home row first, flat displayed order); press one to open it and land in Prompt |
| `␣⇥` | Previous Session or Draft (Alt-Tab) |
| `␣O` | Recent: the jump list of opened Sessions and Drafts (see "Recent") |
| `⇧ ⇧` | Switch: sessions waiting for you, then Recent; also while typing (see "Recent") |
| `␣[` `␣]` | Previous, next tab (see "Tabs") |
| `␣1`…`␣9`, `␣0` | Open the nth tab, `␣0` the tenth (always tabs; approvals answer under `␣A`) |
| `␣B` + `D/O/R/L/A` `P/K/U` `<` `>` | Tabs group: close this, others, right, left, all; pin, keep, reopen; move |
| `␣R` | Rename the current Session in its Navigator row (on a Draft: cursor to the document title) |
| `␣N` | Create (Session / Draft / Folder) |
| `␣K` | Command Palette & global fuzzy search (sessions, docs, commands, `:theme`) |
| `␣P` | Focus the Prompt canvas as it was (active buffer, Vim mode, and caret kept) |
| `␣I` | Return to New Prompt in Insert at its caret, ready to type (Vim's `i`; without Vim, focus) |
| `␣C` | Focus Conversation |
| `␣S` + `1/2/3` | Sidebar views: Workspace, Automations, Trash (focuses the sidebar) |
| `␣S` + `S/Z/N/M/P/U` | Sessions group: focus the sidebar, fold (the button beside Create), new folder, move session, organize by project; `U` is Undo history, this device's undoable changes from the last 24 hours (LazyVim's `<leader>su`) |
| `␣T` + `R/U/A/N/L/T/F` | Top bar group: run config, usage, verify, Provider update (only while one is available), reload; `T` focuses the bar; `F` forks the Prompt target into a side session |
| `␣L` `␣Q` `␣D` | Toggle/focus Plan, Queue, Drafts (`␣L`, `␣Q`, and `␣D` toggle their panel open/closed symmetrically; `␣D` exists only when recovered drafts are present) |
| `␣V` | Show the code Review in the work pane and focus it; while Review is shown, `␣V` is the Review group (`␣VV` focuses Review) |
| `␣G` | Reveal and unfold Background work at the transcript tail; if no dock exists, open the inspector |
| `␣W` + `W/R` | Window group: cycle regions, Resize mode |
| `␣W` + `N/L/T/P` | New work-pane tab, layout menu, Prompt target menu, Plan as tab |
| `␣Z` + `S/P/C/Z/A` | Fold group: fold Sessions / Prompt / Conversation, Zoom/restore focused pane, expand all panes |
| `␣,` | Settings |
| `␣X` | Extensions: the installed Plugins' resources for the open session (VS Code's Ctrl+Shift+X) |
| `␣.` | Reconnect now (only while a Retry control is shown; `.` repeats) |
| `⌘R` / `Ctrl+R` | Reload into a ready new version while the update bar offers it (also its Retry/Cancel); otherwise the browser reloads |
| `␣A` + letter | While an approval waits: answer it (`Y` once, `A` always, `N` no, `C` change course, `X` never; `F` focuses a question's form; see "Approvals") |
| `␣U` + `E/W/T/Z` | Interface group: Source / live preview, readable width (a Draft), Theme picker (`␣UT`), Stage Zen (`␣UZ`) |
| `␣/` `␣F` | Slash, reference or attach a file in the Prompt canvas (one file picker) |
| `␣J` | Run next (Composer) |
| `␣M` | More formatting menu (Composer and Draft) |
| `␣R` `␣H` `␣E` | On a recovered document: cursor to the title, history, export Markdown |

The root keeps what is pressed most (switching, creating, focusing, the
editor's insert actions); families live one layer down in groups, LazyVim
style: Sessions `␣S`, Top bar `␣T`, Window `␣W`, Fold `␣Z`, Interface `␣U`, Tabs `␣B`.
A surface group doubles its key to focus the surface (`␣SS`, `␣TT`) and
holds the surface's own buttons, so a header control is reachable without
first moving focus there.
A group opens only when one of its commands can run in the current focus
(Interface needs the Prompt pane or an open Draft; Sessions and Top bar run
from anywhere) and otherwise leaves its key to the root meaning. New families
become groups instead of taking root letters. Free Session root letters: `E`, `Y` (used by Draft actions). Inside a focused Conversation reader, bare `y` copies the message in view (rich HTML + clean plain text) and `Y` copies it as raw Markdown.

#### Vim in text fields

With the Vim setting on, every native Desktop text field (titles, names,
searches, settings; `vim/inputVim.ts`) is a small Vim buffer, like the
CodeMirror editors. A field focused by a click or `Tab` types (Insert);
`Esc`/`Ctrl-[` enters Normal: the field turns read-only, so no input
method starts marked text, and a one-character block is the cursor.
Normal has `h l 0 ^ $ w b e W B E f F t T ; ,` (and `j k gg G` in a
textarea), `x X D C s S r ~ p P`, `d c y` with a motion or doubled,
`u`/`Ctrl-R`, and `i a I A`. Keys a single-line field has no use for
pass to its surface: `j`/`k`, `Space` (the leader), `Enter`, `Tab`,
`Esc`, and inside a dialog the tab digits, `[`/`]` and `gg`/`G`. So in a
dialog `Esc` goes Insert → Normal → closed, and `J/K` leave the field
for the next row in Normal; the Draft title's `Esc`/`j`/`Enter` return to
the body. Yanks also go to the system clipboard. A field opts out with
`data-desktop-vim="off"`; read-only pickers are not fields.

#### Vim configuration

Settings → Workflow → Vim config holds a vimrc subset per device
(`vim/vimConfig.ts`, `cowboy:vim-config`): `map`/`noremap` and their
`n`/`v`/`x`/`i`/`o` variants, plus `set timeoutlen=<ms>` (default 1000,
like Vim). Default config is `inoremap jj <Esc>` so `jj` leaves Insert out of
the box—including under active CJK IMEs where a fresh `j` → `j'j` composition
is aborted cleanly while normal pinyin (`ji`, `wo'j'j`, or pauses past
`timeoutlen`) stays untouched. "Leave Insert" switches between `Esc`, `jj`,
`jk` and `kj`. CodeMirror editors apply every mapping through codemirror-vim;
native text fields honour typed Insert escape sequences only, removing the
already-typed prefix as Vim does. Unsupported lines are listed with their
line numbers and skipped.

#### Context keys

What the current page owns needs no prefix beyond the leader. The open
Draft's own actions are root keys (`␣R` title, `␣H` history, `␣E` export) rather
than a `␣D` group, exactly as the Composer's insert actions are in a
Session. A letter may mean different things on the two pages only when the
pages are never mounted together, declared with `surface: "session" |
"document"` (`␣R` Rename / Title); registration still
rejects any other overlap. The current page's actions are listed first in which-key, under
"Here". which-key lists only keys that can run now; a key that cannot run
here appears dimmed only when it belongs to the focused surface (an empty Composer's Send), so Session-only keys (Conversation, Plan, Queue, the Prompt and
Conversation folds) are absent from a Draft page. Inside a focused surface
the same principle drops the leader entirely: in the Sessions list Vim's
fold keys run the tree: a row with linked children takes `za` (toggle),
`zo` (expand) and `zc` (collapse) for its own fold. On other rows `za`
runs the sidebar fold button (`␣SZ` elsewhere). `zM` closes and `zR`
opens every folder regardless of the cursor row. `gh` is the local
Normal-mode details Peek command; it also appears in which-key's “Here”
as a bare chord (not a leader continuation).

The shortcut audit (`tools/cdp-shortcut-audit.ts`) lists every visible
control without a slot. A control is either given one, covered by its
group's slot (the History/Explore toggle's `V`), reached through an item
verb (row menus and grips), or is not a control at all: read-outs such as
the status line's mode and pane segments render as text, not buttons.

#### Review view

The work pane (the Conversation pane) shows one of two views of the Session,
named by the `Conversation ␣C | Review ␣V` tabs in its header
([docs/desktop-code-review.md](../../../docs/desktop-code-review.md)). Both
stay mounted: the transcript keeps its reading position behind Review, and
Review, once opened, keeps its files and cursor behind the Conversation (it
stops polling while hidden). The view is remembered per Session on this
device and is never synced.

- `␣V` shows Review and focuses it. While Review is shown `␣V` is the Review
  group (the group rule above), whose `␣VV` focuses Review from any focus.
- `␣C` and the Conversation tab return. `Esc` never leaves Review: reading
  code presses it constantly (leaving Visual, closing a popover, cancelling a
  search), so it only unwinds Review's own layers.
- Review's Send and Agent actions append to the Prompt and focus it,
  unfolding a folded Prompt; Review stays shown beside it.
- An agent's or a link's reveal request shows Review, as live navigation only.
- The transcript's bare keys (`V` History/Explore, `F` Follow, `P` Page
  Index) do not run while Review is shown; the palette explains why.
- The approval dock belongs to the work pane and stays under either view.
- While Review is shown the status line's pane segment reads `REVIEW`.

The workbench has two regions, `review.navigator` and `review.document`;
`Ctrl+H/L` move between them and the Prompt. The Navigator's tabs (Changes,
Files, History, Worktrees) are a Matrix list: `J/K`, `gg/G`, `Ctrl-D/U`, `zz`, `'` labels, `L` or
`Enter` opens (a folder expands), `H` collapses or goes to the parent, `[`/`]`
switch the tab and `/` filters (`Esc`, `↓` or `Enter` return to the list). The
Document is a read-only codemirror-vim buffer with the Desktop Vim runtime and
the user's vimrc; Insert is refused. Review adds, per editor and below any user
mapping of the same keys: `]c`/`[c` hunk, `]f`/`[f` file over the complete
change queue (the Unread filter does not change it), `]u`/`[u` unreviewed
file, `]d`/`[d` the next problem the Inspector places, `gO` the outline in
the Inspector, `K` hover (a popover at the cursor; `Esc` returns), `gd`
`gD` `gy` `gI` `gr` definition, declaration, type definition,
implementation and references (one location opens, several open a menu; a
jump keeps the file it left as a tab), `gt`/`gT`/`{n}gt` file tab, and `Enter` (Normal or Visual), which
appends the lines with their location to the Prompt and focuses it, unfolding
a folded Prompt. The Review group (`␣V`, while Review is shown): `V` focus,
`C`/`F`/`H`/`W`/`G` Changes/Files/History/Worktrees/Pull request, `X` what to review (the
Session's default, its project checkout, linked, bound or same-project
sessions; per device, and choosing never moves the Agent), `,` Review
settings, `D` unified or split diff (per device; in a split the new side
holds the Vim buffer and the old side follows its scroll), `Z` the whole file or the patch's context in diffs, `O` the outline, `]` fold the Inspector, `K` run a project check, `A` compare against, `U` unread only, `M` mark
reviewed (the focused row, else the open file), `S` send and stay, `E` explain in a fork, `R` ask a fork for a managed
review (both take the focused Navigator row, else the open file), `Q` close
the file tab, `P` keep it, `[` fold the Navigator. Desktop has no other Review layout.
From 1320 px of Review width the Inspector (`review.inspector`) sits on the
right with the open file's Outline, Hunks, Problems and Details; narrower, it
folds and `␣VO`/`␣VI`/`gO` open it inset. Its rows are a Matrix list and
`Enter` moves the Document's cursor to the row. Problems are the latest
project-check findings: a source file places them on its lines, a
working-tree diff only through the verified projection (owned buffers, the
complete patch, never a `committed:` comparison); otherwise they are listed
but not placed. A review asked with `␣VR` adds its findings to Problems once
the fork's call completes: placed while the file is unchanged since the ask,
listed as stale after an edit, and counted on the file's Navigator row.
`␣VK` runs the declared check, only for the Session's own
worktree. In History `L` opens a commit's files and their diffs open as commit tabs;
`H` returns to the commits. In Worktrees `L` reviews a worktree: one a
session owns as that session, an unowned one on this Service's Machine as a
worktree context. In Pull request the Session's bound PR lists its files (20 a page; `]f`
walks the page, `␣VM` marks a file viewed in the synced progress), or a
picker lists the account's PRs by relationship and state and takes a
number or URL; choosing one binds it as the phone does. PR patches stay in
memory, so PR tabs are not restored after a reload. The Navigator's edge drags, and Resize mode (`␣WR`, `Tab`)
reaches it as `review-navigator`. Below 900 px of Review width the Navigator folds to a rail and `␣VC`/`␣VF`
open it inset; `Esc` or `H` at its root closes it.

Undo/redo stay with the editor (`u`/`Ctrl-R`, `Mod+Z`/`Mod+Shift+Z`).
Numbered session slots (`Alt/Option+1…0`) are retired: labels replace them,
so Option+digit types its character again in text fields.

#### Recent

`␣O` opens Recent, Desktop's jump list (Vim's `Ctrl-O`): the Sessions and
Drafts this device opened, newest first, without the current one, from
`sessionVisits.ts` (per device, never synced, absent on Mobile). It opens
on the previous item, so `␣O` `Enter` equals `␣⇥`. `1`–`9` (physical
top row or keypad) open a row at once; `J/K`, arrows and `Tab` move, `gg`/
`G` jump, `L` or `Enter` open and `H` or `Esc` close. Opening lands in the
Prompt (a Draft's body), or the Conversation when Prompt is folded. With the
`Alt+K`/`Cmd+K` prefix, release the modifier before `⇥`: `Alt+Tab` and
`Cmd+Tab` belong to the operating system.

Shift Shift opens the same list as a switcher: up to five sessions waiting
elsewhere (approvals and questions, longest first, snoozed ones left out),
then Recent, nine rows in total and no filter. The cursor starts on the
previous item, so `⇧ ⇧` `Enter` is Alt-Tab whatever is waiting. Rows are
fixed while it is open. A row is one line: digit, the sidebar's own state
glyph (live, unlike the order), Provider, title and project, then the sidebar
fact line (model, machine, account, badges) in a fixed column and the waiting
reason or age. An age under a minute is left out. It works from Insert because Shift types nothing.
`doubleShift.ts` counts only two clean taps within 300 ms: another key, a
modifier, a hold, a pointer press or a composition starts over. It observes
and never consumes Shift, so an input method still toggles as usual. Open
layers, menus and an armed leader keep the keyboard. Editor & Keys has the
device-local off switch.

#### Tabs

The tab bar is the top row of the main area, above the top bar, and holds
the Sessions and Drafts kept open on this device (`workspaceTabs.ts`; per
device, never synced, absent on Mobile). It is a recessed rail: the
selected tab has the page's own surface and an accent on top, so it reads
as the page rising out of the rail. The top bar below keeps the session's
title and controls. The item on screen always has a tab. The Session tab key is the root row
in the Sessions tree: folded descendants live on that root's stage, never in
the top tab strip. A detached or separately filed child owns its own tab.
Older saved child tabs merge into their root, preserving pins. Recent visits
and the numbered slots likewise address roots; the stage retains child focus.

Like VS Code and Zed, browsing does not pile tabs up. An item opened from
the sidebar, `␣␣`, Recent or a link takes the one *preview* tab (italic
title), and the next item opened replaces it. Typing in the item, a double
click on the tab, `␣BK`, pinning or moving it keeps the tab. A new tab
opens right of the tab it was reached from. Pinned tabs lead the strip,
are narrower, show a pin instead of a close button and survive every bulk
close; only closing that one tab removes it.

Keys follow LazyVim's buffers. `␣[` and `␣]` step to the previous and next
tab and wrap (`[b` / `]b`). `␣1`…`␣9` open the nth tab, and each of the
first nine tabs shows that slot. The digits always mean tabs; approvals never borrow them
(they answer under `␣A`, see "Approvals").
`␣B` opens the Tabs group, whose slot ends the rail: `D` closes the
current one (delete buffer), `O` the others, `R`/`L` those to its right or
left, `A` all of them, `P` pins or unpins, `K` keeps the preview tab, `U`
reopens the last closed tab (undo), `<`/`>` move the tab. Closing the
current tab returns to the most recently visited tab that remains, else its
neighbour; the last tab does not close. Closing a tab never stops, deletes
or hibernates its Session or Draft. `␣⇥` and `␣O` keep working across tabs
and closed items alike.

The pointer has the same commands: click selects, middle click closes,
double click keeps, drag reorders inside the pinned or the unpinned group,
the wheel scrolls an overflowing strip, and the context menu offers Close,
Close Others, Close to the Right, Close to the Left, Close All, Pin/Unpin,
Keep Open, Reopen Closed Tab and Rename (Session or Draft). The menu acts on
the tab it was opened on and shows the `␣B` slots when that is the current one.
`I` on a focused named tab starts the same inline rename. Double-click still
keeps a preview tab; it does not unexpectedly rename it.

No direct chord is bound: `Ctrl+Tab`, `Ctrl/Cmd+W`, `Cmd+Shift+[`/`]` and
`Ctrl/Cmd+1…9` all belong to Chrome (see the collision policy). The tab
bar has no additional focus region; focused tabs are items of Top bar, and
its `␣B` slot covers every tab.

#### Move pick

Filing an item is a Vim-style pick on the Sessions tree itself, not a
dialog. `M` on a focused row, or `␣SM` from anywhere (the focused row,
else the current Session or Draft), arms it: the Sessions header becomes a
single Move strip with the item's title and Cancel; the rest of the page
darkens, and the tree shows folders
(all open) and the moving item (unfilled dashed outline). `Top level` is
the first destination row, not a separate action. Each valid folder has a
standard keycap in its chevron slot, in tree order, home row first
(`A S D F G H J K L`, then `Q W E …`, then `Z X C …`). Past 26 destinations
all labels are two keys. The current folder has a muted current caption;
it, the moving folder itself and its descendants have no letter. Activity
badges remain visible but inert.

The focus-layer Status Bar reads `MOVE` with `a–z File here`, `⌫ Clear`
and `Esc Cancel`. A complete letter or pair files the item and restores
the tree, revealing the item where it went; `Esc` or Cancel leaves without
moving; `Backspace` clears a half-typed pair; other keys are ignored. Clicking
a lettered row also files it. Move pick files into folders only; tab order
uses `<` / `>` and drag on the tab strip. Mobile keeps the Move to… dialog.

### Rich text

Formatting is never a leader sequence. Like Obsidian and every document
editor, it is a direct `Mod` chord, live only while an editor owns focus
(keycaps are inactive elsewhere and light when the editor is focused):

| Chord | Format |
| --- | --- |
| `Mod+B` / `Mod+I` | Bold / italic |
| `Mod+Shift+X` | Strikethrough |
| `Mod+Shift+E` | Inline code |
| `Mod+Shift+K` | Link |
| `Mod+Shift+7` / `8` / `9` | Numbered list / bulleted list / checklist |
| `Mod+Alt+1` … `3` | Heading 1–3 |
| `Mod+Z` / `Mod+Shift+Z` | Undo / redo (the editor's own) |

Deviations from Obsidian are audit-driven: `Mod+K` is the macOS leader and
Chrome's search elsewhere, so links take `Mod+Shift+K`; `Mod+E` is Chrome's,
so inline code takes `Mod+Shift+E`; `Mod+Shift+H` is Chrome Home on macOS, so
highlight, quote, code block and the rest stay in `␣M` More and the palette.
Off macOS `Mod` is Ctrl: plain `Ctrl+B`/`Ctrl+I` keep their Vim meaning
outside Vim Insert, while Shift/Alt chords always format. On layouts where
AltGr is Ctrl+Alt, `Mod+Alt+digit` may type a character instead.

### Product letters ignore case; Vim motions do not

Bare contextual product shortcuts (`F` Follow, top-bar `R`/`U`/`A`/`L`/`C`/`X`, run-config mnemonics) match the physical letter with
or without Shift. They are not a second Shift-modified command. Vim regions
keep case: `g`/`gg` versus `G`, and list/transcript `j`/`k`/`h`/`l`. Modified
chords (`Mod+Enter`, `Shift+J`, and transcript `Shift+V` History/Explore) still require their exact Shift state.

### One truthful shortcut state machine

Every live shortcut slot uses `ShortcutKeycap` and exactly one state:

- `inactive`: the chord will not execute now because its focus scope does not
  own input or its action is currently unavailable;
- `available`: pressing the displayed chord now executes the advertised action;
- `active`: a transient command owner is engaged, such as an armed prefix, an
  open overlay's launcher, or another pending keyboard mode.

`active` is not a synonym for selected, pressed, current, or focused. Tabs,
segmented choices, selected rows, and toggles communicate those states through
their own MUI semantics while their usable shortcut remains `available`.
Business-disabled controls keep their native disabled treatment and explanation;
their keycap becomes `inactive` because the chord cannot execute. The DOM must
expose the same truth through `data-shortcut-state`; opacity or color alone is
never the state model.

Global shortcuts are available without first focusing a region and stay visible
as quiet embedded slots. Context shortcuts become available only when their
owning region or modal owns keyboard input. Opening an overlay may make its
launcher `active`, but commands underneath that exclusive overlay become
inactive even if they were previously focused.

Availability must come from the same focus and business predicates used by the
dispatcher; visibility, hover, and selection are not substitutes. A live slot
must update on focus transfer, editor entry, pending async work, and overlay
ownership in the same render that changes command execution. Shortcut-guide
tables are explicitly reference material (`data-shortcut-reference`), not live
slots, and must not be copied into an action surface as an availability claim.

### Activation, confirmation, and escape

- `Enter` opens, selects, or activates the focused non-destructive item.
- `Mod+S` saves Queue/Draft edits. `Mod+Enter` sends/queues a new prompt or confirms a consequential action. A
  confirmation must never also accept plain Enter.
- `Esc` unwinds exactly one innermost transient state: pending chord, Vim Insert
  or reorder mode, popover, modal, then product mode. It does not skip levels.
- Leaving a dirty transactional edit may ask for discard confirmation, but only
  after editor-owned modes have returned to plain Normal. Confirm discard still
  uses `Mod+Enter`; `Esc` keeps editing.

### N-layer focus and shortcut stack

The workspace, modals, popups and leader form an arbitrarily nested stack,
not a binary "dialog open" flag. Each new overlay registers its stable ID,
kind, label and live hints with the shared focus-layer registry
(`desktopLayerFocusStore.ts`; UI primitives use `KeyScope.tsx`'s same registry).
Only the top layer owns the keyboard, including global commands. A lower
layer keeps its state and focus position but its keycaps and claims become
inactive. The only leader exception is the immediately underlying surface's
reachable leader slots: they are actions of the armed leader itself, not
permission for that surface's local keys to run.

An unconsumed, fresh, plain `Esc` pops exactly the top layer, revealing the
previous layer and its shortcuts without resetting its cursor. An IME
candidate or a more local editing mode gets its own `Esc` first; a held or
modified `Esc` never unwinds multiple layers. Click-away/backdrop dismissal
also belongs to the top layer. Closing or updating a covered layer cannot
promote it or change the live layer.

The persistent Status Bar stays visible **above every scrim and popup**, even
if Zen hides it at rest. It describes only the top layer (for example,
`POPUP · NEW WORK TAB`, `MODAL · SETTINGS`, or the current leader group) and
that layer's live hints. The workspace mode and hints return only when the
stack is empty.

### Unified Luminous Halo Focus — focus vs selected visual law

The single paint source is `../ui/primitives/focusStyles.ts` (shared
`UI_FOCUS` tokens; [design-system spec §3.6](../../../docs/design-system-spec.md#36-unified-luminous-halo-focus--focus-vs-selected-visual-law)).
Use the same optical signature everywhere: an opaque 1px accent hairline,
a tight soft outline cushion, and a restrained luminous bloom (Light 18%,
Dark 28% `accent.focusHalo`). Geometry is in physical CSS px and the
hairline, not the bloom, carries contrast.

- **Surface:** `uiFocusSurfaceSx` — reserved 1px border, outer 2.5px/20%
  cushion, 12px blur; retain the overlay elevation.
- **Region:** `uiFocusRegionFrameSx` / `uiFocusRegionSx` — reserved 1px edge,
  **inward** 1.5px/22% cushion and 10px blur. Keep docked region frames
  pinned above their children and non-interactive, including single-region
  pane promotion. Modal mini-cockpit panes use the same tier.
- **Item:** `uiFocusItemSx` — inset 1px `border.focusItem` hairline, 2px/18%
  cushion and 8px blur. Use `clipSafe: true` for flush rows (inset 2.5px
  cushion and inset blur); reserve a real scrollport gutter for outer halos.
- **Control:** `uiFocusControlChromeSx` — 1px `border.focus` ring, 3px/18%
  cushion and 8px blur, with inset-safe geometry in packed strips/tabs.

Focus moves with **zero layout shift**. Only paint transitions with
`UI_MOTION.fast` (`border-color`, `box-shadow`); forced colors use a
system Highlight outline/border, not a shadow. Actual keyboard focus
(the transient `j/k` or arrow cursor) receives the item treatment and
`accent.softBg`. A currently open, checked or selected row that does **not**
own focus has a soft selected fill and **no focus border or glow**.
A checkmark or active shortcut keycap may describe state; neither is focus.

The same distinction applies to Vim Normal cursors. While the editor actually
owns native focus (including its non-editable command sink) and the overlay
stack is empty, its block is solid `accent.solid` with `accent.onSolid` text.
On blur or whenever `data-desktop-overlay-active` is non-empty, the CM6 block
is a resting neutral ghost: 22% `text.muted` fill, a 1px 52% `text.muted`
outline and a transparent **duplicate** glyph, at full opacity. The actual
document character stays visible. Native Normal-mode fields use the same
muted selection tint with legible text; native `::selection` cannot draw an
outline and paints the actual glyph. Insert's native caret and its IME
ownership remain unchanged.

### Popup vs modal separation

- A **Popup** stays on the workspace's visual plane. It never dims or blurs
  the background; its only raised treatment is `surface.panel`, the full
  luminous surface tier (reserved 1px edge, soft cushion and optical bloom),
  `UI_RADIUS.panel` (8px) and `shadow.overlay`. Covered popups release the
  focus ring. An anchored popup measures the space above and below the
  trigger, flips to the other side when needed, and caps its height at
  `min(availablePx, 62dvh)`. Reserve at least 36 physical px for the bottom
  Status Bar (more when its actual height requires it), plus a viewport
  margin. Keep the heading stationary and scroll the rows internally with
  `ScrollEdges`; the cursor must scroll into view on every move.
- The which-key **Leader is a Popup**, anchored to the bottom-right usable
  viewport, not a modal or a frosted glass layer. It has the same perimeter,
  material, compact keycaps and bounded internal scrolling.
- A **Modal** is a hard keyboard isolation layer and a separate visual
  plane. Its backdrop uses the active theme's `surface.scrim` (cool, airy
  light or deep atmospheric dark) and `surface.backdropBlur` (currently
  `blur(4px)` across built-in themes). Both MUI Dialog and `ModalLayer` use
  this material and the luminous surface tier. The Status Bar stays above the backdrop. Invisible
  click-away hosts of Popover/Menu never use the modal material.

### Vim motion and focus ownership

Within a keyboard workbench, `J/K` moves vertically between fields or items and
`H/L` moves horizontally between choices or adjacent panes. Reader-like
surfaces add `Ctrl-D/U` for half-page motion, `Ctrl-F/B` for full-page motion,
and `gg/G` for the two ends. A visible shortcut bar is a live legend for these
surface-owned motions. Text inputs and CodeMirror own unmodified input; active
IME composition owns every key before workspace navigation. The one exception
is the explicit workspace prefix, which works from native inputs and all
CodeMirror Vim modes after composition has ended.
Chrome shortcuts stay with Chrome whenever Matrix has no matching command. Do
not install a blanket keydown shield for Find, Open, Downloads, address-bar,
tab, window, reload, zoom, or DevTools actions. The narrow intentional
overrides are specified in the collision policy below.
While an editable field owns focus, the workbench motions become inactive and
the field/search owner may become active. Input-with-options fields are the
exception: their list motions stay available via Control. `Esc` only unwinds its innermost
editor or overlay state; it never arms workspace navigation. Returning to Prompt
through the workspace prefix preserves Insert/Visual mode, selection, and caret.

### Input-with-Options Navigation (`Ctrl+HJKL`)

Every Desktop filterable input paired with a list, tree, popover or option menu
uses the same motions as its Normal-mode `h/j/k/l`, without first leaving Insert:

| Key | Action |
| --- | --- |
| `Ctrl+J` / `Ctrl+K` | Move to the next / previous option |
| `Ctrl+L` | Descend, expand, advance scope or open the highlighted option |
| `Ctrl+H` | Ascend, collapse, return to the previous scope, or clear/close at the root |
| `Ctrl+D` / `Ctrl+U` | Move half a page down / up |

Use `commands/inputPickerNavigation.ts` for physical motion identity. A focused
picker must call both `preventDefault()` and `stopPropagation()` for these
chords, including at the edges and when the result list is empty. Declare its
motion claims (`data-desktop-claims`) so the capture-phase workspace router
(`regionMotionKey`) yields before local handling. A picker is not a new
workspace region, and it must not send the cursor to another pane.
An exclusive floating picker is its own key scope: disable the dock's
underlying slots, not the popup's local hint strip. MUI Autocomplete gets
this grammar automatically from the Desktop popup dispatcher
(`commands/menuNavigation.ts`): it keeps the input's DOM focus and moves
MUI's actual active descendant. A plain search paired with a MUI MenuList
declares its list ID with `aria-controls`; the same dispatcher keeps and
paints its active descendant while typing. Other searchable/tree pickers
keep their own hierarchy and use the input-picker motion port above.
Letters in Insert are never menu typeahead or workspace motions, even
when the results are empty.

Use **Control**, never Command, for these bindings. On macOS, `Cmd+H` is
intercepted by WindowServer (Hide App), `Cmd+L` focuses the Chrome/Safari
address bar, `Cmd+J` opens Chrome Downloads, and `Cmd+K` is Matrix's
Insert-mode leader prefix. The same Control grammar works on macOS, Linux
and Windows: `chromeShortcutPolicy.ts` explicitly exempts these intentional
Vim overrides. On Windows/Linux, some of these Ctrl chords otherwise invoke
Chrome; the focused picker consumes them as a scoped exception rather than
introducing a new global/browser collision. No OS-reserved Command chord is
needed. All other browser/OS chords retain their owner.

The generic workbench must not import the product command router. A live
Desktop embedding of `FuzzyPicker` supplies the `desktopInputPickerKeymap`
port from `inputPickerNavigation.ts`; isolated Storybook scenes use the
same Control motion table with their local native composition lifecycle.

### Global IME-Safe Shortcut Architecture

The send delivery picker owns a scoped command registry shared with mobile
hardware keyboards. `Alt+Enter` opens it (v4 L73: `Mod+Enter` always sends/queues); arrows or J/K navigate,
Enter or fresh Mod+Enter activates, Mod+. opens Stop, and Escape restores the
captured editor selection. A disabled focused mode cannot fall through to
another action. Alt+Enter inside the picker is consumed without submitting.
On non-editable picker rows, composition Enter is intercepted at capture solely
to prevent MUI MenuItem's implicit click. This does not prevent native editor
composition or change the editable-field IME contract below.

New Desktop key handlers classify a keydown through `desktopKeyIntent`
(`commands/keyIntent.ts`) before binding anything. It returns exactly one owner:

- `ime`: `isComposing`, the CM6 composition store, or a native-input
  composition (tracked document-wide from `compositionstart` until 50 ms after
  `compositionend`) owns the key. Do nothing and never `preventDefault()`; for
  `Esc`, only stop propagation so the modal underneath does not close.
- `text`: an unmodified key aimed at a native field or editor. An IME marker
  (`Process`, 229, dead/text-service keys) there is `ime`, not text.
- `command`: a bindable key with its physical identity (`j`, `G`, `1`, `[`,
  `Escape`). Modified chords become commands once no composition exists,
  even when an idle CJK source labels them Process/229. Non-editable chrome
  and the Vim Normal sink resolve physical letters and digits.

Do not compare `event.key` letters or digits in Desktop handlers or add another
local `isComposing`/229 check; extend the classifier and its tests instead.
`desktopImeOwnsKey` is this classifier's `ime` answer, and a component-local
handler reads `shortcutKey(event)` (`null` while an IME owns the key, else the
physical key) instead of `event.key`. macOS input sources label keys on
dialog buttons and lists `Process`/229 even with no field focused; those
labels never disable a shortcut there.

An active composition owns 100% of shortcut keys, including modified chords:
no shortcut handler may call `preventDefault()` during composition or its
post-commit hold. Outside active composition, Normal mode, lists, modals,
buttons, the reader, `Ctrl+HJKL` and `Mod+*` chords always resolve shortcuts
from physical `event.code` through `desktopKeyIntent`, `shortcutKey`,
`workspaceCommandKey`, `regionMotionKey` or `inputPickerMotionKey`. Never
bind a letter through raw `event.key` or reject a chrome shortcut merely
because `keyCode === 229`. Unmodified marked text in editable fields stays
with the input method. The separately configured Vim Insert escape mapping
belongs to the editor, not the workspace or picker shortcut router.

### Modals

Every global Desktop modal — pickers, the Command Palette, inspectors, forms
and confirmations — is centred on both axes of the workbench by the single
`ModalLayer` (scrim + placement). A modal never positions itself and never
wraps its `Overlay` in a sizing box: `Overlay` owns the size tier
(`compact`/`wide`/`workspace`), `ModalLayer` owns placement, so nothing can
drift off-centre. Non-modal floating panels (the leader which-key panel, a BTW
side question) are not modals and keep their anchored placement.

Every Desktop dialog runs one grammar, implemented once in
`commands/modalNavigation.ts` and read from the dialog's DOM, so a new dialog
needs no keyboard code. It is Vim's two modes:

- **Insert**: a text field owns every key. `Esc` or `Ctrl-[` leaves it for
  Normal with the cursor on that field (its outlined box); a composing IME
  keeps `Esc`. A dialog therefore never closes from inside a field.
- **Normal** (anywhere else):

| Key | Action |
| --- | --- |
| `J` / `K` | Next / previous row; lands on the selected tab of a tab row, else the control nearest in x |
| `H` / `L` | Left / right inside the row (tabs, a field and its button, the button bar); on a row with nothing beside it, the top tabs |
| `1`–`9` | Pick that top tab (each tab shows its digit); the cursor stays put unless it was on the tabs |
| `[` / `]` | Previous / next top tab |
| `gg` / `G` | First / last control |
| `I` / `A` / `Enter` | Edit the field under the cursor (`A` at its end) |
| `Enter` | Activate the control (opens a picker or select; toggles a checkbox) |
| `Mod+Enter` | Confirm (the dialog's primary action) |
| `Esc` | Close |
| `␣` / `Cmd/Alt+K` | Dialog leader: a letter on every control |

Rows come from geometry: controls whose vertical centres share a band are
one row. A read-only input is a picker, not a field. A region with its own
keymap (tree, listbox, editor, `[data-desktop-keys='own']`, an exclusive
popover) is one stop on the way and keeps its keys once focused; Recent and
the destination tree are such regions. A dialog that already runs this
grammar itself marks `[data-desktop-modal-keys='own']`: the control center
(digits and `[`/`]` for sections, `J/K` rows, `H/L` choices, `Esc` from a
field to its row). A dialog without its own shortcut bar shows the grammar
for the current mode in its footer (`DesktopModalKeyHint`). The one exception is a launcher whose
only purpose is typing a query, the Command Palette: its search is marked
`data-desktop-escape="close"` (and `data-desktop-vim="off"`), arrows move
the highlight, `Enter` runs and a single `Esc` closes, as in every
command palette. `Ctrl-[` explicitly enters its Normal list mode without
closing the launcher (see [Command Palette](#command-palette)).

**Confirmed session-action waits.** Clear, Trash moves and live-session
deletion keep the originating confirmation (and its target/consequences)
mounted until acknowledgement or failure. Its primary action becomes an
inline pending action; `Mod+Enter`, the opening/repeat chord and other action
controls are inert while pending. The same header × and fresh Esc cancel an
unsent request, including one awaiting hydration. After dispatch × and Esc
cannot dismiss it, and backdrop click cannot bypass that fence. The modal
status strip remains owned by that layer; on settlement the existing modal
host restores focus. Actions without a surviving confirmation use the same
compact decision shell. Do not replay a sent request after a lost reply.

### Create

**Desktop entry points.** The sidebar header carries a plain action chip
`[+ ␣N]` (no dropdown caret) next to Filter. `␣N` (or a click) opens the
Create dialog directly on its Session form; Folder is picked from the
dialog's Type tabs. The new item lands in the folder
under the sidebar cursor, else the focused folder, else the first. Each
folder header also has a ghost row action `+` (new session in that folder),
shown on hover and while the cursor is inside the folder.

Create is the reference dialog for the grammar above. It opens in the title
field (Insert). `Esc` puts the Normal cursor on the title; `1` `2` `3` pick
Session, Folder or Browser from anywhere in Normal and `[` / `]` step them
(with Vim off, or off a text field, `H/L` also step them; with Vim on, `H/L`
keep intra-field cursor motion in a Vim Normal field), so `Esc 2 I` makes a
Folder and edits its name. Browser (a standalone remote browser, chg-9c8gx3)
appears only while the Service gate `browsers.standalone` is open; its form is
Name, an optional https Start page, the Machine (hidden when only one can run
it) and a one-line network notice. Creating it adds a Sessions-tree row in the
dialog's folder and opens the browser as a workspace tab; in its frame every
key belongs to the remote page until the browser release chord. `K` reaches the tabs, `J` walks the fields down to
Cancel and Create, `I` edits, `Esc` closes, `Mod+Enter` creates from either mode. The hint row
under the tabs names only the current mode's keys, and the tab digits light
in Normal. Pointer activation still selects and focuses the title in one
step. The Cancel `Esc` keycap is inactive while a text field owns `Esc`.

#### Create-Session Auto-Insert & `␣I`

A newly created Desktop Session immediately enters Prompt Insert mode at the
New Prompt caret, ready to write. No extra focus or mode command is required.
`␣I` is the primary advertised entry for writing in Prompt, returning to its
New Prompt buffer in Insert. `␣P` focuses Prompt without changing the active
buffer, Vim mode or caret.

### Run configuration

Run configuration (`␣TR`) is a workbench, not a form: it fills the window
less a 24 px margin (`DesktopModal fill`). The short panes stack in the left
column, Agent over Tools, and Context takes the full-height right column,
where Link sessions is the inline session tree (search, fold, toggle in
place) rather than a field that opens another dialog. One column on a
narrow window. Each pane scrolls on its own; pane order is Agent, Tools,
Context. Its panel is an exclusive region with its own keymap
(`runConfigNavigation.ts`), the same Vim grammar specialised for settings:

| Key | Action |
| --- | --- |
| `J` / `K` | Next / previous field in the pane (a Provider option or the presets is one field; other controls form rows by geometry) |
| `H` / `L` | Change the field: step a choice or the Model, a switch off / on, a disclosure closed / open; else move beside |
| `[` / `]`, `Ctrl-H` / `Ctrl-L` | Previous / next pane (brackets wrap); each pane keeps its cursor. Brackets leave the session tree; a focused picker keeps its claimed Control motions |
| `gg` / `G` | First / last field of the pane |
| `1`–`9` | Apply that recommended preset (of the pane holding the cursor) |
| `A` `M` `E` `C` `F` `P` | The option with that letter (Model opens its list) |
| `I` `S` `W` `T` `N` `U` | Context: Installation, Subscription, Project, Fork from, Inherit, Uncommitted changes |
| `R` | Toggle Replace / Fork from the header |
| `Enter` | Open a Select, toggle a switch, press a button |
| `Mod+Enter` | Apply the Agent draft; in Replace or fork, replace (`Mod+Shift+Enter` forks) |
| `␣` | Dialog leader: a letter on every control of every pane |

Agent options are a draft: presets, `H/L` and the letters change what the
pane shows, not the running agent, so stepping through choices never
switches its model (and context) once per key. Each changed field is tinted
and names the agent's value (`was Opus 5.5`); `Mod+Enter` or Apply sends the
changes together, the model first, and waits for the agent to acknowledge
them. With unsaved edits the first `Esc` only warns; a second discards them
and closes. Tools and linked sessions still save as they change.

The Run Configuration pane-motion router must honor `data-desktop-claims`
before handling its own capture-phase motions. In the inline Link sessions
tree/filter, `Ctrl+H/J/K/L` and `Ctrl+D/U` belong to the picker; use `[` /
`]` in its Normal mode to leave the tree for another pane.

**Replace or fork** (Context pane) configures the new agent in the same
grammar: its installation, subscription and project, the target's presets
(`1`–`9` in that pane) and every option it offers as one field each
(`J/K`, `H/L`, its letter), all visible at once on any Provider. A changed
field names what the new agent would otherwise start on. While the form is
open the Context pane takes the larger share of the window and puts the form
beside the session tree, held in view as the tree scrolls. From anywhere in
the form `Mod+Enter` replaces this session and `Mod+Shift+Enter` forks; the
Agent draft's `Mod+Enter` does not reach into it. Presets and letters act on
the pane holding the cursor.

The field under the cursor is shaded with a leading bar and its pane is
outlined. A switch disabled while its change saves keeps the cursor: focus
returns to it once it is usable again.

### Shortcut slots and bars

Every keyboard-capable action has one discoverable slot. Fixed controls embed
the slot in the component; contextual item actions anchor it to that action;
navigation-rich workspaces and modals use the shared `DesktopShortcutBar` at
their bottom edge. A simple two-action confirmation keeps `Esc` and `Mod+Enter`
beside the buttons instead of adding a redundant bar. Dense repeated lists may
hide item action slots until that item owns focus, but their header/prefix slots
remain present with truthful inactive states.

A shortcut bar describes only bindings implemented by the surface that owns
it. Do not advertise browser defaults, reference-only examples, or a command
handled by a layer underneath the current modal. Its groups should follow task
order—Navigate, Page, Jump, Commit/Close—and may scroll horizontally instead of
wrapping into a second toolbar. The compact `InputPickerFooter` is the
exception: its short keycap hints wrap within the picker instead of clipping.

**One chrome control family.** A key never floats apart from what it runs:
every chrome action is a `ChromeAction` — icon and keycap inside one visible
chip (quiet panel fill, hairline border, control radius), the same chip as a
`ChoiceMenu` trigger and the Plan/Queue/Drafts tabs. Active = accent tint.
This covers pane headers (Reload `␣TL`, Zoom `␣WZ`, Swap `␣WM`, Detach `␣WD`,
Close `␣WX`), the top bar (Settings `␣,`), list headers (Filter `/`), and
panel actions (Plan as tab `␣WP`). Text buttons and icon buttons never mix
within one bar. In repeated pane headers the keycap is `available` only in
the focused pane and `inactive` elsewhere. A solid primary button keeps its
keycap visible with `Keycap surface="onSolid"` (Send `⌘↵`).

**Keyed controls carry no text.** A control that shows its keycap does not
also spell its name: icon + keycap (+ a count or reading when the control
reports data, e.g. Plan `2/5`, Queue `2`, context `38%`). The name and a
one-line explanation live in the hover tooltip and the accessible name. Each
icon must be distinct enough to learn (Plan checklist, Queue stack, Drafts
note, Steer fork-arrow vs Queue stack). Text stays only where
there is no key and no recognisable glyph.

**Anything that runs is a chip.** Every clickable control in chrome —
including status-line controls (the quota strip `␣TU`, Leader `␣`) and
per-row header actions — draws the chip frame. Plain unframed text is
reserved for read-only status (`NORMAL`, `LIVE`, `GRID:1`).

**Row actions are the exception.** Actions repeated on every row of a list
(folder `+`, folder focus ⛶, a row's edit) never form a standing column of
chips: they are ghost glyphs (no frame, 24px hit area), hidden until the row
is hovered or holds the keyboard cursor. The only persistent row glyph is a
state the user set (the focused folder keeps its tinted exit glyph).

**One state, one glyph pair.** A control that toggles between two states
uses the same glyph family everywhere and swaps glyph with state: enter /
exit focus (pane Zoom, workspace Focus, Zen) is ⛶ / ⛶-exit; expand /
collapse is ⌄ / ⌃. Never invent a second icon for the same idea.

**Tight toolbars shed text, never keys.** When a bar runs out of width,
drop optional text first (Send is an icon + `⌘↵`, not "Send"); never stack
the keycap under the icon and never hide the key. Every control of a bar —
including Stop (`danger` tone) and Send (`primary` tone, solid accent) — is
the same `ChromeAction` chip: same 24px height, control radius and padding;
only colour changes.

**Icons identify, never repeat.** Within one list, menu, palette or toolbar,
an icon belongs to exactly one item. If several items would share a glyph,
give each its own (layouts use their wireframe) or move the shared glyph to
the group header and leave the rows without one. A generic icon repeated
down a list is noise, not information.

**Status is a glyph.** Status words (`Doing`, `Done`, `Failed`, `Fork`,
`Spawned`, `← TARGET`) never take a pill in tabs, pane headers, rows or
menus. One `StatusGlyph` carries the state — a spinning mark while running,
a coloured check / error / pause / hourglass otherwise, a tinted kind icon
for relationships (fork, spawned worker), a target mark for the Prompt
target (a lock when pinned) — and the word lives in the tooltip and the
accessible name. Counts which summarize several states follow the numeric badge contract
below; ordinary structural labels remain quiet. Facts in rows are glyph
badges (see "Row badges").

**Row badge rule.** List rows (pickers, menus, settings lists) render their
badge through `RowLeadingGlyph` / `RowTrailingBadge`: exactly one leading
glyph (the kind icon, or the status glyph when the row has no kind); a status
word becomes a `StatusGlyph` and is not repeated trailing; a `␣…` shortcut
becomes a keycap; only data (versions, counts) keeps a compact pill.

**Top tabs.** Every visible top tab shows its digit: `␣1`…`␣9`, `␣0` for the
tenth. Compact inactive tabs draw the bare digit; the active tab the full
slot.

**Splitters.** A pane boundary is a 1px line with no grip bump; it lights up
as an accent rule after a short hover delay, and shows its readout only
while dragging or in Resize mode (`␣WR`).

**Sidebar views.** The sidebar has no separate activity row: its section
title *is* the view switcher (`ChoiceMenu appearance="title"`). A click or
focused Enter opens the menu listing Workspace, Automations and Trash with
digits `1`–`3`. It is a framed panel-surface chip with a hairline and dropdown
caret. Do not draw a
`␣S` keycap on the title: that opens the Sessions leader group, not this
popup. From the
keyboard, `␣S` always opens the Sessions leader group (`␣S1`–`␣S3` switch
views directly; `␣SS`/`␣SZ`/`␣SN`/`␣SM`/`␣SP`/`␣SU` run sidebar actions) so
the title switcher never hijacks `␣S` away from the rest of the Sessions group.
Rejected: subscript digits, stacked keycaps, a row of boxed buttons, a
segmented bar.

**Hit targets.** Desktop interactive rows and headers are at least 32px
tall (MUI dense list) and the whole row is the target, not just its text;
icon-only buttons are at least 28×28px. Disclosure uses the dropdown
chevron (⌄ collapsed, ⌃ expanded).

**Standalone items.** The Prompt exists only for sessions. A workspace item
that is not a session and not attached to one — a draft document, a remote
browser or desktop, a database — opens standalone: it takes the whole work
stage, with no Prompt pane, no session tab strip and no `+` tab; the status
line says `STANDALONE` instead of `PROMPT → …`. Moving the item under a
session (attach) turns it into one of that session's work-pane tabs, next to
its Prompt.

**Sidebar rows.** Rows spend no width on chrome: no drag grip column (the
whole row drags), the leading glyph sits in the folder chevron's column and
the title aligns with the folder icon.

**Pane minimums.** Sidebar ≥ 240px, Prompt ≥ 340px. Below that the work
stage shrinks instead; a pane's bars never wrap and its row metadata is not
cut to fragments.

**Summaries are dense.** Wherever a session's configuration is summarised
(run-config strip, sidebar rows, pane headers), show only the core: access ·
model · effort. Model names drop the provider family the pane already shows
and read "variant version" (`Gemini 4 Neon` → `Neon 4`, `GPT-6.2-Sol` →
`Sol 6.2`, `DeepSeek V4.1 Flash` → `Flash 4.1`). Secondary switches appear
only when they differ from their default (`Fast`, `Autonomous`,
`No suggestions`); never spend width on "Default · Fast off · Suggestions on".

**Quota telemetry.** The status line shows every account's windows as
percentages, each with its small window label (`5h 74%  W 23%`); accounts
with several groups prefix each group with its name (`Gemini …  Claude …`),
never a single letter. Accounts are separated by a hairline rule with air on
both sides. Reset times live in the tooltip and the `␣TU` inspector.

**Updates.** A new Matrix app version is announced by the update banner
(app scope). A Provider runtime update is not an app update: it never takes a
top-bar pill; it puts an attention dot on Settings and `␣TN` opens Providers.

### Sequential chords

A scoped sequence such as `'` then a row label, or `g` then `g` in a list or
the reader, has a three-state transition:

1. outside its scope, prefix and continuations are `inactive`;
2. in scope, the prefix is `available` and continuations remain `inactive`;
3. after the prefix, it becomes `active` and valid continuations become
   `available` for its documented timeout.

A valid continuation executes and clears the sequence. `Esc`, timeout, focus or
mode change, and any unrelated unmodified continuation cancel it; the unrelated
key is consumed so it cannot trigger a row action accidentally (`g` then `s`
must not send a queued message, `g` then `l` must not open a row). Shift is
case for a label, not a new chord. A modified global chord cancels the sequence
and continues normally, and a modifier pressed on its own keeps it armed so
`g` then `G` still means Shift. Auto-repeat must not turn one held prefix into
a completed double-key command.

The leader is the separate global sequence described above. It does not time
out, and it never escapes an IME composition, modal, menu, or other exclusive
shortcut scope. Releasing the `Cmd/Alt` prefix modifier before the
continuation is optional.

### Approvals

A tool permission, a Provider question or an agent-call approval blocks the
agent, so it is answered where its output is read: the approval dock at the
bottom of the Conversation pane (`DesktopApprovalDock`). The dock is outside
the scroller. It does not scroll away, collapse while reading history, or move
while output streams, and the subject (a shell command in monospace) is shown
in full. While the Conversation pane is folded the Composer draws the same
choices instead (`approvalDockStore`); exactly one surface owns the answer.

The choices keep the Provider's order and wording and are answered under the
`␣A` group with **semantic letters**, mapped from the option's kind so a letter
means the same for every Provider: `␣AY` allow once, `␣AA` always / for this
session, `␣AN` no, `␣AC` change course (decline and tell the agent what to do
instead; opens a text field), `␣AX` never. An option outside these kinds takes
the first free letter of its own label. This works from any focus, the
Composer's Insert mode included (`Cmd/Alt+K` then the keys). Each button
carries its slot, which-key lists the choices by their own labels, and the
status line shows `␣A Answer` while an approval waits. A bare letter is
deliberately not bound: the leader needs three keys, so a key already on its
way down when the request arrives cannot approve it, and approval never
depends on which pane has focus. Letters resolve from the physical key.
Low-risk requests render as one compact row; risky ones (writes outside the
workspace, pushes, deploys, migrations) as a card with the risk tier, the full
command and the choices. A question has no risk tier: its card carries the
question glyph instead. The reserved Answer letters `E F G H I J K L M Z`
never go to a custom option, so a letter keeps one meaning in the group and in
a card's local keys.

A question with a form (options, notes, fields) is answered in the card with
the widget form grammar below. `␣AF` puts the cursor in the form of the
request `␣A` targets (the selected option of the first unanswered question,
else its first option, else the first field); `Ctrl+J` from the transcript
lands on the same control. Its slot is the header's form chip. `Mod+Enter`
submits a complete form; it never approves a tool permission or a call. In
Run Configuration's Context, a form card's answer chips show their letters,
because digits pick options there.

### Widget forms

Request cards (dock, Peek, Context) and published widgets run the dialog
grammar ("Modals") on their own controls; the root owns its bare keys
(`data-desktop-keys='own'`). `J/K` move by rows read from geometry, `H/L`
within a row, `gg/G` to the ends, `Tab`/`Shift+Tab` cycle the root's controls,
`I/A/Enter` edit the field under the cursor,
`Esc` returns a field to Normal and, from Normal, leaves (the dock to its
transcript, an inline widget to its row toggle; Peek and Run Configuration
keep their own `Esc`). An option list is an ordered choice, so each of its
first nine rows draws a stable digit (`1`–`9`, "Choice menus"): the digit
picks that option of the list holding the cursor, and the list's keycaps are
`available` only while the cursor is on one of its options. `Space` and
`Enter` select or toggle the option under the cursor. In a widget, `Mod+Enter`
sends the choice holding the cursor. The widget inspector keeps the modal
grammar and adds the list digits. Layout, density and tone are specified in
[the widget design system](../../../docs/design/widget-design-system.md).

Requests are answered oldest first; the header counts the rest (`1 of 3
waiting`). An answer is shown as taken until the session confirms it: the
choices disable and the chosen one spins. A closed socket retries the answer
until it leaves; an answer the session has not confirmed after ten seconds is
offered again (`permissionResponse.ts`).

A request is on screen only while something is waiting for it. Besides its
`permission_resolved` row it has ended when its id is asked again, when its
tool call reached a terminal status, when the turn ended or when the worker
stopped (`pendingPermissions` in `derive.ts`). An answer nobody is waiting for
does nothing, so such a request must never be drawn as answerable.

## Navigation

Every list (Sessions, the rail, Queue, Drafts) has Vim's view motions:
`Ctrl-D`/`Ctrl-U` move the cursor and the view half a page, `Ctrl-F`/
`Ctrl-B` a page; `zz`, `zt`, `zb` scroll so the cursor row sits at the
centre, top or bottom without moving it.

### Window motion

`Ctrl+H/J/K/L` moves focus to the nearest region left, below, above or
right of the current one, as LazyVim's window keys and vim-tmux-navigator
(`commands/regionNavigation.ts`). Regions are read from the screen: a
candidate must lie wholly beyond the current edge; one overlapping on the
other axis wins, then the smaller gap; candidates sharing at least half as
much of the edge as the best are equals and reading order decides (leftmost
for `J/K`, topmost for `H/L`). From the full-width top bar `J` lands in
Prompt, and in Conversation only while Prompt is folded; from Sessions `L`
passes the thin top bar for Prompt. So `H/L` cross Sessions, Prompt and
Conversation, and `J/K` move inside a column (Composer, Queue, Drafts,
Plan) and up to the top bar. At the edge nothing moves; collapsed panes are
skipped (`␣ZS` `␣ZP` `␣ZC` restore them). Focus moves without any
transition: the focused pane's header and status line already show where it
is, so an extra flash would only add noise. Entering Prompt keeps its Vim
mode and caret.

It works everywhere, Insert included: moving between regions never needs a
mode change first. Vim gives up its Insert `Ctrl-H/J/K` (backspace, newline,
digraph) and macOS text fields their Emacs `Ctrl-H/K`; Backspace, Enter and
`Cmd/Option+Delete` remain. Only a pending Vim command (`d`, `f`, `r`, …)
keeps its next key. Inside a dialog `Ctrl+H/J/K/L` equal its `H/J/K/L`
("Modals"). It yields to the leader, an IME composition, menus and Resize
mode, and to a focused Input-with-Options picker with its own motion claims.
In a Windows/Linux browser tab it claims Chrome's `Ctrl+H` History,
`Ctrl+J` Downloads and `Ctrl+L` address bar (`Alt+D`/`F6` still reach
it); macOS Chrome binds none of them.

- Leader then `P/C`: focus Prompt or Conversation; `␣SS` focuses Sessions
  and `␣TT` the Top Bar.
- Leader then `L/Q/D`: toggle Plan (`␣L`), focus Queue (`␣Q`), or toggle Drafts (`␣D`).
- Leader then `N`, `,` or `X`: create, open Settings, or open Extensions.
  These window-wide entries sit with Sessions, laid out like VS Code with
  its activity bar on top. The docked sidebar has two bars: the activity
  bar, level with the work panes' top bar, holds the views on the left
  (Sessions, the shown one, underlined; then Extensions) and Settings and
  the pane fold on the right; under it the view title bar holds the view's
  name and its own actions, Create and fold. The collapsed rail keeps Create
  at its head and Extensions and Settings at its foot. Every entry is the
  pane fold's capsule: glyph and quiet leader slot side by side, one height
  and one gap, so the keys stay visible at rest and the armed leader lights
  them like every other slot. When a large font size leaves a bar too narrow
  for its slots, the entries keep their glyphs and drop their slots instead
  of clipping (the tooltip, which-key and the palette still name the keys).
  (Two earlier forms were rejected on 2026-10-15: slots hung below or in the
  corner of the icons were clipped and covered the list, and slots stacked
  under the glyphs read as uneven.) Only a drawer-hosted Sessions leaves
  Extensions and Settings in the top bar. The Window group
  `␣WW`/`␣WR` cycles visible regions or enters Resize mode.
- `␣UE` (Prompt pane): toggle the composer between live
  preview and Source mode. Obsidian binds this to `Mod+E`, which both collision
  audits reject — Chrome owns it for the address bar and desktop apps for a
  common editor action — so the toggle lives in the Interface group and keeps
  the `E` mnemonic. It works from Vim Insert, Normal, and Visual
  because the preference is global rather than an edit on the document.
- `␣ZS` / `␣ZP` / `␣ZC`: collapse or expand Sessions, Prompt, or
  Conversation; `␣ZZ` zooms the focused work pane (press again to restore
  the prior layout); `␣ZA` expands all panes. See [Pane collapse](#pane-collapse).
- `␣␣` then a label switches session; `␣⇥` returns to the previous one and `␣O` lists Recent.
- `Mod+Enter` runs the active canvas primary action (send/queue New Prompt or
  Session Draft, open delivery picker on Scheduled Draft, finish Queue edit
  without sending, or open Use-in-Session picker on an independent Draft);
  `Mod+S` saves in place without sending; `Mod+.` stops the current turn;
  `Mod+Shift+P` opens Command Palette; `Mod+/` opens shortcut help.
- `Alt/Option+Enter` opens delivery choices across New Prompt, Session Draft,
  and Queue item buffers. On macOS, no other product action reserves an Option
  letter; on Windows/Linux, `Alt+K` is additionally the workspace prefix.
- In the unified Prompt canvas (`prompt.composer`), leader then `/`, `F`, `A`,
  `H`, `J` opens slash commands, file references, attachments, scheduling or
  queue priority; `␣M` opens More formatting. Formatting itself is direct
  chords (see Rich text). `␣UE` Source mode retains its whole-Prompt scope.
  Empty New Prompt `↑` (or Vim Normal `k`) recalls the just-queued/drafted
  message directly into Insert; Vim Normal `[q` / `]q` walk send order across
  Queue items and New Prompt; `ZZ` saves and closes, `ZQ` discards edits.
- In Resize mode, `H/L` moves the selected split.
- `j/k`, `gg`, `G`: item navigation outside text-editing controls. Conversation
  is a reader rather than an item list, so the same keys scroll by line or jump
  to the oldest/latest output there.
- In Sessions, the filled row is the currently open session only while
  Sessions owns focus; a distinct accent cursor shows the row selected by
  `j/k` for the next `l`/Enter action. Switching to a Conversation tab
  (History/Explore) must un-highlight the session row so the tab is
  the only selected chrome.
- `Enter`: default item action. In Sessions, `Enter` opens the cursor
  session and moves focus to its Prompt editor; `l` does the same for a
  leaf session. Entering Sessions starts on the currently open session.
- A session row with linked children owns `l`/`zo` to expand,
  `h`/`zc` to collapse, and `za` to toggle its child fold. These never
  activate the session or change the cursor. `h` on an attached child
  focuses its parent. The scoped `S` actions menu still uses its own
  `Z` fold verb. The general `za` fold button is the fallback on other
  rows; the folder-wide `zM`/`zR` still work on a linked parent.
- `gh` toggles a sticky, device-local details Peek mode for the sidebar.
  Default off: the cursor row shows only its muted `gh ⌄` button at the
  right of Line 2 (trailing slot on single-line folders/attached children;
  narrow child rows reserve a second line rather than compressing Detach),
  not an exterior action strip. On: the same card extends to contain rich
  session or useful folder details followed by the applicable row actions
  in its footer; it follows `j/k` and other keyboard cursor moves
  immediately, never pointer hover. Clicking another row's `gh ⌄` button
  moves the cursor and the open card there. The pressed `gh ⌃` button
  or `gh` collapses it. The first `Esc` in the list closes Peek,
  and the next retains its usual behavior. Exclusive layers, inline rename
  and Order mode unwind first. `p` remains a legacy list Order-mode
  shortcut, so Peek takes Vim's `gh` instead (without taking `gg` or `gs`).
- Sessions is a folder tree (`docs/sessions-folders.md`); folder rows are
  items like session rows. On a folder row `l` expands and `Enter` toggles.
  `h` is the tree's left motion: it collapses an expanded folder, moves to the
  parent from a collapsed one, collapses every folder from a top-level one,
  and moves from a leaf session row to its folder. `s` opens the row's actions
  (the session Settings modal, or the folder actions modal), `m` opens Move
  to…, `n` creates a folder (inside a folder, beside a session), `a` creates
  a session in the row's directory (nvim-tree's add), `r` (or `i`)
  starts inline rename in Insert, `x` moves to Trash (always after a confirm modal, idle or not — v4 L65;
  Undo stays available afterwards), `f` opens Replace or fork for a
  session that can still choose its next agent (the Run configuration
  cursor starts on that form's first field once it has loaded), and `,` opens the row's
  settings (Session Settings, or a folder's directory defaults). They match
  the letters of the actions modal `s` opens. All are region-scoped bare
  letters resolved from physical codes; none requires opening Peek.
  The Status Bar's Sessions key strip names unhosted verbs while Sessions
  owns focus; a visible expanded footer takes over only its own keys.
- `␣N` and the sidebar Create button create in the current directory: the
  Sessions cursor row's, otherwise the open session's, like a file
  explorer's New File. The Create form shows the directory and can change
  it. A folder's expanded Peek footer also offers `+` (New session here).
- Sessions use `o` to enter or leave Order reorder mode. While pinned, `j/k`
  moves the selected row instead of moving selection: a session that crosses a
  folder header files into that folder, a folder moves among its siblings, and
  `Esc` releases the mode. The trailing three-dot menu retains secondary
  actions such as Rename, Move to folder and Delete.
- `␣␣` labels sessions by their flat displayed order (the one the Mobile
  drawer also renders), never by the folded view; labels show on visible rows
  and in the switcher panel. Rows show no keycap at rest.
- `i`: edit the item when it exposes an edit action.
- `Esc`: close the current transient layer or leave editor Insert mode.
Text inputs and CodeMirror retain their own Vim/IME semantics. Workspace list
navigation must never intercept unmodified keys while a text-editing target
owns focus.
Workspace Vim letters are resolved from physical `Key*` codes so a non-Latin
macOS input source cannot turn `j/k`, `gg/G`, `l`, or `i` into marked text.

### Inline rename

`I` (also the Sessions item's `R` alias or Rename context action) on a
Session, folder, Draft or work tab edits the exact title in place. It retains
its typography, reserved row height and position; it enters Insert with the
whole stored name selected. In the Navigator, the editor fills the available
title lane after the leading glyphs. Secondary detail and row actions yield
only for the active edit; a Session's two lines become one framed editor with
the full-width native input above the in-frame `↵ Save` / `Esc Cancel` controls.
Compact folder, Draft and attached-child rows keep those keycaps at the end of
the same frame. The row's `gh` toggle and joined Peek yield to rename
without forgetting the sticky preference. An attached child's wrapped Peek
line keeps its height while hidden; an inline Peek slot releases its width.
A forcibly reopened narrow Navigator yields action captions
before keycaps. Long stored names scroll horizontally in the field, not the
list. Names do not request browser spelling, correction or form-history
suggestions. There is no exterior row dock or second title while editing.
Work tabs retain their original inline title cell and save/cancel ContextDock.
Plain `Enter` commits, `Esc` cancels the whole one-field transaction (not
Insert → Normal → modal close), and moving focus elsewhere commits changed,
nonempty text. An unchanged/whitespace name restores the label without a
write. Candidate-selection Enter/Esc belongs to the IME, including the
post-composition hold. List motions never run for text focused in this field.
The item cursor is restored on explicit Save/Cancel; blur never steals the
destination's focus.

A palette or leader Rename Session command targets the Navigator row. Reveal
the Workspace view, unfold the row's ancestors and scroll it into view without
navigating away from current work. Only if no title row can render, use a
small anchored cockpit field (same keys), not a centered dialog. The existing
Draft document title is part of the document editing surface; its body/title
navigation and authored-content recovery remain intact. Rename requested from
a Draft's list or tab is the metadata transaction above.

The model still updates optimistically and delivers through its existing
durable mutation channel. The pending cue settles only on the addressed
receipt. An explicit refusal removes just that optimistic mutation and retains
the typed title in a Retry notice; an offline/uncertain delivery retains the
original queued operation rather than blindly authoring a second write.

## Conversation reader

The Conversation header owns the visible `Following`/`Follow` control. It is
session state, not a global top-bar action. While Conversation is focused:

- Page View's question navigator is transient rather than a permanent column:
  `p` opens it as a modal without resizing or covering one side of the reader,
  presents newest pages first, and uses Vim list navigation: `j/k` moves
  the cursor, `l`/`Enter` opens, `h`/`Escape` closes, `Ctrl-d/u` and
  `Ctrl-f/b` scroll, `gg/G` jumps to the first/last row, and `/` focuses
  search. The global status line replaces ordinary reader shortcuts with
  Page-specific shortcuts; the Conversation pane header does not duplicate
  them.
- `Shift+V` toggles the Conversation projection between History and Explore.
  Lowercase `v` enters read-only text Caret mode (below).
- `j/k` scroll down/up by one reading line;
- `Ctrl-d/u` scroll down/up by half a page;
- `Ctrl-f/b` scroll down/up by one page;
- `gg/G` jump to the oldest/latest output;
- `Shift-f` toggles automatic following. Bare `f` never opens a page-wide
  target overlay; Prompt Vim retains native `f<char>`, and workspace actions
  remain discoverable through visible contextual shortcuts and Command Palette.
- `Tab/Shift-Tab` selects the next/previous expandable transcript widget;
- `h/l` closes/opens the selected widget, and `Enter` toggles it. With no
  selection these keys target the widget nearest the viewport centre;
- For a focused message, **Open as document** (`L`, i.e. `Shift+L`) opens
  that message as a standalone reading/annotation tab. The message dock uses
  the document glyph and the short caption "Open as doc", not a Reply action.
  Message-document tabs and their overflow list show the first Markdown
  heading, otherwise the first non-empty readable line, without Markdown
  syntax or excess whitespace. The strip owns ellipsis; the full title stays
  in the hover hint. If history is unavailable, use the originating session
  title followed by " · message", or "Message" without a session.
- `x` on a selected background-task row (a subagent or Call) that can be
  stopped opens that row's Stop confirmation (`Mod+Enter` stops it, `Esc`
  keeps it running). The row draws the key on its Stop button only while it
  holds focus; with no task row selected the key does nothing.
- The Background line at the transcript tail owns its own item motions (see Background line below).

Transcript tool rows use the compact argument lane in
[`docs/design-system-spec.md`](../../../docs/design-system-spec.md):
width-driven visual ellipsis (bounded payload projection, no short JS display
cut), paired `sm` UI title and optically matched mono summary on one baseline.
Adjacent same-identity calls share one count/outcome heading inside the first
row frame, not a new focus target. The Desktop heading shares its first
child's title lane; other children omit repeated titles. `j/k`, widget
navigation, `Enter` and ContextDock act on each original row, including
failed children. Mobile uses one argument line per touch row, a separate
quiet caption heading whose glyph starts a rail through the children's status
dots, and no redundant native tool title.

Any navigation away from the latest output holds following. `G`, or enabling
Following again, returns to the latest output. Under the Single-Home Shortcut
Hint contract (`docs/design-system-spec.md` §3.2), the status line shows only
buttonless reader motions (`J/K`, `Ctrl+D/U`, `Ctrl+F/B`, `GG/G`, `Tab`, `H/L`)
while visible controls own their own keycaps (`V` History/Explore, `F`
Stay/Follow, `G` Latest).

### Transcript Caret and Visual selection

The Stage Conversation reader owns a read-only text cursor inside one rendered
message body, not an editor or a Markdown source buffer. Press lowercase `v`
on a focused message (or the nearest visible message in reading state), or
choose **Select text (v)** in the message's ContextDock. A browser selection
wholly inside a message is adopted as Visual, preserving its direction.
No text map, geometry observer or extra DOM listener is mounted while reading
normally. Entry acquires the message cursor and holds Following.

| Key | Caret / Visual action |
| --- | --- |
| `h/l`, left/right arrows | Move by a text grapheme |
| `j/k`, up/down arrows | Move between painted lines, preserving horizontal X (logical-line fallback) |
| `0/^/$` | Start / first nonblank / end of painted line |
| `w/b/e`, `W/B/E` | Segment words (CJK, prose and code punctuation) / whitespace-delimited WORDs |
| `gg/G`, `{/}`, `Ctrl+D/U` | Message start/end, previous/next block, half-page within message |
| `f/F/t/T` + character, `;/,`, `%` | Find/to character in logical line, repeat/reverse, matching delimiter |
| `v` / `V` | Toggle character Visual / Visual-Line; same mode again returns to Caret |
| Visual `i/a` + `w`, `W`, `p`, `"`, `'`, `` ` ``, `(`, `[`, `{` | Inner / around word, WORD, block, quote, backtick or paired delimiter |
| Visual `o` | Swap anchor and head |
| `/`, `n/N` | Find in this message (Enter locks, Esc cancels), next/previous match |
| `y` (also `yy`) in Caret | Yank painted line; stay in Caret |
| `y` / Enter in Visual | Yank selection; leave text mode |
| Esc / `q` in Caret | Exit text mode to message focus |

Counts such as `3w` and `5j` repeat motions. The Status Line reads CARET,
VISUAL or V-LINE with live count/prefix and local hints. The selection uses
native DOM Selection (so ordinary platform Copy also works); the caret is a
pointer-inert token-painted block. Vim yank writes both the clipboard and the
shared unnamed Vim register: move to Prompt with `Ctrl+H` and paste with `p`.
No editing operators are available.

While text mode owns the reader, bare message, pane, page-index and leader
Space keys cannot leak into the surrounding workspace. Shift+V is line
selection, F/T and other local letters are text-mode strokes. Escape unwinds
search/pending count or prefix, then Visual → Caret → message focus → reading;
it does not arm the leader. Native IME, platform/browser chords and spatial
`Ctrl+H/J/K/L` retain their owners. Blur, pointer clicks outside the search,
pane/session/projection changes and covering exclusive layers release mode
and its DOM resources without moving focus back.

## Desktop bundle recovery

Desktop installs a small pre-module recovery guard in `index.html`. It exists
before React so an obsolete hashed entry or lazy chunk can recover after the
server atomically switches bundles. On a module-load failure it probes the
deployed document, entry and emitted boot closure (including the lazy Cockpit
and its static imports/styles), without waiting for the Service Worker updater.
Unready deployments back off in the same document; probes alone never spend a
navigation attempt. The recovery URL selects separate DesktopApp and
DesktopCockpitShell module identities because WebKit can retain a rejected
import across same-window navigations.

At most three consecutive automatic document replacements are allowed, with
at least one and then two seconds between them. The tab ledger is also carried
in the URL so storage denial cannot reintroduce a loop. It settles only after
the Cockpit has mounted and stayed up for eight seconds, or restarts explicitly
on Retry update. Do not acknowledge boot from the outer DesktopApp's Suspense
fallback: on 2026-12-09 this, plus the unchecked entry-only probe, let a lazy
module failure reload Desktop about 66 times in 18 seconds after a Controller
restart. An ordinary socket disconnect or auth-status retry does not request
module recovery. Mobile retains its separate PWA recovery path.

## Prompt workspace sizing

Plan, Queue and Drafts are independent Desktop regions, not children of
Mobile's shared `40vh` touch scroller. Their headers remain visible as stable
jump targets. Focusing one expands its own bounded list and releases the other
auxiliary lists; focusing Composer releases all three lists so the writing
canvas receives the column. A jump into a manually collapsed region expands it
first and focuses its first item. Editing a queued prompt or draft keeps that
region expanded, focuses the row editor after it mounts, and scrolls the row to
the center without smooth-scroll latency.

Mobile retains its shared capped scroller and fullscreen-first row editing. It
must not load or emulate this focus-driven sizing contract.

## Pane collapse

Sessions, Prompt and Conversation can each be collapsed without changing
product mode. The state is one global, persisted layout preference
(`cowboy:desktop-collapsed-panes`), never per Session, and Mobile never reads
it.

- **Commands.** The Fold group (`␣Z`, Vim's fold/zoom prefix) holds
  `␣ZS` / `␣ZP` / `␣ZC` to toggle Sessions / Prompt / Conversation, `␣ZZ`
  to zoom/restore the focused work pane, and `␣ZA` to expand all panes. The
  Command Palette lists each command as well. Every pane header has a
  collapse control (chevron plus its `␣ZS`/`␣ZP`/`␣ZC` slot) at its trailing
  edge.
- **Keycaps.** Each header and collapsed rail carries its `␣ZS`/`␣ZP`/`␣ZC`
  leader slot, lighting when either the root leader or the `␣Z` Fold group is
  armed.
- **Work-pane invariant.** Prompt and Conversation never collapse together.
  Collapsing the last visible one swaps them instead, so the chord always
  does something visible. Stored layouts are normalized the same way.
- **Collapsed presentation.** Prompt and Conversation fold into a 36 px rail
  on their own edge: chevron, keycap, vertical pane name, and the signals the
  user may be waiting on (Prompt: queued/draft counts; Conversation: the
  Session's live status). The whole rail is one restore target. Sessions
  folds into a 56 px rail that shows the user's folder structure, because a
  column that narrow cannot show titles: expand control, New Session, then
  one labelled entry per top-level folder plus Unfiled (just Sessions when
  there are no folders). Each entry carries one actionable badge (needs
  attention in amber, else working in green; ready and dormant never badge)
  and the group holding the open Session gets the edge pill. Clicking an
  entry opens a menu with real titles, subfolder headings, status,
  and Show all sessions (`␣␣` still switches directly); the rail ignores this
  device's folder folds. The rail head aligns with the 44 px top bar;
  in an installed window-controls-overlay PWA the head becomes a drag region
  and the expand control moves below it.
- **Mounting.** Collapsed panes stay mounted and are only removed from
  layout, so the Composer keeps its draft, undo history, Vim mode and IME
  state, Conversation keeps streaming, and the Sessions list keeps owning
  slot switching and folder state. A Prompt that inherits the Conversation's
  width uses the full available writing canvas.
- **Split.** Beside the full Sessions list, Prompt keeps its persisted pixel
  width. With Sessions collapsed, Prompt and Conversation split the
  workspace evenly by default; dragging or keyboard-resizing that splitter
  stores a separate ratio (`cowboy:desktop-prompt-ratio-sessions-collapsed`,
  25–75%), so neither layout's resize leaks into the other. Both still honour
  the 360 px Prompt and 520 px Conversation floors.
- **Focus.** Collapsing the focused pane moves focus to the remaining work
  pane; restoring one by its command focuses it. Explicit jumps (prefix
  `P/C`, Plan/Queue/Drafts, region focus) restore a collapsed Prompt or
  Conversation first. Collapsed Sessions is different because its rail is
  still a navigable pane: prefix `S` focuses the rail (`sessions.rail`) on
  the folder holding the open Session and keeps the layout; only `␣ZS`
  unfolds the list. Region cycling and Resize mode skip collapsed panes and
  their splitters. `␣␣` (switch session) reveals Sessions so it can label
  them (v4), then lands in Prompt (or Conversation when Prompt is collapsed);
  with nothing to label it falls back to the fuzzy picker.
- **Rail keys.** In `sessions.rail`: `J/K`, `gg`/`G` move between folders;
  `L` or `Enter` opens the focused folder's menu; `'` labels the folders
  for a direct jump. The menu opens on the open Session (or its first) and
  owns the keyboard: `J/K` or arrows move, `L`/`Enter` opens the Session and
  focuses Prompt (Conversation when Prompt is collapsed), `H`/`Esc` returns
  to the same folder in the rail, and its footer lists those keys. MUI's
  first-letter type-ahead is suppressed for `J/K/H/L`. The status line shows
  only the buttonless rail motions (`J/K`, `'`, `L/Enter`) and Switch (`␣␣`),
  while the visible expand button carries `␣ZS`.
- **Pointer.** Dragging a splitter more than 96 px past a pane's minimum
  previews the collapse by dimming that pane and collapses it on release; the
  stored width is kept for the restore. Panes switch instantly: animating the
  width would reflow the Transcript and CodeMirror on every frame.
- **Compact Desktop.** Below 1100 px Sessions already lives in its drawer, so
  `␣ZS` opens or closes that drawer and the wide-layout preference is left
  untouched.

## Commands and help

Commands may declare pane `contexts` and exact `regions`. Those scopes
disambiguate keys: a key runs only the command whose scope owns the focus. The
Command Palette searches every registered command (title, id, group and
description) and runs an explicit pick from any focus, so Toggle Following or a
Top bar action works from the Prompt; only `when` can still refuse it, and the
row then shows its `disabledReason`. Following the Single-Home Shortcut Hint
contract, the status line lists only residual actions available in the current
region that have no visible button keycap on screen (motions, modal/row verbs,
and resize); interactive buttons on the top bar, composer, work tabs, and
control docks display their own keycaps directly.

The Desktop-only shortcut dialog opens from the status-line shortcut slot or
`Mod+/`; `Mod+Shift+P` opens the all-command palette. Workspace destinations use
the single platform prefix documented above. No global product action uses a
bare letter, colon, question mark, comma, or backslash.

### Command Palette

The global palette uses the shared compact fuzzy picker, not a mini-cockpit
of nested modal panes. One search/scope line holds five counted scopes
(All, Sessions, Docs, Commands, Settings); the row grid and preview keep a
fixed modal footprint across scope and query changes. With an empty query,
All starts with up to twelve recent and active review picks, then groups the
remaining items without duplicates; the results scroll inside the palette.
The separate Recent jump list (`␣O`) keeps its nine digit slots.
With a query, the best matching group leads and the shared fuzzy/frecency
score ranks inside each group. The wide preview is a read-only context pane;
it never opens a Session or starts a language adapter. The narrow picker
keeps the icon, title and status; secondary columns yield to actual list width.

- Opens in **Insert**, with the native search caret and IME composition intact.
  `Ctrl-J/K` moves the list cursor without moving the caret; `Ctrl-D/U` pages,
  `Ctrl-H` clears a query (closes if empty), `Ctrl-L` / `Enter` runs the cursor.
  `@/#/>/:` prefix Sessions/Docs/Commands/Settings; ordinary terms, pinyin,
  and the shared `p: m: a: f: is: k:` facets remain searchable.
- `Tab` / `Shift-Tab` cycle scopes in either mode; explicit scope choices
  replace a query prefix without discarding the remaining terms.
- `Ctrl-[` moves from Insert into **Normal** on the results; `j/k` and arrows
  move, `gg/G` jump to the ends, `l/Enter` runs, `h` closes, `/` (or `i/a`) returns to
  search. The scope caps `1–5` choose a scope directly in Normal.
- `'` in Normal assigns letters to visible available rows in list order.
  Their reserved trailing slots appear only while armed. A label moves the
  cursor to its row; it never executes a command. `Esc` cancels labels first;
  otherwise the palette retains the launcher's single-`Esc` close.
- Unavailable commands remain inspectable with a reason but never execute
  and are skipped by ordinary movement while an available result exists.
  Command shortcut caps in results are references, not extra live bindings
  behind the exclusive modal. The compact footer only names local motions;
  the close control owns the ordinary `Esc` cap.

Desktop does not reserve bare `F` for a page-wide target overlay. Focus moves
through the workspace prefix, native focus, contextual Vim motions, and the
Command Palette; Conversation keeps `F` for Following.

Shortcut hints implement the core state machine above with three discovery
levels:

1. global shortcuts are always visible but quiet (leader slots and direct
   semantic chords) because they work without first focusing a region;
2. contextual shortcuts float over their action only while the owning region is
   focused (Prompt subregions and list item actions), so they add no layout
   width and disappear when attention moves elsewhere;
3. modal actions use their surface-owned shortcut bar, while simple
   confirmations show the real confirmation/dismissal chord next to the button.

Top Bar controls show their `␣T` group slot, available whenever the control
itself is enabled. Other embedded contextual shortcuts are the persistent
exception to visibility gating: they keep their one-key badge visible for
discovery, but the shared keycap
primitive must render it as `data-shortcut-state="inactive"` whenever its
owning region is not focused. Once the region owns focus it becomes
`data-shortcut-state="available"` and gains the normal accent treatment. Do not
approximate these states with component-local opacity or colors; all persistent
contextual badges must use `ShortcutKeycap` availability so enabled and inactive
semantics remain identical across Desktop.

Queue and Draft headers show their `'` label trigger; rows carry no ordinal.
Outside the list the trigger is inactive; while the list owns Normal-mode
focus it is available. Pressing it makes it active and paints a letter on
every visible row (home row first, top to bottom). A label focuses that exact
row and clears every label. Cancellation follows the shared sequential-chord
law, so a modified global command such as `Cmd/Alt+K` still arms the leader
immediately. The same `'` works in Sessions and the collapsed Sessions rail.

Inside a modal, `Space` (on a non-text control) or `Cmd/Alt+K` (anywhere)
arms the modal's own leader. Every operable control of the topmost modal gets
a stable mnemonic letter (an explicit `data-leader-key` first, then word
initials, then any free letter), painted on the control and listed in the
which-key panel. The next key activates it the way a pointer would: fields
focus, Selects open, buttons and tabs click. Menus, listboxes and popovers
keep their own keys and never get labels.

## Menus

### Choice menus

A mutually exclusive choice of three or more options in chrome (work-stage
layout, density, sort order) is one `ChoiceMenu` chip, not a segmented row of
buttons. The chip shows only the current choice (glyph and a short label), a
caret, and the leader slot that actually opens it (`␣WL` for the layout).
Omit the slot for a pointer-opened title whose choices have direct leader
paths instead. Two-way
choices stay a single toggle with one slot.

- **Open:** the chip's leader slot, or a click.
- **Inside:** the list grammar below (`j/k`, `gg/G`, `l`/`Enter` apply,
  `h`/`Esc` close); the first row owns the focus ring on open and the current
  choice carries a check and soft selected fill without a focus border.
  Movement scrolls the cursor within the bounded, viewport-aware popup;
  the heading stays visible above the rows.
- **Stable keys:** every option owns a key drawn on its row that never
  changes: `1`–`9` for an ordered set (layouts by pane count), a mnemonic
  letter for an unordered set (Create: `S`/`D`/`F`/`B`). A command menu
  (no current value) shows its glyph on the trigger and no check marks. Secondary commands of the same family sit below a divider
  with their own letter (`Z` Zen in the layout menu) and their global chord,
  if any, as an inactive slot.
- **Muscle memory:** because option keys are stable, the whole chord is one
  motion that never needs the menu: `␣WL4` selects Master + 2 stack.

Stable option keys are the opposite of Labels (core law 5): labels name
dynamic targets for one press and change with the list; option keys name a
fixed vocabulary and never change.

### Vim list grammar

**Every option popup/dropdown on Desktop**, including ordinary MUI
`Select`, `TextField select`, `Menu` and `MenuList`, speaks one list grammar:

| Key | Action |
| --- | --- |
| `j/k` (or arrows) | Next/previous enabled option, with the list's native wrap or clamp |
| `gg/G` | First/last option |
| `Ctrl+D/U` | Half a visible page down/up, clamped |
| `l` / `Enter` | Activate the focused option (or enter a submenu) |
| `h` / `Esc` | Close this popup/submenu only; restore the trigger |
| `h/l` in a horizontal option group | Move left/right; Enter chooses, Esc closes |

Space and native Tab keep their widget semantics; unrelated typeahead
letters and browser/OS chords retain their native owner. A focused text
search uses [Input-with-Options Navigation](#input-with-options-navigation-ctrlhjkl)
instead: Control motions and arrows move options while plain letters type.
All motions use the physical, IME-safe key identity.

`commands/menuNavigation.ts` runs in `DesktopCommandProvider` **before**
the modal/region/workspace dispatch. It resolves the actual option list,
including a portaled list inside an exclusive form, an Autocomplete with
focus still on its input, and a cursor parked on a popup's Paper. The
underlying modal's `data-desktop-keys="own"` does not disable a child
MUI popup. The dispatcher consumes the original Vim strokes before
MUI typeahead, drives native Arrow/Home/End/Escape and existing option
activation/focus restoration, and keeps selection separate from the
visible cursor. It never runs on Mobile.

New MUI menus and selects need **no handler or opt-in**. A custom
non-MUI list in a Popover supplies `data-desktop-option-list`, an ARIA
menu/listbox role and real focusable option rows (add
`aria-orientation="horizontal"` for horizontal choices). A legacy inline
picker can keep its clamped edges with `data-desktop-list-wrap="false"`;
a whole-modal option list may declare `data-desktop-list-dismiss="modal"`
to alias its existing Esc dismissal. Other inline filter lists return to
their linked search on h. Only a picker
with a genuine local cursor, hierarchy, or action grammar may opt out
at its own list boundary with `data-desktop-keys="own"`; keep its existing
motions and declare its claims. ChoiceMenu's stable labelled mnemonics
and session row actions deliberately retain their visible H/L actions
(e.g. Hibernate/Reload or Recovery history); Esc/Enter always close/choose,
and Ctrl+H/L supply the unambiguous close/choose aliases. The shared
delivery registry retains its explicit disabled-action and priority
semantics.

Desktop never renders a native `<select>`: its popup belongs to the operating
system and no page key reaches it. A Select that keeps the platform picker on
touch switches to a MUI list on Desktop. A panel that places its cursor while
it loads stops at the first user input and never steals focus from an open
list. The `option-popups` browser-conformance gate exercises the common
dispatcher, including nested forms and a native MUI Autocomplete; the
trusted Run configuration acceptance exercises the actual Installation
picker by leader and pointer.
A keyboard-first picker (the delivery picker) always paints its cursor row and
names its keys in a quiet hint line, without a divider. In the Composer,
`Ctrl-n`/`Ctrl-p` walk a visible completion list, as in Vim Insert mode.
`Tab` accepts a visible completion; with none, in an empty Composer it takes
the agent's predicted prompt drawn as ghost text (filling, never sending), and
otherwise keeps its editing meaning. It is the editor's key, not a command.

List-row action hints are item-scoped: focusing Queue or Drafts reveals hints
only on the current `[data-desktop-item]`, never on every row merely because the
region owns focus. A badge must describe an actual binding; `L`/`Enter` belongs
on the focused row's Edit action, while unbound pointer actions stay unlabelled.

Never invent a hint for an action that is not wired. Layer T-Action
shares one rested-pointer coordinator and keeps native focus on the real row.
Transcript and inline-rename `ContextDock` retain exterior placement
(`top-end` for Transcript; `right-start` for sidebar rename); see the
four-edge flip and parallel-only clamp contract in
[design-system spec §3.8](../../../docs/design-system-spec.md).

Sidebar Peek instead begins with the inline `gh` slot (immediate keyboard
focus, ~80ms rested hover). Hover is paint-only, revealing the collapsed
toggle but never details or the footer, however long the pointer rests.
Only the `gh` command or toggle click opens the card; sticky Peek follows
the real keyboard cursor. The cursor can keep its open card while one other
uncovered row reveals its hover toggle. Clicking that toggle moves the
cursor and card, rather than turning off sticky Peek. The chevron describes
expansion and only the cursor's sticky toggle is pressed. No information
gain means no rich details (a quiet folder can still reveal its action footer).
The full card has one continuous, opaque token-based surface and perimeter,
the original row's width, no gap, and no second title/action shadow. The
extension is out of flow: below when it fits, flipped above near the bottom,
bounded to all four edges of the pane. In a short pane that cannot fit the
details, retain the same joined footer if it fits; never slide over the title
or clip a copy target. Idle rows keep their existing containment and no
geometry observers or rich mounts. No title occlusion or row reflow.

The extension's info zone passes pointer events through except the explicit
full-path copy controls, and the footer accepts pointer actions. Hover
traversal over the painted extension does not replace its owner with a
covered row's hint. There is no extra focus plane or Tab stop. Hovering an
action swaps the stable single caption inside its footer, not another
tooltip. Prefer a convenient bare key only inside a
clearly owned, non-editor context; then a standard semantic or Vim chord; then
the stable workspace prefix. Global bare product letters are forbidden. Keep
native semantic chords such as `Mod+S`, and put secondary Cowboy-specific
actions in the searchable command palette. Shared modal shells may use the same
visual primitive, but must hide it on the touch product.

### Browser and operating-system collision policy

Not conflicting with Chrome is a core Desktop requirement, in ordinary tabs
and installed PWAs. Every registered command must pass both checked-in audits:
`chromeShortcutPolicy.ts` and `macShortcutPolicy.ts`.

- Chrome tab, window, address-bar, history, download, bookmark, navigation,
  reload, print, find, zoom, and DevTools chords are unavailable to Matrix.
  Examples include `Ctrl/Cmd+N/T/W/L/E/P/R/F/J/H/D/1…0/Tab`, Windows/Linux
  `Ctrl+K`, and `Alt+Left/Right`. Do not rely on `preventDefault()` to make one
  usable.
- A Chrome chord may be overridden only when the Matrix action has the same
  established semantic or is a standard Vim reader motion in an exclusively
  owned context. The current browser exceptions are `Ctrl/Cmd+S` Save pending/document edits and
  Conversation `Ctrl+D/U/F/B`, window motion and the scoped
  Input-with-Options Control motions. Physical `Ctrl-[` is also the scoped
  Insert → Normal transition of a modal field, a widget field, or the
  Command Palette's actual search input, never a workspace history key.
  On Windows/Linux it remains browser-owned from Normal; use plain `Esc`
  to close a widget or Peek. macOS `Cmd+[`/ `Cmd+]` stay reserved, and
  physical `Ctrl-[` can alias local widget Escape there.
  `Mod+Z` is native Undo in text
  editors; only an enabled Undo notification outside those editors claims
  it (`undo.notice`, also admitted by the macOS audit). macOS additionally
  treats `Cmd+.` Stop as a matching native-style semantic action. Additions require an explicit
  policy entry, tests, visible help, and an update to this section.
- When Matrix has no command, do not swallow the event. Chrome Find, Open,
  Downloads, view-source, and other browser behavior must continue to work.
- macOS destructive and system chords such as `Cmd+Q/W/H/M/Tab/Space`, input
  source chords, screenshots, and Option dead keys stay reserved. Bare `Q` is
  also reserved because it can become `Cmd+Q` while Command is being released.
- Workspace navigation uses `Cmd+K` on macOS. Chrome does not claim that chord
  there; Matrix deliberately overrides macOS's common Add Link semantic for the
  stable workspace prefix. Windows/Linux use `Alt+K` because Chrome owns
  `Ctrl+K` for omnibox search.
- Prefix navigation works in editors, but active IME composition and exclusive
  modal/menu scopes always win. A direct shortcut cannot overlap a global and a
  contextual command; contextual reuse is allowed only across provably disjoint
  scopes. Each prefix continuation has one stable command meaning.
- Space is not a browser or system chord; Matrix takes it only where no
  text, toggle or IME owns it (see Leader), giving up page scrolling by Space
  in the reader in favour of `Ctrl-D/F`.
- Tab-stepping continuations `[` `]` are free under the prefix (pane folding
  lives under `␣Z` with letters `S`/`P`/`C`/`Z`/`A`, avoiding brackets
  entirely). When the prefix modifier is still held, Windows/Linux `Alt+[ ]`
  are not Chrome chords; macOS `Cmd+[` / `Cmd+]` are Chrome Back/Forward,
  which Chromium does not reserve, so the claimed continuation's
  `preventDefault()` keeps them in Matrix. Releasing Command before the
  continuation avoids the question.

For every new shortcut, update the central shortcut constants, both collision
audits where relevant, policy tests, visible hints, and this guide. Acceptance
must include real Chrome on macOS and Windows/Linux; extensions and user-level
OS remaps are outside the static guarantee. Reference inventories:
[Chrome keyboard shortcuts](https://support.google.com/chrome/answer/157179)
and [Apple Mac keyboard shortcuts](https://support.apple.com/en-us/102650).

An expanded Queue or recovered Draft region is a pure list above the unified
Prompt canvas (never an inline card editor on Desktop). `␣Q` focuses the
just-queued item when present; `␣D` opens recovered drafts only when present.
`j/k` moves selection, `i` opens an editable item in Insert at end,
`l`/`Enter` opens it in Vim Normal, and `Esc`/`h` returns to the canvas.
Editing a Queue item holds server auto-drain; `Mod+S` saves without sending and
releases the hold. `Mod+Enter` delivers a new or queued prompt. Existing
unscheduled drafts can be saved in place or loaded as a copy into an empty
normal Prompt; legacy scheduled rows are read-only except Trash. `ZQ` discards
unsaved edit changes explicitly. Mobile retains its established inline/fullscreen
card and native focus flow.

## Visual hierarchy

### One sizing unit

Every Desktop chrome length — height, width, padding, gap, icon, keycap, dot —
is authored in pixels **at the default font scale** (root 10.4px = 16 × 0.65)
and emitted through `uiSize(px)`, which converts it to `rem`. Text, controls and
glyphs therefore scale together with the user's global font size: a chip never
outgrows its keycap, and text never floats in an oversized control. Borders,
hairlines, radii and shadows stay in px. User-dragged pane widths stay in px.

Text sizes are written as semantic tokens (`fontSize: UI_TYPE.md`), never as a
number; `uiSize(n)` for text is reserved for parametric metrics. Icon glyph
sizes may use `uiSize(n)`. `web/src/ui/designSystem.test.ts` fails on any
hard-coded px/rem text size or fixed px chrome length in the design system.

Type uses one scale, `UI_TYPE_STEPS` (9.5 · 10.5 · 11.5 · 12.5 · 13.5 · 15 · 18
· 22 · 28 px at the default scale; `UI_TYPE.xs…display`). Nothing is smaller
than 9.5px. Do not invent intermediate sizes; pick the nearest step.

Every surface is checked at root sizes 10.4 / 13 / 15.6px and viewports 1280 /
1512 / 1920: no clipping, no wrap inside fixed-height chrome, no horizontal
overflow, one font family per role (native buttons inherit the app font).

### Leading glyphs align to the first line

In a multi-line row (title + meta, option + description, notice title + body)
the leading glyph centres on the **first** text line (`FirstLineGlyph`), never
on the whole block. Trailing actions and keycaps stay vertically centred.
Avatar-sized tiles that span both lines (provider logos) may centre.

Transcript row glyphs are not avatar tiles. On both products they share
`TRANSCRIPT_LEADING` (inset, square and gap); dots and Provider marks centre
inside the same square as tool icons. First-line alignment holds for wrapped
thoughts and errors, and card borders count toward the inset. The live
activity's waiting caption uses the accompanying text lane. Keep this
geometry font-relative and independent of card tint/focus; ordinary prose
bubbles and centred context boundaries retain their own presentation.

### Tight headers fold, never shed keycaps

Pane headers use the room they have (space first, fold only when short). When a
header runs out of room, whole controls fold into `⋯` (which keeps its own
slot) and the remaining chips keep their full inline keycaps; the title keeps a
minimum width and never disappears behind actions. Keycaps are never dropped
from a visible chip and never become corner badges. Keycaps are never shed.

### Key scope

A keycap whose key only fires while its region has focus (bare letters,
`Enter`, `Esc`, arrows, and the pane's own modifier chords) renders in the
inactive (disabled) style while that region is unfocused. Only leader slots
(`␣…`) and the declared app-global chords ignore region focus within the
live layer. `FocusFrame` provides the scope; other regions
wrap their content in `KeyScope focused={…}`; `Keycap` applies it.
Only the top of the focus-layer stack is live; all covered regions and global
slots become inactive, except the armed leader's reachable slots as specified
above. Popup and modal roots mark their exclusive keyboard scope; the leader
uses its central command router.

### Dropdown caret

Every control that opens a dropdown in place shows the muted `DropdownCaret`
(▾) before its keycap, also when a keycap is shown. Controls that open a modal,
inspector or detail view end with `OpensChevron` (›) instead.

The main Prompt editor is a flat pane surface with no nested card outline,
focus halo or outer reading-width gutter. The pane header and status line own
focus indication. Its bottom editing and delivery groups stay outside the
editor scrollport. Container queries use the Prompt's actual width and the root
font size to disclose quick formatting and labels; the formatting menu retains
all commands. The bottom delivery row is fixed: Save to Draft (`Mod+S`) at
the left (Save changes and Discard while editing a pending row), the
live Prompt Cache reading, then the paper-plane Send with its caret at the
right. Cache shows the measured renewal window, not a promised vendor TTL;
a Layer T card exposes the strategy, window and most recent turn, and clicking
opens the Context inspector. There is no prompt action overflow.
A Prompt bound to a non-Main session (including a pinned target) uses a
warning-tinted target chip with a “not Main” caption and a named Send control.
After choosing delivery, human sends to that target require one centered
confirmation with both identities, message preview and delivery mode.
Only a fresh Mod+Enter confirms the worker; M sends to Main where the
original message can be safely redirected, and Esc returns without sending.
Bare Enter and Space never confirm. An ended or unavailable target disables
confirmation; an uncertain retry cannot be silently redirected. Saving a draft
does not send and requires no destination confirmation.

Send click, `Mod+Enter` and `Alt+Enter` open the same delivery picker;
`Mod+Shift+Enter` steers directly when supported. The idle picker highlights
Send now. Busy choices include native Steer/checkpoint or Wrap up where
supported, Run next · queue first (capital `J` when a queue exists),
Queue at end, Queue & pause drain, Save to Draft, and Stop turn. Lower-case
`j/k` still navigate the picker; outside it, eligible `␣J` queues first.
Queue & pause drain confirms the drain pause before enqueueing; the active
turn continues. Choices execute immediately (except the independent Stop
confirmation). Scheduled sending and interrupt & send remain retired.
Empty, preparing, busy, paused, disconnected, pending-submit
and resumed states change labels/availability without replacing the editor.
Quota exhaustion is an inline notice across the Desktop pane; Mobile keeps its
existing card and keyboard geometry.

Only the focused region gets the subtle accent perimeter/background. The
focused item uses the full `border.focusItem` perimeter with the soft accent
tint; a selected-only item never takes that perimeter. Avoid simultaneous
heavy outlines at pane, region and item levels.

**No edge stripes.** No surface marks state with a coloured leading (or any
single-edge) border, rail or inset stripe — not selected rows, notices,
toasts, quotes, failed rows or pending messages. State is carried by the
whole shape: a tinted fill (current/selected), a full 1px outline (cursor,
focus), a tone-tinted surface with a full hairline border and a leading
status glyph (notices: info, success, warning, error), or a tinted inset
block (quotes). Timeline connectors between transcript steps are structure,
not state, and are allowed.

Desktop geometry has two levels. First-level interactive surfaces—including
Top Bar controls, Session rows, Queue rows, and Draft rows—always use
`DESKTOP_SURFACE_RADIUS`. Chips, shortcut groups, tiles, and other content
nested inside those surfaces use `DESKTOP_INSET_RADIUS`. Never apply the inset
radius to a whole selectable row; changing geometry must happen in the shared
Desktop primitive rather than in a component-local override.

Session rows deliberately separate the currently open session (soft selected
fill) from the transient keyboard cursor (full `border.focusItem` perimeter,
soft accent fill and its `↵` slot). When the two coincide the cursor perimeter
wins; selected-only rows never use a focus perimeter. The current row's fill
(`element.selectedHover`) is stronger than the cursor's (`element.selected`), so
it stays findable after the cursor leaves. One row is always current: a focused
managed call has no row, so its owning session keeps the fill. No leading rails or
edge stripes are used for either state.

**Row badges and hover.** Follow the normative
[design-system spec](../../../docs/design-system-spec.md) §§3.8–3.9 and 4.1
(U21/U22). A compact `MicroBadge` is 16 scaled px with 4px scaled corners,
monospace tabular numerals and a semantic glyph: accent spinner counts
**running only**, warning counts attention/blocking, success 6px dot counts
live-ready, neutral `↳` / `⑂` / `+N` counts structure/history. The ring
inherits its badge foreground. Never mix a spinner and historical total.
Agents, linked folds and folder activity show distinct state counts in
one aggregate metric hint; inner badges use `tooltip={false}`.

Dense Session row **Line 1** is title/identity with no reserved action lane;
**Line 2** starts flush-left and holds facts, linked children, compact
metadata and the reserved trailing Peek slot. The slot is marker-only at
rest; the cursor or hovered row shows the real `gh` toggle. It never takes
title width, and the card's expansion never takes list height.
Keep attention-first individual facts (up to five, then `+n`; fewer
when a child fold needs room). Working-first aggregate counts keep live
activity ahead of dormant history. The Account / Machine route / Model
metadata contributes to the row's compact Peek entity info with full
binding, source and execution paths and raw model ID (read-only fallback
when actions are unavailable). The heading owns status, Account combines
Provider and account name, and Run combines model, reported effort and
route. The label/value grid uses tabular numerals; paths stay on one
monospace line with a middle ellipsis and full accessible names, and click
copies the full path in the expanded card. One Links line shows non-zero linked,
running, worker and fork counts; attention is present only when positive
with warning tone. The chevron's `za` slot replaces its glyph only while
the linked parent has the cursor. A quiet unbound folder
name gets no hint unless its title actually truncates or it has additional
identity/activity facts. A healthy individual session's Ready/Idle state is
already in its leading glyph.

The four shared hover tiers (framed control, ghost action, row/tab, badge
cluster) are paint-only and disabled-/pointer-aware: selected tint survives
hover and the keyboard focus ring remains exclusive. Layer T hints are
never focus layers. **No gain, no tooltip**: no visible-text-only echoes,
isolated metadata bubbles, nested/native duplicates or decorative spam.
The singleton anti-storm protocol uses scoped toolbar/list/diagnostic
delays (450/550/320ms; only toolbar-to-toolbar may hand off at 140ms within
250ms), 60ms pointer rest (<6px), and a 400ms global cooldown after scroll,
wheel, keys/typing, drag, pointerdown or focus-stack changes. Layer T-Action
shares this singleton; only real keyboard row focus bypasses hover dwell.
The cursor-owned Sidebar Peek is independent of the one admitted hover hint.
Dock/card pointer activation does not steal focus or dismiss before click, but
drag, wheel, active typing and opening a modal/popup dismiss it. Hover never claims a key,
reflows the row, or changes Mobile touch geometry.

**Sidebar activity bar.** The sidebar's views sit in one top row, VS Code
style: icon plus leader slot only (`␣S1` Workspace first, `␣S2` Automations,
`␣S3` Trash); the current view is a tinted fill and the panel below shows it.
No bottom utility bar. When Conversation or Prompt owns focus, session rows stay
unmarked so the tab or editor is the only highlighted selection; the live
session remains identifiable from its status mark and the open transcript.

Desktop has no separate full-screen Reading mode. Zooming Conversation (`␣ZZ`
from Conversation, or folding Sessions `␣ZS` and Prompt `␣ZP`) gives the
Conversation the whole window while keeping the same
regions, keys and session context; Explore's `P` opens the Page Index.

Workspace prefix then `P` always enters `prompt.composer`, even when Sessions,
Conversation, Plan, Queue, or Draft currently owns focus. It restores the
preserved Insert/Visual mode, selection, and caret rather than forcing Normal.
Prefix then `L` enters Plan. When no Plan exists the continuation remains
reserved and disabled rather than acquiring a transient second meaning.

Every Desktop workspace region (`sessions.list`, `sessions.rail`,
`topbar.controls`, `prompt.composer`, `prompt.plan`, `prompt.queued`,
`prompt.draft`, `conversation.transcript`,
`conversation.questions`, `review.navigator`, `review.document`,
`review.inspector`, `tasks.roster`, and `tasks.reader`) uses the single
paint-only perimeter focus primitive from `desktopFocusPrimitives.ts` (`::after`
`inset: 0; box-sizing: border-box; pointer-events: none` with a hardware-snapped 1px restrained primary-mixed border and subtle feathered inner
halo). When a focused pane (`Prompt`, `Conversation`, or the collapsed `Sessions`
rail) contains only one visible region, the perimeter promotes seamlessly onto
the outer `[data-desktop-pane]` host to enclose its `PaneHeader` (and suppresses
the inner region overlay so no double seam forms below the header divider); when
multiple sub-regions are visible (split `Review`, split `Tasks`, or `Prompt`
with `Plan`/`Queue`/`Drafts`), the perimeter stays tightly on the focused
sub-region. Focus never alters layout geometry, never tints the main reading or
writing canvases, and stays pinned to non-scrolling region hosts while inner
content scrolls. Pane switching and header clicks always resolve to a visible
region (preserving each pane's last visible sub-region across hops) so focus is
never stranded on a hidden tab. When Conversation, Sessions, or the top bar is
the highlighted workspace region, the hidden Prompt Vim sink must not consume
typed keys or IME input; those keys belong to the highlighted chrome and must
not pop Prompt into Insert.

Workspace prefix then `W` cycles visible workspace regions. Prompt Plan, Queue, and Draft are
auxiliary panels rather than Vim windows; enter them through their dedicated
commands, so region cycling never collapses or selects them as an intermediate
stop.

Workspace prefix then `R` selects the nearest visible vertical boundary and enters layout
Resize mode without moving it: Sessions / Prompt from Sessions, Prompt /
Conversation from either work pane.
The selected bar uses the shared accent and keycap language; `H/L` moves it by
16px, `Shift-H/L` moves it by 48px, `Tab` cycles visible bars, and `Esc` or
`Enter` returns to the previously focused region.
Resize mode is exclusive, so unrelated bare keys never leak into lists,
transcript widgets, or destructive actions. Pointer dragging keeps working and
selecting a bar with the pointer enters the same visible state.

Queue and recovered Draft use the same list contract as Sessions: `J/K`
selects, `gg` and `G` jump to the ends, and `'` then a label jumps to any
visible row. `I` opens an editable message in the unified Prompt canvas in
Insert at end; `L`/`Enter` opens it in Normal; `Esc`/`H` returns to the canvas.
`O` pins Order reorder mode for editable messages, so `J/K` moves the message
and `Esc` releases it; `Shift+J/K` moves it directly. Queue row actions retain
`Mod+Enter` delivery, `R` cancel and keep the message, and `X` remove. Legacy
draft row actions are edit, load copy (never send), and move to Trash; a saved
schedule only displays its previous delivery time. No new draft, schedule, or
destination picker command is registered.

### Draft document

**Draft vs Doc.** These are different item kinds with different glyphs. A
**Draft** is a document you write, laid out like Obsidian: a quiet view
header (breadcrumb `Folder › title` on the left; on the right the Source /
Live preview toggle `␣UE` and the `⋯` document menu `␣M` — title `R`, copy
to a session `Y`, history `H`, export `E`, width `W`); a frameless centred
column with the inline title as the first line, a compact Properties block
(icon · key · value: folder, tags, updated, sync) and the body in Markdown
live preview; no toolbar and no bottom bar — a faint
`Saved · N words · N chars` status floats bottom-right. The root keys `␣R`
`␣Y` `␣H` `␣E` `␣UW` keep working without the menu. A **Doc** is
a Markdown document rendered for reading and review: the document reader
with section structure, diff against a previous version and annotations
(e.g. a Lasso artifact). A Draft uses the edit-note glyph, a Doc the article
glyph; neither has a Prompt unless attached to a session.

Opening a pinned **Review** chip in the Transcript (click or the message
cursor's resource verb `o` when the chip is the first resource), an Open
Review/Bilingual card, a pinned-document widget reference, a newly pinned
message, or the top-bar Doc/Spec pill (`␣F`) stays in the owning session's
view: the document opens as a tab of the focused work pane (or the pane
already showing it), the session's Prompt stays bound and visible, and the
pane's **Main** tab (`␣C`) or the jumplist returns to the conversation. It
does not split the stage, change the session's layout, or file the document
in the sidebar. A Bilingual card carries its reading-mode request. Only a
sidebar Doc row (or a review whose session is archived or unavailable)
selects the standalone Doc workspace item. To read side by side, deliberately
choose **Open session beside** (`o` in the Doc reader), or choose a review in
the session's work-tab picker. Plugin Review chips (external URI or workspace-path recognizers such as a
Vasco change spec) resolve or reuse their canonical pinned document through the
Controller and open in the Doc reader in place, and workspace file refs (a
Markdown file or Code Review) follow the same rule: a tab of the session's
focused pane, never a split.

**Doc review.** The reader owns its keys while focused
(`data-desktop-keys="own"`; only the leader passes through): `j/k` `gg/G`
move a section cursor (neutral fill, `c` slot), `c`/`Enter` comments on it
(`⌘↵` save, `Esc` cancel), `n/N` walk notes, `r` resolves and `x` removes
the focused note, `D` toggles the diff. The header holds the title, one
muted line of facts, the reading language and the document actions (their
text goes before their keys as the pane narrows); the footer holds the motion
legend and the review actions, with one solid action: Stage notes while notes
are pending, otherwise Approve & send. The page is a centred reading column in
the user's reading font and line height, never the pane's full width.
The set of annotations is always sendable text: `⌘↵` compiles it — a header
naming the document and revision, then one numbered section per note quoting
its passage — and stages it into the target session's Prompt for review
(never a blind send; a standalone Doc switches to that session). `␣Y` copies
the same text; `⌘⇧↵` approves. Diffs are glyph badges, never edge stripes.

Existing independent Draft documents share the Prompt editor region, shared formatting
row (`DesktopEditorFormatRow`), status line, and command host. They autosave;
`Mod+S` flushes local persistence without sending. The leader exposes the
same formatting, attachment and Source commands as Sessions. There is no
delivery or transfer command on this legacy document surface.

The document's actions are root keys, available from any focus while a Draft
is open ("Context keys"): `␣R` title (consistent with Session Rename, leaving
`␣T` for Top bar everywhere), `␣H` recovery history, `␣E` export Markdown, `␣UW` readable width.
Each control shows its slot; Desktop draws the document actions once, in the
bottom bar.

The title behaves as the document's first line, as Obsidian's inline title:
`␣R` puts the cursor on its end: with Vim on, a Normal block cursor (the
title is a Vim field, "Vim in text fields"), otherwise a caret. A plain Vim
Normal `k` on the body's first line enters it the same way and `↑` in Insert
enters it typing (a pending Vim command such as `dk` keeps its key);
`Enter`, `↓`, `Tab` or Normal `j` returns to the start of the body and `Esc`
(from Normal) to where the body caret was. While the title owns focus it names
these keys beside itself for its current mode (Normal: `J` body, `I` edit,
`Esc` back; Insert: `Esc` normal, `↵` body). Every action is also in the
Command Palette.

### Background line

The compact line at the end of the scrollable transcript wraps to three Desktop / two Mobile rows.
Needs-you (oldest first), running (agents before calls, longest first), recent
finish (ten minutes) and tally are separate chips. A trailing +N names hidden
kinds, including running. When idle the line consumes no space.

`␣G` focuses the first chip; again or while hidden opens Agents. `h/l` walks
priority order with a count; `j/k` navigates visually, leaving the line into
Prompt/transcript at its edges. `Enter` or click opens/answers; `a/A` acknowledges
one/all eligible blockers, never questions or approvals. `x` confirms Stop,
`L` locates the anchor, `Esc` returns to Prompt. Focused chips show only
applicable Enter/a labels; residual verbs live in the Status Bar.

## Side question (BTW)

When the session supports side questions, `␣?` opens the panel in Insert above
the Conversation dock. The non-modal popup owns its keys while focused.
`Mod+Enter` asks and `Mod+.` stops only the side request. Escape enters
Normal (`j`/`k`, `Ctrl-D`/`Ctrl-U`, `y` to copy, `i` to type). Another
Escape or moving focus outside minimizes to a pill. Reopen with `␣?`.
The Clear icon ends the temporary conversation. A failed question stays with its
reason and a Retry button; nothing sends it again by itself.

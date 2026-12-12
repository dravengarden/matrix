# Open existing standalone browsers from Mobile Sessions

## Goal

Let owners open an existing browser from the Mobile Sessions drawer. The
current contract explicitly excludes browser rows there. This change keeps
creation on Desktop and uses the existing owner-scoped browser list and
stream. No Controller, Machine or account changes are needed.

## Delta

### MODIFIED req-sbr4a6 @ sha256:a27cf696c561: Desktop Create offers Browser as the third tab

On Desktop, when the gate is enabled, the Create dialog's Type tabs are
Session `1`, Folder `2` and Browser `3`, with the existing tab grammar. The
Browser form has Name, optional Start page, Machine (hidden when only one is
capable) and a network notice. Create adds a Sessions-tree row next to the
current item, using the same location rule as Session and Folder, and opens
the browser as a focused Desktop workspace tab (`browser:<id>`, rendered in
the main pane) that names the browser and Machine, never an account.

Mobile Create keeps its existing tabs. Mobile Sessions lists the owner's
existing standalone browsers in their folders. Tapping a browser row closes
the drawer and opens that browser over the current session. Closing the
viewer detaches and returns to the session. The row opens only the standalone
browser route. The viewer names the browser and Machine and offers the
touch keyboard, navigation, paste, address paste and remote clipboard.

- Verified-by: test:web/src/standaloneBrowser/standaloneBrowser.test.ts::start_pages_are_https_pages_the_machine_and_the_launcher_accept
- Verified-by: test:web/src/standaloneBrowser/standaloneBrowser.test.ts::browser_rows_join_the_sessions_tree_in_their_folder
- Verified-by: story:storybook/src/stories/App/StandaloneBrowser.stories.tsx::CreateBrowser
- Verified-by: story:storybook/src/stories/App/StandaloneBrowser.stories.tsx::MobileTile

## Verification

- Verified-by: manual:On a phone viewport, open a browser from a folder in Sessions, check the browser name and Machine, use the touch controls and close back to the same session. Check that Mobile Create has no Browser tab and no account browser route is requested.

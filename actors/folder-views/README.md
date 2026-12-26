# Folder display

This Pack only projects the folders and placements already visible to the
reader. Keep owner filtering and removal of private fields in Rust. No
defaults, session creation, permission or mutation decision uses this view.

Supply visible folders in their original order and explicit placements of
visible sessions. An empty placement means top level. A visible explicit
folder still wins in Trash. A missing folder permits fallback to the first
live project match. Results follow query order. The snapshot retains only
top-level placements and references to folders in the supplied list.

Run `nix develop -c just check-actors actors/folder-views`. The Rust test
`folder_display_oracle` prints and checks the synthetic records shared by
the byte comparison. Keep Rust for unsupported map keys, multiple-owner
pages over 512 folders, more than 4096 placements or queries, and requests
or answers over 1 MiB. Never slice a folder set to make it fit.

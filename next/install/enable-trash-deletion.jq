# Apply only to a candidate copy of the standalone service configuration.
# empty_trash includes expiry after the person's retention period.
if .trash == true then
  .delete_permanently = true | .empty_trash = true
else
  error("Enable Trash and verify Restore before enabling permanent deletion.")
end

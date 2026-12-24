-- Present once folders, places and drafts have left for the Home ledger. While
-- the state is 'moved', nothing changes their old rows, whatever release runs.
-- 'returned': these rows count again, and the ledger still has to be cleared.
-- Nothing sets it yet, and without a row nothing changes.
CREATE TABLE library_moved (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    state TEXT NOT NULL CHECK (state IN ('moved', 'returned'))
);

CREATE FUNCTION refuse_moved_library() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved') THEN
  RAISE EXCEPTION 'library_moved';
 END IF;
 IF TG_OP = 'DELETE' THEN
  RETURN OLD;
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER session_folders_moved BEFORE INSERT OR UPDATE OR DELETE ON session_folders
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER draft_document_owners_moved BEFORE INSERT OR UPDATE OR DELETE ON draft_document_owners
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER draft_documents_moved BEFORE INSERT OR UPDATE OR DELETE ON draft_documents
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER draft_document_operations_moved BEFORE INSERT OR UPDATE OR DELETE ON draft_document_operations
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER draft_document_history_moved BEFORE INSERT OR UPDATE OR DELETE ON draft_document_history
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER draft_document_trash_meta_moved BEFORE INSERT OR UPDATE OR DELETE ON draft_document_trash_meta
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER draft_document_tombstones_moved BEFORE INSERT OR UPDATE OR DELETE ON draft_document_tombstones
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER draft_document_purged_ops_moved BEFORE INSERT OR UPDATE OR DELETE ON draft_document_purged_ops
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER draft_workspace_folder_imports_moved BEFORE INSERT OR UPDATE OR DELETE ON draft_workspace_folder_imports
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER folder_trash_only_receipts_moved BEFORE INSERT OR UPDATE OR DELETE ON folder_trash_only_receipts
 FOR EACH ROW EXECUTE FUNCTION refuse_moved_library();

-- Any other write of a session stays possible, also its deletion.
CREATE TRIGGER sessions_insert_folder_moved BEFORE INSERT ON sessions
 FOR EACH ROW WHEN (NEW.folder_id IS NOT NULL)
 EXECUTE FUNCTION refuse_moved_library();
CREATE TRIGGER sessions_update_folder_moved BEFORE UPDATE OF folder_id ON sessions
 FOR EACH ROW WHEN (NEW.folder_id IS DISTINCT FROM OLD.folder_id)
 EXECUTE FUNCTION refuse_moved_library();

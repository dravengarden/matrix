-- Present once folders, places and drafts have left for the Home ledger. While
-- the state is 'moved', nothing changes their old rows, whatever release runs.
-- 'returned': these rows count again, and the ledger still has to be cleared.
-- Nothing sets it yet, and without a row nothing changes.
CREATE TABLE library_moved (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    state TEXT NOT NULL CHECK (state IN ('moved', 'returned'))
);

CREATE TRIGGER session_folders_insert_moved BEFORE INSERT ON session_folders
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER session_folders_update_moved BEFORE UPDATE ON session_folders
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER session_folders_delete_moved BEFORE DELETE ON session_folders
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_owners_insert_moved BEFORE INSERT ON draft_document_owners
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_owners_update_moved BEFORE UPDATE ON draft_document_owners
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_owners_delete_moved BEFORE DELETE ON draft_document_owners
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_documents_insert_moved BEFORE INSERT ON draft_documents
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_documents_update_moved BEFORE UPDATE ON draft_documents
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_documents_delete_moved BEFORE DELETE ON draft_documents
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_operations_insert_moved BEFORE INSERT ON draft_document_operations
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_operations_update_moved BEFORE UPDATE ON draft_document_operations
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_operations_delete_moved BEFORE DELETE ON draft_document_operations
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_history_insert_moved BEFORE INSERT ON draft_document_history
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_history_update_moved BEFORE UPDATE ON draft_document_history
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_history_delete_moved BEFORE DELETE ON draft_document_history
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_trash_meta_insert_moved BEFORE INSERT ON draft_document_trash_meta
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_trash_meta_update_moved BEFORE UPDATE ON draft_document_trash_meta
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_trash_meta_delete_moved BEFORE DELETE ON draft_document_trash_meta
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_tombstones_insert_moved BEFORE INSERT ON draft_document_tombstones
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_tombstones_update_moved BEFORE UPDATE ON draft_document_tombstones
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_tombstones_delete_moved BEFORE DELETE ON draft_document_tombstones
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_purged_ops_insert_moved BEFORE INSERT ON draft_document_purged_ops
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_purged_ops_update_moved BEFORE UPDATE ON draft_document_purged_ops
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_document_purged_ops_delete_moved BEFORE DELETE ON draft_document_purged_ops
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_workspace_folder_imports_insert_moved BEFORE INSERT ON draft_workspace_folder_imports
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_workspace_folder_imports_update_moved BEFORE UPDATE ON draft_workspace_folder_imports
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER draft_workspace_folder_imports_delete_moved BEFORE DELETE ON draft_workspace_folder_imports
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER folder_trash_only_receipts_insert_moved BEFORE INSERT ON folder_trash_only_receipts
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER folder_trash_only_receipts_update_moved BEFORE UPDATE ON folder_trash_only_receipts
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER folder_trash_only_receipts_delete_moved BEFORE DELETE ON folder_trash_only_receipts
 WHEN EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;

-- Any other write of a session stays possible, also its deletion.
CREATE TRIGGER sessions_insert_folder_moved BEFORE INSERT ON sessions
 WHEN NEW.folder_id IS NOT NULL AND EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;
CREATE TRIGGER sessions_update_folder_moved BEFORE UPDATE OF folder_id ON sessions
 WHEN NEW.folder_id IS NOT OLD.folder_id AND EXISTS (SELECT 1 FROM library_moved WHERE state = 'moved')
 BEGIN SELECT RAISE(ABORT, 'library_moved'); END;

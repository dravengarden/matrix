import { IdbPersistenceError } from "@cowboy/state-sync-idb";
import { productSyncDatabase as syncDatabase } from "../productSyncDatabase";
import { legacyRecordsAnnouncement } from "../legacyRecordsNotice";
import { reportClientLog } from "../observability";
import { notify, rt } from "./state";

export function inspectLegacyRecordsOnce(): void {
  if (rt.legacyRecordsInspected) return;
  rt.legacyRecordsInspected = true;
  void syncDatabase.legacyRecords().then((keys) => {
    if (rt.productSessionAbandoned) return;
    const announcement = legacyRecordsAnnouncement(keys);
    // Logged on every load, warned on at most one: when this notice was
    // repeating on an iPad there was no way to tell from the outside WHY, so
    // the decision is now visible in VictoriaLogs
    // (`event_name:legacy_records_notice`) even when nothing is shown.
    reportClientLog("info", "legacy_records_notice", "Legacy record notice decided", {
      reason: announcement.reason,
      retained: announcement.count,
      announced: announcement.announce,
    });
    if (announcement.announce) {
      notify("Legacy browser records were retained separately and will not be sent. Review local recovery in Settings → Info.", "warning");
    }
  }).catch((error: unknown) => {
    if (rt.productSessionAbandoned) return;
    reportClientLog("warn", "legacy_records_inspection_failed", "Legacy record inspection failed", {
      error_name: error instanceof Error ? error.name : typeof error,
      error_code: error instanceof IdbPersistenceError ? error.code : "",
    });
    notify("Local data inspection failed. Existing browser records have not been deleted.", "warning");
  });
}

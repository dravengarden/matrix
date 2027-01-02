import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  detachedSpacerExpansion,
  liveTranscriptMountedRows,
  liveTranscriptWindow,
  needsLiveTranscriptRowMeasurements,
  observedTranscriptBlockSize,
  recycledTranscriptHeight,
  rowHeightIsKnown,
  shouldWindowLiveTranscript,
  TRANSCRIPT_LIVE_MOUNTED_ROWS,
  TRANSCRIPT_LIVE_VIEWPORT_BUFFER_ROWS,
  TRANSCRIPT_RECYCLED_ROW_FALLBACK_PX,
  typicalTranscriptRowHeight,
} from "./transcriptLiveWindow.ts";

test("short long-form pages skip live-window row measurement", () => {
  assertEquals(needsLiveTranscriptRowMeasurements(1), false);
  assertEquals(
    needsLiveTranscriptRowMeasurements(TRANSCRIPT_LIVE_MOUNTED_ROWS),
    false,
  );
  assertEquals(
    needsLiveTranscriptRowMeasurements(TRANSCRIPT_LIVE_MOUNTED_ROWS + 1),
    true,
  );
});

test("observed row height prefers the asynchronous border box", () => {
  assertEquals(observedTranscriptBlockSize([{ blockSize: 64 }], 52), 64);
  assertEquals(observedTranscriptBlockSize([], 52), 52);
});

test("a row that is gone or hidden has no height to keep", () => {
  assertEquals(rowHeightIsKnown(true, 700), true);
  assertEquals(rowHeightIsKnown(false, 700), false);
  assertEquals(rowHeightIsKnown(true, 0), false);
});

test("live window stays off until the reader follows an overflowing tail", () => {
  assertEquals(
    shouldWindowLiveTranscript({
      following: true,
      rowCount: TRANSCRIPT_LIVE_MOUNTED_ROWS + 4,
      overflowing: true,
    }),
    true,
  );
  assertEquals(
    shouldWindowLiveTranscript({
      following: false,
      rowCount: 80,
      overflowing: true,
    }),
    false,
  );
  assertEquals(
    shouldWindowLiveTranscript({
      following: true,
      rowCount: 80,
      overflowing: false,
    }),
    false,
  );
});

test("live window keeps the newest mounted rows", () => {
  assertEquals(liveTranscriptWindow(12), { mounted: 12, recycled: 0 });
  assertEquals(liveTranscriptWindow(28), {
    mounted: TRANSCRIPT_LIVE_MOUNTED_ROWS,
    recycled: 8,
  });
  assertEquals(liveTranscriptWindow(40, 28), {
    mounted: 28,
    recycled: 12,
  });
});

test("live window grows with a tall viewport of compact rows", () => {
  const keys = Array.from({ length: 35 }, (_, index) => String(index));
  const heights = new Map(keys.map((key) => [key, Number(key) < 10 ? 400 : 40]));
  assertEquals(
    liveTranscriptMountedRows(1_080, keys, heights),
    26 + TRANSCRIPT_LIVE_VIEWPORT_BUFFER_ROWS,
  );
  assertEquals(
    liveTranscriptMountedRows(400, keys, heights),
    TRANSCRIPT_LIVE_MOUNTED_ROWS,
  );
});

test("unmounted or insufficiently measured rows cannot justify recycling", () => {
  const keys = Array.from({ length: 35 }, (_, index) => String(index));
  const heights = new Map(keys.slice(-20).map((key) => [key, 40]));
  assertEquals(liveTranscriptMountedRows(1_080, keys, heights), null);
  assertEquals(liveTranscriptMountedRows(0, keys, heights), null);
});

test("recycled spacer uses measured heights and a typical fallback", () => {
  assertEquals(
    recycledTranscriptHeight(["a", "b"], new Map([["a", 40], ["b", 60]])),
    100,
  );
  assertEquals(
    recycledTranscriptHeight(["missing"], new Map()),
    TRANSCRIPT_RECYCLED_ROW_FALLBACK_PX,
  );
  assertEquals(
    recycledTranscriptHeight(["missing"], new Map(), 52),
    52,
  );
});

test("typical recycled height is the median of measured rows", () => {
  assertEquals(
    typicalTranscriptRowHeight(new Map([["a", 52], ["b", 56], ["c", 400]])),
    56,
  );
  assertEquals(typicalTranscriptRowHeight(new Map()), TRANSCRIPT_RECYCLED_ROW_FALLBACK_PX);
});

test("a short seeded suffix grows only once its heights are known", () => {
  const heights = new Map([["a", 20], ["b", 30]]);
  assertEquals(liveTranscriptMountedRows(100, ["a", "b", "c"], heights, 28), null);
  assertEquals(liveTranscriptMountedRows(100, ["a", "b"], heights, 28), 28);
  assertEquals(liveTranscriptMountedRows(0, ["a", "b"], heights, 28), null);
});

test("continuous upward input reveals bounded batches at the detached spacer", () => {
  let mounted = 20;
  // A 1003px viewport moved 1937px from the bottom of compact 60px rows.
  let commits = 0;
  while (mounted * 60 < 1003 + 1937 + 120) {
    const next = detachedSpacerExpansion(mounted, 143, true);
    assertEquals(next, mounted + 8);
    mounted = next!;
    commits++;
  }
  assertEquals(commits, 4);
  assertEquals(detachedSpacerExpansion(mounted, 143, false), null);
  assertEquals(detachedSpacerExpansion(20, 25, true), null);
});

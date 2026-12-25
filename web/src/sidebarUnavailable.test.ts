import { expect, test } from "bun:test";
import { decodeSidebarUnavailable, sidebarUnavailableNotice } from "./sidebarUnavailable";

test("the notice names what cannot be read, and is absent otherwise", () => {
  for (const value of [undefined, null, [], "x", {}, { folders: false, order: false }, { folders: 1 }]) {
    expect(sidebarUnavailableNotice(decodeSidebarUnavailable(value))).toBeNull();
  }
  const title = (value: unknown) => sidebarUnavailableNotice(decodeSidebarUnavailable(value))?.title;
  expect(title({ folders: true, order: true })).toBe("Folders and the sidebar order cannot be read now");
  expect(title({ folders: true, order: false })).toBe("Folders cannot be read now");
  expect(title({ folders: false, order: true })).toBe("The sidebar order cannot be read now");
});

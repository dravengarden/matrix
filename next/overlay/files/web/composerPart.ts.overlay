// The message field of a phone brings the editor with it, a sixth of the whole
// start. On a new device it follows the text. A stored app has it at once.
import { afterText, laterPart } from "./later";
import { storedParts } from "./lazyParts";

const LONGEST_WAIT_MS = 3000;

export const composer = laterPart(() => import("./src/mobile/MobileComposer"), () => new Promise(() => undefined));

const stored = async (): Promise<boolean> => (await storedParts()).size > 0;

/** For the first message field on the screen. */
export async function askForComposer(): Promise<void> {
  if (!await stored()) await afterText();
  composer.want();
}

/** The stored app opens as a whole, without a frame that lacks the field. */
export async function composerBeforeApp(): Promise<void> {
  if (!await stored()) return;
  composer.want();
  await Promise.race([composer.here(), new Promise((resolve) => setTimeout(resolve, LONGEST_WAIT_MS))]);
}

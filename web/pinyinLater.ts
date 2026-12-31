// Search by pinyin, with its dictionary read after the first conversation.
// Until then a search finds everything but Chinese text by its sound, and says so.
import { laterPart } from "./later";
import type { PinyinField } from "./src/ui/workbench/fuzzyPinyin";

const part = laterPart(() => import("./src/ui/workbench/fuzzyPinyin"));

export function pinyinFields(id: string, text: string): readonly PinyinField[] {
  const here = part.now();
  if (here) return here.pinyinFields(id, text);
  if (/\p{Script=Han}/u.test(text)) part.want();
  return [];
}

/** False while an empty answer may only mean that the dictionary is not here. */
export const pinyinHere = (): boolean => part.now() !== undefined;

/** Changes once, when a search has to be done again. */
export const usePinyin = (): boolean => part.use() !== undefined;

export const searchNote = (note: string): string => pinyinHere() ? note : "Search by pinyin is still loading…";

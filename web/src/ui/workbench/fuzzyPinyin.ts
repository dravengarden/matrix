import { pinyin } from "pinyin-pro";

export interface PinyinField {
  text: string;
  indices: number[];
}

const cache = new Map<string, PinyinField[]>();
export function pinyinFields(id: string, text: string): readonly PinyinField[] {
  if (!/\p{Script=Han}/u.test(text)) return [];
  const key = `${id}\0${text}`;
  const cached = cache.get(key);
  if (cached) return cached;
  const full: PinyinField = { text: "", indices: [] };
  const initials: PinyinField = { text: "", indices: [] };
  let offset = 0;
  for (const char of text) {
    const han = /\p{Script=Han}/u.test(char);
    const syllable = han ? pinyin(char, { toneType: "none" }) : char;
    full.text += syllable;
    initials.text += han ? syllable.slice(0, 1) : syllable;
    for (let i = 0; i < syllable.length; i++) full.indices.push(offset);
    for (let i = 0; i < (han ? 1 : syllable.length); i++) initials.indices.push(offset);
    offset += char.length;
  }
  const result = [full, initials];
  if (cache.size >= 20000) cache.clear();
  cache.set(key, result);
  return result;
}

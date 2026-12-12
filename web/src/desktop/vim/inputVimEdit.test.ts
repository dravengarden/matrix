import { test } from "bun:test";
import { assertEquals } from "../../../../tools/test-assert.ts";
import {
  findChar,
  normalClamp,
  nextGrapheme,
  previousGrapheme,
  operatorRange,
  removeRange,
  lineRange,
  verticalMove,
  wordBackward,
  wordEnd,
  wordForward,
} from "./inputVimEdit.ts";

const text = "foo.bar  baz";

test("word motions split words from punctuation; W/B/E by blanks", () => {
  assertEquals(wordForward(text, 0), 3);
  assertEquals(wordForward(text, 3), 4);
  assertEquals(wordForward(text, 0, true), 9);
  assertEquals(wordBackward(text, 9), 4);
  assertEquals(wordBackward(text, 9, true), 0);
  assertEquals(wordEnd(text, 0), 2);
  assertEquals(wordEnd(text, 0, true), 6);
});

test("f/t find within the line", () => {
  assertEquals(findChar(text, 0, "f", "b"), 4);
  assertEquals(findChar(text, 0, "t", "b"), 3);
  assertEquals(findChar(text, 11, "F", "b"), 9);
  assertEquals(findChar(text, 11, "T", "b"), 10);
  assertEquals(findChar(text, 0, "f", "q"), null);
});

test("operators follow Vim's inclusive rules", () => {
  assertEquals(operatorRange(text, 0, "w", 3, "d"), { from: 0, to: 3 });
  assertEquals(operatorRange(text, 0, "e", 2, "d"), { from: 0, to: 3 });
  // cw changes to the end of the word, not into the blanks after it.
  assertEquals(operatorRange("ab  cd", 0, "w", 4, "c"), { from: 0, to: 2 });
  assertEquals(operatorRange(text, 4, "$", 11, "d"), { from: 4, to: 12 });
});

test("Normal cursor and textarea lines", () => {
  assertEquals(normalClamp("abc", 3), 2);
  assertEquals(normalClamp("", 0), 0);
  assertEquals(verticalMove("ab\ncdef", 1, 1), 4);
  assertEquals(verticalMove("abcd\nx", 3, 1), 5);
  assertEquals(verticalMove("ab\ncd", 4, -1), 1);
  assertEquals(verticalMove("ab", 0, -1), null);
  assertEquals(removeRange("a\nb\nc", lineRange("a\nb\nc", 2)), "a\nc");
  assertEquals(removeRange("a\nb", lineRange("a\nb", 2)), "a");
});


for (const glyph of ["🚀", "👩🏽‍💻", "e\u0301", "𠀀"]) {
  test(`native Vim treats ${glyph} as one character`, () => {
    const value = `a${glyph}z`;
    const after = 1 + glyph.length;
    assertEquals(normalClamp(value, after - 1), 1);
    assertEquals(normalClamp(glyph, glyph.length), 0);
    assertEquals(nextGrapheme(value, 1), after);
    assertEquals(previousGrapheme(value, after), 1);
    assertEquals(findChar(value, 0, "t", "z"), 1);
    assertEquals(findChar(value, after, "T", "a"), 1);
    assertEquals(findChar(value, 0, "f", glyph), 1);
    assertEquals(removeRange(value, operatorRange(value, 0, "f", 1, "d")), "z");
    assertEquals(verticalMove(`${glyph}z\nab`, glyph.length, 1), glyph.length + 3);
    assertEquals(verticalMove(`ab\n${glyph}z`, 1, 1), glyph.length + 3);
    const words = `a ${glyph} b`;
    assertEquals(wordForward(words, 2), 3 + glyph.length);
    assertEquals(wordBackward(words, 3 + glyph.length), 2);
    assertEquals(wordEnd(words, 0), 2);
    assertEquals(removeRange(words, operatorRange(words, 2, "w", 3 + glyph.length, "c")), "a  b");
  });
}

test("word classification uses the full base character", () => {
  const value = "ae\u0301𠀀🚀";
  assertEquals(wordForward(value, 0), 5);
  assertEquals(wordEnd(value, 0), 3);
  assertEquals(wordBackward(value, 5), 0);
  assertEquals(findChar(value, 0, "f", "e"), null);
});

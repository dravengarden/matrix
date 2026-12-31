// An earlier prompt can appear inside the history attached to a new one.
// Match each delivery to one request in its own session, excluding native stop signals.
const assert = require("node:assert/strict");

module.exports = function census(rows, expected, google, steers) {
  const sent = rows.filter((row) => row.text !== "INTERRUPT");
  const unmatched = new Set(sent);
  assert.equal(unmatched.size, sent.length);
  for (const [session, request] of expected) {
    const matches = sent.filter((row) => row.s === session && row.text.includes(request));
    assert.equal(matches.length, 1, request);
    assert(unmatched.delete(matches[0]), "two expectations matched one delivery");
  }
  assert.equal(unmatched.size, 0, "unexpected provider prompt");
  assert.deepEqual(google, ["hello-google", "fail 429"]);
  assert.deepEqual(
    steers.map((row) => row.text),
    ["guide-one"],
  );
  return {
    codex: sent.length,
    interrupts: rows.length - sent.length,
    expected: expected.length,
    google,
    steers: steers.length,
  };
};

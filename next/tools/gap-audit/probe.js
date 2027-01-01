// Ask every route of inventory.json from inside an open, signed-in page, so the
// adapter answers as it does for the page. INV and SESSION are set before.
// Reads go to both stacks; writes with an empty body only where WRITES is true.
const shape = (v, at = "", out = new Set(), depth = 0) => {
  if (depth > 7) return out;
  if (Array.isArray(v)) { out.add(at + "[]" + (v.length ? "" : " (empty)")); for (const x of v.slice(0, 40)) shape(x, at + "[]", out, depth + 1); }
  else if (v && typeof v === "object") for (const [k, x] of Object.entries(v)) shape(x, at + "." + (/^[a-z_]+$/i.test(k) ? k : "*"), out, depth + 1);
  else out.add(at + ":" + (v === null ? "null" : typeof v));
  return out;
};
const skip = /(logout|sign-out|password|passkey|invites?|events|stream|\/ws)\b/;
const result = {};
for (const [path, route] of Object.entries(INV.routes)) {
  if (!route.page && !route.cli) continue;
  for (const method of route.methods) {
    if (method !== "GET" && (!WRITES || skip.test(path))) continue;
    if (/stream|events$/.test(path)) continue;
    const url = path.replace(/(sessions?)\/\{\}/, `$1/${SESSION}`).replaceAll("{}", "x");
    try {
      const stop = new AbortController(); const timer = setTimeout(() => stop.abort(), 6000);
      const r = await fetch(url, { method, signal: stop.signal, ...(method === "GET" ? {} : { body: "{}", headers: { "content-type": "application/json", "idempotency-key": "probe-" + Math.random().toString(36).slice(2) } }) });
      const text = (await r.text()).slice(0, 200000); clearTimeout(timer);
      let body; try { body = JSON.parse(text); } catch { /* text */ }
      result[method + " " + path] = { status: r.status, page: route.page, text: text.slice(0, 160), shape: body === undefined ? [] : [...shape(body)] };
    } catch (e) { result[method + " " + path] = { status: 0, page: route.page, text: String(e).slice(0, 100), shape: [] }; }
  }
}
return JSON.stringify(result);

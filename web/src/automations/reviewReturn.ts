// Only a reference to the reviewed revision survives a full-page sign-in.
// The reopened dialog fetches it again and still requires a person's click.
const key = "matrix:automation-review";
const review = /^\?automation=[A-Za-z0-9_-]{1,160}&approval_intent=(?:approve|reject|resume_circuit|archive)-[1-9]\d{0,15}$/;

export function rememberReview(search: string, storage: Pick<Storage, "setItem">, now: number): void {
  const params = new URLSearchParams(search);
  const route = `?automation=${encodeURIComponent(params.get("automation") ?? "")}&approval_intent=${encodeURIComponent(params.get("approval_intent") ?? "")}`;
  if (!review.test(route)) throw new Error("Invalid automation review");
  storage.setItem(key, `${now}:${route}`);
}

export function takeReview(storage: Pick<Storage, "getItem" | "removeItem">, now: number): string {
  const saved = storage.getItem(key);
  storage.removeItem(key);
  if (!saved) return "";
  const split = saved.indexOf(":");
  const age = now - Number(saved.slice(0, split));
  const route = saved.slice(split + 1);
  return split > 0 && age >= 0 && age < 300_000 && review.test(route) ? route : "";
}

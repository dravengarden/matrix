import { productSyncPrincipal } from "../productSyncIdentity";

// Persist just the opaque operation key. The Controller owns the receipt.
// A reopened dialog must reconcile it before accepting another submission.
export function creationOwner() {
  return "matrix.pending-create." + (productSyncPrincipal() ?? "local");
}
const uncertain = new Map<string, string>();
export function pendingKey(owner = creationOwner()) {
  try {
    return sessionStorage.getItem(owner) ?? uncertain.get(owner);
  } catch {
    return uncertain.get(owner);
  }
}
export function remember(owner: string, key?: string) {
  if (key) uncertain.set(owner, key);
  else uncertain.delete(owner);
  try {
    if (key) sessionStorage.setItem(owner, key);
    else sessionStorage.removeItem(owner);
  } catch {
    // Storage may be disabled. The current page still fences replies.
    return;
  }
}

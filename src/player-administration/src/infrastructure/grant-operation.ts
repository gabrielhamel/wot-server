import type { Grant } from "../application/admin-contracts";

const storageKey = "wot-server.pending-admin-grants";
type PendingGrant = { key: string; retried: boolean };
let pending: Map<string, PendingGrant> | undefined;

function pendingGrants() {
  if (pending) return pending;
  pending = new Map<string, PendingGrant>();
  try {
    const saved: unknown = JSON.parse(sessionStorage.getItem(storageKey) ?? "{}");
    if (saved && typeof saved === "object") {
      for (const [submission, key] of Object.entries(saved)) {
        if (typeof key === "string" && /^[a-f0-9]{32}$/.test(key))
          pending.set(submission, { key, retried: true });
      }
    }
  } catch {
    // When storage is unavailable, the open tab can still retry using the in-memory keys.
  }
  return pending;
}

function savePendingGrants(grants: Map<string, PendingGrant>) {
  try {
    if (grants.size === 0) sessionStorage.removeItem(storageKey);
    else {
      const keys = Array.from(grants, ([submission, { key }]) => [submission, key]);
      sessionStorage.setItem(storageKey, JSON.stringify(Object.fromEntries(keys)));
    }
  } catch {
    // The in-memory keys remain usable until the page closes.
  }
}

export function grantOperation(operator: string, account: string, grant: Grant) {
  const grants = pendingGrants();
  const submission = JSON.stringify([operator, account, grant], Object.keys(grant).sort());
  let operation = grants.get(submission);
  if (operation) {
    operation.retried = true;
  } else {
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    const key = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
    operation = { key, retried: false };
    grants.set(submission, operation);
    savePendingGrants(grants);
  }
  return {
    key: operation.key,
    finish(outcome: "confirmed" | "rejected") {
      if (grants.get(submission) !== operation || (outcome === "rejected" && operation.retried))
        return;
      grants.delete(submission);
      savePendingGrants(grants);
    },
  };
}

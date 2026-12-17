import { expect, it, vi } from "vite-plus/test";
import { actor } from "../../../server-runtime/src/infrastructure/web/test/screenplay";
import type { Grant } from "../application/admin-contracts";
import type { grantOperation } from "./grant-operation";

type Operator = {
  id: string;
  pending?: ReturnType<typeof grantOperation>;
};

const startGrant = (account: string, grant: Grant) => async (operator: Operator) => {
  const { grantOperation } = await import("./grant-operation");
  operator.pending = grantOperation(operator.id, account, grant);
};

function currentGrant({ pending }: Operator) {
  if (!pending) throw new Error("The operator has not submitted a grant.");
  return pending;
}

const grantKey = (operator: Operator) => currentGrant(operator).key;
const finishGrant =
  (grant: ReturnType<typeof grantOperation>, outcome: "confirmed" | "rejected") => () =>
    grant.finish(outcome);

it("recovers each operator's unconfirmed grant after a reload", async () => {
  const alice = actor<Operator>({ id: "1" });
  const bob = actor<Operator>({ id: "2" });
  const grantGold = startGrant("3", { kind: "currency", currency: "gold", amount: 5 });

  await alice.attemptsTo(grantGold);
  await bob.attemptsTo(grantGold);
  const first = alice.asks(grantKey);
  const second = bob.asks(grantKey);
  expect(second).not.toBe(first);

  vi.resetModules();
  const reordered = startGrant("3", { amount: 5, kind: "currency", currency: "gold" });
  await alice.attemptsTo(reordered);
  await bob.attemptsTo(grantGold);
  const recovered = alice.asks(currentGrant);
  expect(recovered.key).toBe(first);
  expect(bob.asks(grantKey)).toBe(second);

  await alice.attemptsTo(finishGrant(recovered, "rejected"), grantGold);
  expect(alice.asks(grantKey)).toBe(first);

  await alice.attemptsTo(finishGrant(recovered, "confirmed"), grantGold);
  await bob.attemptsTo(grantGold);
  expect(alice.asks(grantKey)).not.toBe(first);
  expect(bob.asks(grantKey)).toBe(second);
});

import { expect, it, vi } from "vite-plus/test";
import type { Grant } from "../application/admin-contracts";

it("recovers each operator's unconfirmed grant after a reload", async () => {
  const { grantOperation } = await import("./grant-operation");
  const grant: Grant = { kind: "currency", currency: "gold", amount: 5 };
  const first = grantOperation("1", "3", grant);
  const second = grantOperation("2", "3", grant);
  expect(second.key).not.toBe(first.key);

  vi.resetModules();
  const { grantOperation: afterReload } = await import("./grant-operation");
  const reordered: Grant = { amount: 5, kind: "currency", currency: "gold" };
  const recovered = afterReload("1", "3", reordered);
  expect(recovered.key).toBe(first.key);
  expect(afterReload("2", "3", grant).key).toBe(second.key);
  recovered.finish("rejected");
  expect(afterReload("1", "3", grant).key).toBe(first.key);

  recovered.finish("confirmed");
  expect(afterReload("1", "3", grant).key).not.toBe(first.key);
  expect(afterReload("2", "3", grant).key).toBe(second.key);
});

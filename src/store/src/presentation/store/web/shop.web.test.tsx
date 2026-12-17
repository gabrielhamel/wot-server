import { screen, waitFor } from "@testing-library/react";
import {
  browse,
  click,
  control,
  message,
  openTab,
  pick,
  press,
} from "../../../../../server-runtime/src/infrastructure/web/test/browser";
import { sequence } from "../../../../../server-runtime/src/infrastructure/web/test/screenplay";
import { http, HttpResponse } from "msw";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { httpServer } from "../../../../../server-runtime/src/infrastructure/web/test/setup";
import { captureTraces } from "../../../../../server-runtime/src/infrastructure/web/test/traces";
import type { StoreOffer } from "../../../application/store-contracts";
import Shop from "./shop-page";

const token = "x".repeat(43);
const origin = "http://localhost:8080";
const offer: StoreOffer = {
  item: 121,
  name: "Improved Ventilation",
  category: "equipment",
  price: { currency: "credits", amount: 850 },
  in_depot: 0,
  availability: "available",
};
const catalog = { revision: "9", premium_expires_at: null, offers: [offer] };

function visitStore(session?: string) {
  return browse(session ? `/shop/#${session}` : "/shop/", <Shop />);
}

const buyOffer = (name: string | RegExp) => control("button", name);
const selectNation = (name: string) => pick("Nation", name);
const buyAtNewPrice = (offer: string) => sequence(press("Reload offers"), click(buyOffer(offer)));

afterEach(() => vi.unstubAllGlobals());

describe("Garage Store", () => {
  it("asks for a connected garage when opened without a session", () => {
    const visitor = visitStore();
    expect(
      visitor.asks(({ page }) => page.getByText("Open the Store from a connected garage.")),
    ).toBeVisible();
    expect(visitor.asks(({ page }) => page.queryByRole("button", { name: /buy/i }))).toBeNull();
  });

  it("loads offers and buys equipment with a connected trace at each HTTP boundary", async () => {
    const telemetry = captureTraces();
    const notify = vi.fn();
    vi.stubGlobal("jsHostQuery", notify);
    const purchase = sellLastAffordableItem();
    const shopper = visitStore(token);
    await shopper.attemptsTo(openTab("Service"));
    const buy = await shopper.asks(buyOffer("Buy Improved Ventilation for 850 credits"));
    expect(screen.queryByText(/available credits/i)).toBeNull();
    await shopper.attemptsTo(click(buy));
    const pending = screen.getByRole("button", { name: "Buying Improved Ventilation" });
    expect(pending).toBeDisabled();
    expect(screen.getByRole("progressbar")).toBeVisible();
    expect(notify).not.toHaveBeenCalled();
    expect(await shopper.asks(message("1 in Depot"))).toBeVisible();
    expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(notify).toHaveBeenCalledExactlyOnceWith({
      request: JSON.stringify({
        command: "notification",
        params: {
          type: "PurchaseForCredits",
          message: "Improved Ventilation added to your Depot.",
        },
      }),
    });
    expect(purchase.order).toEqual({ item: 121, revision: "9", price: offer.price });
    expect(screen.getByText("1 in Depot")).toBeVisible();
    expect(screen.getByText("Insufficient funds")).toBeVisible();
    expect(buy).toBeDisabled();
    const loaded = telemetry.expectRequest(
      purchase.catalogTrace,
      "web.store.load_catalog",
      "/api/shop/catalog",
      200,
    );
    expect(loaded.http?.attributes["ddd.bounded_context.name"]).toBe("store");
    expect(loaded.parent?.attributes["ddd.bounded_context.name"]).toBe("store");
    const { http: orderRequest, parent } = telemetry.expectRequest(
      purchase.orderTrace,
      "web.store.purchase",
      "/api/shop/orders",
      200,
    );
    expect(orderRequest?.attributes["ddd.bounded_context.name"]).toBe("store");
    expect(parent?.attributes).toMatchObject({
      "ddd.bounded_context.name": "store",
      "input.item": 121,
      "input.revision": "9",
      "input.price.currency": "credits",
      "input.price.amount": 850,
      "output.offer_count": 1,
      "output.notification": "submitted",
    });
    expect(telemetry.serializedSpanData()).not.toContain(token);
  });

  it("shows a stale-price conflict and reloads before retrying the purchase", async () => {
    const telemetry = captureTraces();
    const notify = vi.fn();
    vi.stubGlobal("jsHostQuery", notify);
    const purchase = changePriceOnCheckout();
    const shopper = visitStore(token);
    await shopper.attemptsTo(openTab("Service"));
    const buy = await shopper.asks(buyOffer(/buy improved ventilation/i));
    await shopper.attemptsTo(click(buy));
    expect(await shopper.asks(message(/the offer or account changed/i))).toBeVisible();
    expect(buy).toBeDisabled();
    expect(notify).not.toHaveBeenCalled();
    await shopper.attemptsTo(buyAtNewPrice("Buy Improved Ventilation for 950 credits"));
    expect(await shopper.asks(message("1 in Depot"))).toBeVisible();
    expect(purchase.orders).toEqual([
      { item: 121, revision: "9", price: offer.price },
      { item: 121, revision: "10", price: { currency: "credits", amount: 950 } },
    ]);
    const { http: span } = telemetry.expectRequest(
      purchase.conflictTrace,
      "web.store.purchase",
      "/api/shop/orders",
      409,
    );
    expect(span?.attributes["output.outcome"]).toBe("conflict");
  });

  it("activates and extends Premium Account time using the selected gold offer", async () => {
    const { premium, orders } = sellPremiumTime();
    const shopper = visitStore(token);
    const buy = await shopper.asks(buyOffer("Buy 1 day for 250 gold"));
    expect(screen.getByRole("heading", { level: 1, name: "WoT Premium Account" })).toBeVisible();
    expect(screen.queryByRole("heading", { name: "Store" })).not.toBeInTheDocument();
    await shopper.attemptsTo(click(buy));
    const firstExpiry = await shopper.asks(message(/active until/i));
    const firstLabel = firstExpiry.textContent;
    await shopper.attemptsTo(click(buy));
    await waitFor(() => expect(firstExpiry.textContent).not.toBe(firstLabel));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(orders).toEqual([
      { item: -1, price: premium.price, revision: "9" },
      { item: -1, price: premium.price, revision: "10" },
    ]);
  });

  it("filters Collectors’ vehicles and explains the research lock", async () => {
    listCollectorsVehicles();
    const shopper = visitStore(token);
    expect(screen.getByRole("tablist", { name: "Store sections" })).toBeVisible();
    expect(screen.queryByRole("tablist", { name: "Player dashboard" })).not.toBeInTheDocument();
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    await shopper.attemptsTo(openTab("Vehicles"));
    expect(await shopper.asks(control("heading", "Panther/M10"))).toBeVisible();
    await shopper.attemptsTo(openTab("Collectors’ vehicles"));
    expect(window.location.pathname).toBe("/shop/");
    expect(window.location.hash).toBe(`#${token}`);
    await shopper.attemptsTo(selectNation("Germany"));
    expect(screen.queryByRole("heading", { name: "KV-85" })).toBeNull();
    expect(screen.getByRole("button", { name: /buy jagdpanther ii/i })).toBeDisabled();
    expect(screen.getByText(/research a tech tree vehicle/i)).toBeVisible();
  });
});

function sellLastAffordableItem() {
  let orderTrace: string | null = null;
  let catalogTrace: string | null = null;
  let order: unknown;
  httpServer.use(
    http.get(`${origin}/api/shop/catalog`, ({ request }) => {
      if (request.headers.get("authorization") !== `Bearer ${token}`) {
        return new HttpResponse("Invalid session", { status: 401 });
      }
      catalogTrace = request.headers.get("traceparent");
      return HttpResponse.json(catalog);
    }),
    http.post(`${origin}/api/shop/orders`, async ({ request }) => {
      if (request.headers.get("authorization") !== `Bearer ${token}`) {
        return new HttpResponse("Invalid session", { status: 401 });
      }
      order = await request.json();
      orderTrace = request.headers.get("traceparent");
      return HttpResponse.json({
        ...catalog,
        revision: "10",
        offers: [{ ...offer, in_depot: 1, availability: "insufficient_funds" }],
      });
    }),
  );
  return {
    get order() {
      return order;
    },
    get catalogTrace() {
      return catalogTrace;
    },
    get orderTrace() {
      return orderTrace;
    },
  };
}

function changePriceOnCheckout() {
  const orders: unknown[] = [];
  let conflictTrace: string | null = null;
  httpServer.use(
    http.get(`${origin}/api/shop/catalog`, () =>
      HttpResponse.json(
        orders.length
          ? {
              ...catalog,
              revision: "10",
              offers: [{ ...offer, price: { currency: "credits", amount: 950 } }],
            }
          : catalog,
      ),
    ),
    http.post(`${origin}/api/shop/orders`, async ({ request }) => {
      orders.push(await request.json());
      if (orders.length === 1) {
        conflictTrace = request.headers.get("traceparent");
        return new HttpResponse(
          "The offer or account changed. Review the current price and try again.",
          { status: 409 },
        );
      }
      return HttpResponse.json({
        ...catalog,
        offers: [{ ...offer, price: { currency: "credits", amount: 950 }, in_depot: 1 }],
      });
    }),
  );
  return {
    orders,
    get conflictTrace() {
      return conflictTrace;
    },
  };
}

function sellPremiumTime() {
  const premium: StoreOffer = {
    ...offer,
    item: -1,
    name: "1 day",
    category: "premium_account",
    price: { currency: "gold", amount: 250 },
  };
  const expiry = Math.floor(Date.now() / 1000) + 86_400;
  const orders: unknown[] = [];
  httpServer.use(
    http.get(`${origin}/api/shop/catalog`, () =>
      HttpResponse.json({ ...catalog, offers: [premium] }),
    ),
    http.post(`${origin}/api/shop/orders`, async ({ request }) => {
      orders.push(await request.json());
      return HttpResponse.json({
        revision: String(9 + orders.length),
        premium_expires_at: expiry + (orders.length - 1) * 86_400,
        offers: [premium],
      });
    }),
  );
  return { premium, orders };
}

function listCollectorsVehicles() {
  const vehicles: StoreOffer[] = [
    {
      ...offer,
      item: 1,
      name: "Panther/M10",
      category: "premium_vehicles",
      nation: "germany",
      tier: 7,
    },
    {
      ...offer,
      item: 2,
      name: "Jagdpanther II",
      category: "collectors_vehicles",
      nation: "germany",
      tier: 8,
      availability: "research_required",
    },
    {
      ...offer,
      item: 3,
      name: "KV-85",
      category: "collectors_vehicles",
      nation: "ussr",
      tier: 6,
    },
  ];
  httpServer.use(
    http.get(`${origin}/api/shop/catalog`, () =>
      HttpResponse.json({ ...catalog, offers: vehicles }),
    ),
  );
}

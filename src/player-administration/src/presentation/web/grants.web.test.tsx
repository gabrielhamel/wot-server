import { screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, onTestFinished } from "vite-plus/test";
import {
  choose,
  clear,
  click,
  control,
  enter,
  message,
  openPicker,
  pick,
  press,
  replace,
} from "../../../../server-runtime/src/infrastructure/web/test/browser";
import { sequence } from "../../../../server-runtime/src/infrastructure/web/test/screenplay";
import { captureTraces } from "../../../../server-runtime/src/infrastructure/web/test/traces";
import { player, visitDashboard, signedInAdministrator, openGarage } from "./test/dashboard";
import {
  withPendingGrant,
  withLostReply,
  withGarageCatalog,
  withRecruitCatalog,
  withDepotCatalog,
} from "./test/garage-server";

const resourceAmount = control("textbox", "Amount to add");
const grantResource = (amount: number) =>
  sequence(enter(resourceAmount, String(amount)), press("Grant resource"));

const grantItem = (label: string, name: RegExp, search?: string) => {
  const picker = control("combobox", label);
  return sequence(
    click(picker),
    ...(search ? [enter(picker, search)] : []),
    choose(name),
    press(new RegExp(`^Grant ${label}$`, "i")),
  );
};

describe("Server Administration", () => {
  it("retries a committed grant after a lost reply and starts a fresh intentional grant", async () => {
    const telemetry = captureTraces();
    const requests = withLostReply();
    const operator = visitDashboard();
    await operator.attemptsTo(openGarage("Demo Commander"), grantResource(25));
    expect(await operator.asks(message("Could not reach the server."))).toBeVisible();
    await operator.attemptsTo(clear(resourceAmount), grantResource(7));
    expect(await screen.findByText((900032).toLocaleString())).toBeVisible();

    await operator.attemptsTo(grantResource(25));
    expect(await operator.asks(message("The account is busy."))).toBeVisible();
    await operator.attemptsTo(press("Grant resource"));
    expect(
      await operator.asks(message("This grant was already applied. Balances have been refreshed.")),
    ).toBeVisible();
    expect(screen.getByText((900032).toLocaleString())).toBeVisible();
    await operator.attemptsTo(grantResource(25));
    expect(await screen.findByText((900057).toLocaleString())).toBeVisible();
    await operator.attemptsTo(grantResource(1));
    expect(await operator.asks(message("Grant exceeds the limit."))).toBeVisible();
    await operator.attemptsTo(press("Grant resource"));
    expect(await screen.findByText((900058).toLocaleString())).toBeVisible();
    expect(requests).toHaveLength(7);
    expect(requests[2].key).toBe(requests[0].key);
    expect(requests[3].key).toBe(requests[0].key);
    expect(new Set(requests.map(({ key }) => key)).size).toBe(5);
    const replay = telemetry.expectRequest(
      requests[3].trace,
      "web.admin.grant",
      "/api/admin/players/{id}/grants",
      200,
    );
    expect(replay.parent?.attributes["output.delivery"]).toBe("already_applied");
    for (const { key } of requests) {
      expect(key).toMatch(/^[a-f0-9]{32}$/);
      expect(telemetry.serializedSpanData()).not.toContain(key);
    }
  }, 15_000);

  it("keeps a grant pending after navigating away or receiving an unusable reply", async () => {
    const telemetry = captureTraces();
    const { keys, committed, release } = withPendingGrant();
    onTestFinished(release);
    const operator = visitDashboard();
    await operator.attemptsTo(openGarage("Demo Commander"), grantResource(25));
    await waitFor(() => expect(committed()).toBe(true));
    const navigation = screen.getByRole("navigation", { name: "Administration" });
    await operator.attemptsTo(
      click(within(navigation).getByRole("link", { name: "Player accounts" })),
    );
    await operator.asks(control("heading", "Player accounts"));
    release();
    await waitFor(() =>
      expect(telemetry.spans().some((span) => span.name === "web.admin.grant")).toBe(true),
    );

    await operator.attemptsTo(click(message("Demo Commander")));
    expect(await screen.findByText((900025).toLocaleString())).toBeVisible();
    await operator.attemptsTo(grantResource(25));
    expect(
      await operator.asks(message("The server returned an unexpected grant response.")),
    ).toBeVisible();
    await operator.attemptsTo(press("Grant resource"));
    expect(
      await operator.asks(message("This grant was already applied. Balances have been refreshed.")),
    ).toBeVisible();
    expect(screen.getByText((900025).toLocaleString())).toBeVisible();
    expect(keys[0]).toMatch(/^[a-f0-9]{32}$/);
    expect(keys).toEqual([keys[0], keys[0], keys[0]]);
  }, 15_000);

  it("uses named garage pickers and submits resource, vehicle and cosmetic grants", async () => {
    const telemetry = captureTraces();
    const grants = withGarageCatalog();
    const operator = signedInAdministrator();
    await operator.attemptsTo(openGarage(player.display_name));
    expect(await operator.asks(control("heading", "Current balances"))).toBeVisible();
    await operator.attemptsTo(grantResource(50));
    expect(await operator.asks(message("Grant temporarily unavailable."))).toBeVisible();
    await operator.attemptsTo(press("Grant resource"));
    expect(await operator.asks(message("150"))).toBeVisible();

    await operator.attemptsTo(openPicker("Tank"));
    expect(await operator.asks(control("option", /T1 Cunningham.*Owned/i))).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    await operator.attemptsTo(choose(/Panzer IV/i), press("Grant tank"));
    expect(await operator.asks(control("rowheader", "Panzer IV"))).toBeVisible();

    await operator.attemptsTo(openPicker("3D attachment"));
    expect(await operator.asks(control("option", /Field crate/i))).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    await operator.attemptsTo(
      choose(/Tool box/i),
      press("Grant attachment"),
      pick("Tank for stat tracker", "T1 Cunningham"),
      openPicker("Stat tracker"),
    );
    expect(await operator.asks(control("option", /Victories/i))).toBeVisible();
    expect(screen.queryByRole("option", { name: /Unrelated counter/i })).toBeNull();
    await operator.attemptsTo(choose(/Victories/i), press("Grant stat tracker"));
    expect(
      await operator.asks(message("Grant applied. A live garage update was queued.")),
    ).toBeVisible();

    expect(grants.map((item) => item.body)).toEqual([
      { kind: "currency", currency: "credits", amount: 50 },
      { kind: "currency", currency: "credits", amount: 50 },
      { kind: "vehicle", vehicle: 813 },
      { kind: "attachment", id: 13, count: 1 },
      { kind: "stat_tracker", vehicle: 209, id: 37, count: 1 },
    ]);
    const failure = telemetry.expectRequest(
      grants[0].trace,
      "web.admin.grant",
      "/api/admin/players/{id}/grants",
      503,
    );
    expect(failure.http?.events).toEqual(
      expect.arrayContaining([expect.objectContaining({ name: "exception" })]),
    );
    const success = telemetry.expectRequest(
      grants[4].trace,
      "web.admin.grant",
      "/api/admin/players/{id}/grants",
      200,
    );
    expect(success.parent?.attributes).toMatchObject({
      "input.grant.kind": "stat_tracker",
      "output.delivery": "queued_for_garage",
    });
  });

  it("grants 2D and 3D styles, crew skins and special recruits with traced requests", async () => {
    const telemetry = captureTraces();
    const grants = withRecruitCatalog();
    const operator = signedInAdministrator();
    await operator.attemptsTo(
      openGarage(player.display_name),
      grantItem("2D style", /Black Widow \(France\)/, "France"),
    );
    expect(await operator.asks(message(/Grant applied/))).toBeVisible();
    await operator.attemptsTo(
      grantItem("3D style", /Proserpina \(Carro da Combattimento 45 t\)/, "Carro"),
    );
    expect(await operator.asks(message(/Grant applied/))).toBeVisible();
    await operator.attemptsTo(grantItem("Crew skin", /Birthday Skill4ltu/));
    expect(await operator.asks(message(/Grant applied/))).toBeVisible();
    await operator.attemptsTo(grantItem("Special recruit", /Miho Nishizumi/, "Miho"));
    expect(await operator.asks(message("The player's barracks are full."))).toBeVisible();
    expect(screen.getByRole("combobox", { name: "Country" })).toHaveTextContent("Germany");
    await operator.attemptsTo(press("Grant special recruit"));
    expect(await operator.asks(message(/Grant applied/))).toBeVisible();
    await operator.attemptsTo(
      enter(screen.getByRole("combobox", { name: "Special recruit" }), "Miho"),
    );
    expect(await operator.asks(control("option", /Miho Nishizumi/))).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    const recruitPicker = screen.getByRole("combobox", { name: "Special recruit" });
    await operator.attemptsTo(replace(recruitPicker, "Birthday14"), choose("Birthday14 cat"));
    const grantRecruit = screen.getByRole("button", { name: "Grant special recruit" });
    expect(grantRecruit).toBeDisabled();
    await operator.attemptsTo(openPicker("Country"));
    expect(screen.getByRole("option", { name: "France · Owned" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    await operator.attemptsTo(choose("Germany"), click(grantRecruit));
    expect(await operator.asks(message(/Grant applied/))).toBeVisible();
    expect(grants.map(({ body }) => body)).toEqual([
      { kind: "style2d", id: 36, count: 1 },
      { kind: "style3d", id: 506, count: 1 },
      { kind: "crew_skin", id: 197, count: 1 },
      { kind: "special_recruit", id: 74 },
      { kind: "special_recruit", id: 74 },
      { kind: "special_recruit", id: 191 },
    ]);
    for (const [index, { body, trace }] of grants.entries()) {
      const grant = telemetry.expectRequest(
        trace,
        "web.admin.grant",
        "/api/admin/players/{id}/grants",
        index === 3 ? 409 : 200,
      );
      expect(grant.parent?.attributes["input.grant.kind"]).toBe(body.kind);
    }
  });

  it("grants Components, crew books, and equipment from the player garage", async () => {
    const telemetry = captureTraces();
    const { grants, book, equipment, improved, upgraded } = withDepotCatalog();
    const operator = signedInAdministrator();
    await operator.attemptsTo(openGarage(player.display_name));
    const components = await screen.findByText("Experimental Equipment components", {
      selector: "dt",
    });
    expect(components.nextElementSibling).toHaveTextContent("40");
    expect(
      screen.queryByRole("heading", { name: "Grant Experimental Equipment Components" }),
    ).not.toBeInTheDocument();
    await operator.attemptsTo(
      pick("Resource", "Experimental Equipment components"),
      grantResource(2147483647),
    );
    expect(
      await operator.asks(message("The grant would exceed the supported balance limit.")),
    ).toBeVisible();
    await operator.attemptsTo(clear(resourceAmount), grantResource(125));
    expect(await screen.findByText("165", { selector: "dd" })).toBe(components.nextElementSibling);

    for (const { picker, button, name, initial, count } of [
      { picker: "Crew book", button: "Grant crew book", name: book.name, initial: 2, count: 3 },
      {
        picker: "Experimental Equipment",
        button: "Grant equipment",
        name: equipment.name,
        initial: 0,
        count: 2,
      },
    ]) {
      const select = screen.getByRole("combobox", { name: picker });
      await operator.attemptsTo(
        enter(select, name.slice(0, 8)),
        choose((label) => label.startsWith(name)),
      );
      expect(select).toHaveValue(name);
      const copies = screen.getByRole("textbox", {
        name: "Copies to add",
        description: new RegExp(`^${initial} in depot`),
      });
      await operator.attemptsTo(replace(copies, "101"));
      const submit = screen.getByRole("button", { name: button });
      expect(submit).toBeDisabled();
      await operator.attemptsTo(replace(copies, String(count)), click(submit));
      expect(
        await screen.findByText(`${initial + count} in depot · Up to 100 per grant`),
      ).toBeVisible();
    }

    const bounty = within(screen.getByRole("form", { name: "Grant Bounty Equipment" }));
    const bountyPicker = bounty.getByRole("combobox", { name: "Bounty Equipment" });
    await operator.attemptsTo(click(bountyPicker));
    expect(await operator.asks(control("option", /Drive · Basic/))).toBeVisible();
    await operator.attemptsTo(choose(/Drive · Upgraded/));
    expect(bountyPicker).toHaveValue(upgraded.name);
    await operator.attemptsTo(
      click(bounty.getByRole("button", { name: "Grant Bounty Equipment" })),
    );
    expect(await bounty.findByText("1 in depot · Up to 100 per grant")).toBeVisible();

    const improvedForm = within(screen.getByRole("form", { name: "Grant Improved Equipment" }));
    const improvedPicker = improvedForm.getByRole("combobox", { name: "Improved Equipment" });
    await operator.attemptsTo(
      enter(improvedPicker, "Compressor"),
      choose(/^Improved Compressor/),
      click(improvedForm.getByRole("button", { name: "Grant Improved Equipment" })),
    );
    expect(await improvedForm.findByText("1 in depot · Up to 100 per grant")).toBeVisible();

    expect(grants.map(({ body }) => body)).toEqual([
      { kind: "currency", currency: "equipment_components", amount: 2147483647 },
      { kind: "currency", currency: "equipment_components", amount: 125 },
      { kind: "crew_book", id: book.id, count: 3 },
      { kind: "experimental_equipment", id: equipment.id, count: 2 },
      { kind: "bounty_equipment", id: upgraded.id, count: 1 },
      { kind: "improved_equipment", id: improved.id, count: 1 },
    ]);
    for (const [grant, status, expected] of [
      [
        grants[0],
        422,
        { "input.grant.currency": "equipment_components", "input.amount": 2147483647 },
      ],
      [
        grants[1],
        200,
        {
          "input.grant.currency": "equipment_components",
          "output.delivery": "queued_for_garage",
        },
      ],
      [grants[2], 200, { "input.item": book.id, "input.count": 3 }],
      [grants[3], 200, { "input.item": equipment.id, "input.count": 2 }],
      [grants[4], 200, { "input.item": upgraded.id, "input.count": 1 }],
      [grants[5], 200, { "input.item": improved.id, "input.count": 1 }],
    ] as const) {
      const trace = telemetry.expectRequest(
        grant.trace,
        "web.admin.grant",
        "/api/admin/players/{id}/grants",
        status,
      );
      expect(trace.parent?.attributes).toMatchObject({
        "input.grant.kind": grant.body.kind,
        ...expected,
      });
    }
  });
});

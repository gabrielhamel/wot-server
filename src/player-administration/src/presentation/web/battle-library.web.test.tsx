import { screen, waitFor, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { expect, it } from "vite-plus/test";
import {
  choose,
  click,
  control,
  enter,
  field,
  message,
  press,
  replace,
  select,
} from "../../../../server-runtime/src/infrastructure/web/test/browser";
import { httpServer } from "../../../../server-runtime/src/infrastructure/web/test/setup";
import { captureTraces } from "../../../../server-runtime/src/infrastructure/web/test/traces";
import type { SavedBattleSetup } from "../../battle_setup/application/battle-contracts";
import { origin } from "./test/dashboard";
import { visitBattles, addPlayer, saveBattle, loadBattle, setParameter } from "./test/training";
import { withSavedBattles } from "./test/battle-server";

const previous: SavedBattleSetup = {
  arena_type: 5,
  duration_seconds: 600,
  players: [{ name: "Commander", account_id: 123, inventory_id: 209, team: 1 }],
  parameters: { countdown: 2 },
  bots: [
    {
      team: 2,
      behavior: "stationary",
      loadout: {
        vehicle: 81,
        equipment: [120, 999],
        consumables: null,
        hit_points: 650,
        ramming_dealt_multiplier: null,
        ramming_received_multiplier: null,
        ammunition: null,
      },
    },
  ],
};

it("restores the latest launch, resets the form and explicitly reloads an offline player's setup", async () => {
  const telemetry = captureTraces();
  const server = withSavedBattles();
  const { library } = server;
  library.addSetup(previous);
  const host = await visitBattles();
  await reviewInitialSettings(host);
  const restored = telemetry.expectRequest(
    library.loads[0].trace,
    "web.admin.get_battle_setup",
    "/api/admin/battles/history/{id}",
    200,
  );
  expect(restored.parent?.attributes).toMatchObject({
    "input.collection": "history",
    "input.setup.id": "1",
    "output.players.count": 1,
    "output.bots.count": 1,
  });
  const open = telemetry.spans().find((span) => span.name === "web.admin.open_battle_setup");
  expect(open?.spanContext().spanId).toBe(restored.parent?.parentSpanContext?.spanId);
  await host.attemptsTo(press("Reset battle setup"));
  expect(screen.getByLabelText("Map and battle type")).toHaveValue("");
  expect(screen.getByText("Battle setup reset to defaults.")).toBeVisible();
  const toggle = screen.getByRole("button", { name: "Battle parameters" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  await host.attemptsTo(click(toggle));
  expect(screen.getByLabelText("Countdown")).toHaveValue(10);
  expect(screen.getByRole("switch", { name: "Allow chat with the enemy team" })).toBeChecked();
  expect(screen.getByLabelText("Battle duration (minutes)")).toHaveValue(15);
  expect(screen.queryByLabelText("Vehicle for Bot 1")).toBeNull();
  expect(screen.queryByLabelText("Vehicle for Commander")).toBeNull();
  expect(await host.asks(control("button", "Battle history (1)"))).toBeVisible();

  await host.attemptsTo(press("Refresh players"));
  await waitFor(() => expect(screen.queryByLabelText("Loading battle options")).toBeNull());
  expect(screen.getByLabelText("Map and battle type")).toHaveValue("");
  await host.attemptsTo(
    select(screen.getByLabelText("Map and battle type"), "5"),
    addPlayer("Commander"),
    saveBattle("Training night"),
  );
  expect(await host.asks(message("Saved Training night."))).toBeVisible();
  expect(await host.asks(control("button", "Battle history (1)"))).toBeVisible();
  expect(library.saves[0].body).toMatchObject({
    name: "Training night",
    map_name: "Prokhorovka",
    setup: {
      arena_type: 5,
      duration_seconds: 900,
      parameters: { countdown: 10, friendly_fire: 0 },
      players: [{ name: "Commander", account_id: 123, inventory_id: 209, team: 1 }],
      bots: [],
    },
  });
  const save = telemetry.expectRequest(
    library.saves[0].trace,
    "web.admin.save_battle_setup",
    "/api/admin/battles/saved",
    201,
  );
  expect(save.parent?.attributes).toMatchObject({
    "input.players.count": 1,
    "output.outcome": "success",
    "output.setup.id": "1",
  });
  expect(telemetry.serializedSpanData()).not.toContain("Training night");
  await host.attemptsTo(enter(screen.getByLabelText("Setup name"), "training NIGHT"));
  expect(screen.getByRole("button", { name: "Save setup" })).toBeDisabled();
  await host.attemptsTo(
    press("Saved battles (1)"),
    press("Reset battle setup"),
    press("Load Training night"),
  );
  expect(screen.getByText(/Any unsaved changes will be lost/)).toBeVisible();
  await host.attemptsTo(press("Cancel"));
  expect(screen.getByLabelText("Map and battle type")).toHaveValue("");

  expect(library.loads).toHaveLength(1);
  server.setCommanderOnline(false);
  await host.attemptsTo(loadBattle("Training night"));
  expect(await host.asks(message(/Cannot start while Commander.*Offline/))).toBeVisible();
  const loaded = telemetry.spans().find((span) => span.name === "web.admin.load_battle_setup");
  const detail = telemetry.expectRequest(
    library.loads[1].trace,
    "web.admin.get_battle_setup",
    "/api/admin/battles/saved/{id}",
    200,
  );
  expect(detail.parent?.attributes).toMatchObject({
    "input.collection": "saved",
    "output.players.count": 1,
    "output.outcome": "success",
  });
  expect(detail.parent?.parentSpanContext?.spanId).toBe(loaded?.spanContext().spanId);
  expect(
    telemetry
      .spans()
      .some(
        (span) =>
          span.name === "web.admin.battle_options" &&
          span.parentSpanContext?.spanId === loaded?.spanContext().spanId,
      ),
  ).toBe(true);

  server.setCommanderOnline(true);
  await host.attemptsTo(press("Refresh players"));
  await waitFor(() => expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T-34"));
});

it(
  "reloads the latest successful launch and resolves a reconnected bot by name",
  { timeout: 20_000 },
  async () => {
    const telemetry = captureTraces();
    const server = withSavedBattles();
    const { library, posts, launchTraces, reconnected } = server;
    library.addSetup(previous);
    const host = await visitBattles();
    await host.attemptsTo(press("Battle parameters"));
    const duration = screen.getByLabelText("Battle duration (minutes)");
    expect(duration).toHaveValue(10);
    await host.attemptsTo(replace(duration, "12"));
    expect(screen.getByText(/Changes will be saved/)).toBeVisible();
    await customizeGameplay(host);

    const start = screen.getByRole("button", { name: "Start battle" });
    const behavior = screen.getByRole("combobox", { name: "Behavior for Bot 1" });
    expect(behavior).toHaveDisplayValue("Stationary");
    await host.attemptsTo(select(behavior, "QuickyBaby"), click(start));
    expect(await host.asks(message("Launch refused"))).toBeVisible();
    expect(await host.asks(control("button", "Battle history (1)"))).toBeVisible();

    server.acceptLaunches();
    await host.attemptsTo(click(start));
    expect(await host.asks(message("Battle started."))).toBeVisible();

    const updated = {
      arena_type: 5,
      parameters: {
        ...previous.parameters,
        spotting_system: 1,
        horsepower_multiplier: 2.5,
        hull_rotation_speed_multiplier: 1.5,
        turret_rotation_speed_multiplier: 2.5,
        friendly_fire: 1,
        global_chat_enabled: 0,
        auto_flip_enabled: 0,
        reload_time_multiplier: 0.5,
        shell_velocity_multiplier: 2,
        disable_module_damage: 1,
        speed_limit_enabled: 0,
        unlimited_ammo: 1,
        max_hp: 1,
        regeneration: 1,
        regeneration_delay_seconds: 7,
        weight_multiplier: 0.5,
        ramming_damage_per_kilojoule: 0,
        combat_rng: 0,
      },
      bots: [
        {
          team: 2,
          behavior: "connector",
          connector_id: reconnected.id,
          loadout: { vehicle: 81, equipment: [120, 0], hit_points: 650 },
        },
      ],
    };
    expect(await host.asks(control("button", "Battle history (2)"))).toBeVisible();
    expect(posts[1]).toMatchObject({ duration_seconds: 720, parameters: updated.parameters });
    telemetry.expectRequest(launchTraces[0], "web.admin.start_battle", "/api/admin/battles", 409);
    const started = telemetry.expectRequest(
      launchTraces[1],
      "web.admin.start_battle",
      "/api/admin/battles",
      200,
    );
    const refresh = telemetry.expectRequest(
      library.lists.filter(({ collection }) => collection === "history").at(-1)?.trace ?? null,
      "web.admin.list_battle_setups",
      "/api/admin/battles/history",
      200,
    );
    expect(refresh.parent?.parentSpanContext?.spanId).toBe(
      started.parent?.parentSpanContext?.spanId,
    );
    host.unmount();

    server.disconnectBot();
    const restored = await visitBattles();
    const restoredBehavior = await restored.asks(control("combobox", "Behavior for Bot 1"));
    expect(restoredBehavior).toHaveDisplayValue("QuickyBaby (unavailable)");
    expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T-34");
    const restoredStart = screen.getByRole("button", { name: "Start battle" });
    expect(restoredStart).toBeDisabled();

    server.reconnectBot();
    await waitFor(() => expect(restoredBehavior).toHaveDisplayValue("QuickyBaby"));
    expect(restoredStart).toBeEnabled();
    await reviewRestoredSettings(restored);

    const restoredDuration = screen.getByLabelText("Battle duration (minutes)");
    await restored.attemptsTo(replace(restoredDuration, "14"), click(restoredStart));
    expect(await restored.asks(control("button", "Battle history (3)"))).toBeVisible();
    expect(posts[2]).toMatchObject({ ...updated, duration_seconds: 840 });
    expect(posts[2]).not.toHaveProperty("bots.0.connector_name");
    telemetry.expectRequest(launchTraces[2], "web.admin.start_battle", "/api/admin/battles", 200);
  },
);

it("keeps bot order across teams when launching a saved setup after a controller reconnects", async () => {
  const telemetry = captureTraces();
  const server = withSavedBattles();
  const { library, posts, launchTraces, reconnected } = server;
  const loadout = { vehicle: 81 };
  library.addSetup(
    {
      ...previous,
      players: [],
      bots: [
        { team: 2, behavior: "connector", connector_name: "QuickyBaby", loadout },
        { team: 1, behavior: "stationary", loadout },
        { team: 1, behavior: "connector", connector_name: "QuickyBaby", loadout },
      ],
    },
    "Bot practice",
  );
  server.acceptLaunches();
  server.disconnectBot();
  const host = await visitBattles();
  await host.attemptsTo(press("Saved battles (1)"), loadBattle("Bot practice"));
  const first = await host.asks(field("Behavior for Bot 1"));
  const start = await host.asks(control("button", "Start battle"));
  expect(first).toHaveDisplayValue("QuickyBaby (unavailable)");
  expect(start).toBeDisabled();

  server.reconnectBot();
  await waitFor(() => expect(first).toHaveDisplayValue("QuickyBaby"));
  expect(await host.asks(field("Behavior for Bot 2"))).toHaveDisplayValue("Stationary");
  expect(await host.asks(field("Behavior for Bot 3"))).toHaveDisplayValue("QuickyBaby");
  await host.attemptsTo(click(start));
  expect(await host.asks(message("Battle started."))).toBeVisible();
  expect(posts[0].bots).toEqual([
    { team: 2, behavior: "connector", connector_id: reconnected.id, loadout },
    { team: 1, behavior: "stationary", loadout },
    { team: 1, behavior: "connector", connector_id: reconnected.id, loadout },
  ]);
  const { parent } = telemetry.expectRequest(
    launchTraces[0],
    "web.admin.start_battle",
    "/api/admin/battles",
    200,
  );
  expect(parent?.attributes).toMatchObject({
    "input.players.count": 0,
    "input.bots.count": 3,
    "input.bots.connector_count": 2,
    "output.players.handoff_count": 0,
  });
});

it("reports a history write failure without losing the successful battle receipt or launching twice", async () => {
  const telemetry = captureTraces();
  const server = withSavedBattles();
  server.library.addSetup(previous);
  server.acceptLaunches();
  server.library.failHistoryWrites();
  const host = await visitBattles();
  await host.attemptsTo(press("Start battle"));
  expect(
    await host.asks(message("The battle started, but its settings could not be saved to history.")),
  ).toBeVisible();
  expect(await host.asks(message("Battle started."))).toBeVisible();
  expect(await host.asks(control("button", "Battle history (1)"))).toBeVisible();
  expect(server.posts).toHaveLength(1);
  const { parent } = telemetry.expectRequest(
    server.launchTraces[0],
    "web.admin.start_battle",
    "/api/admin/battles",
    200,
  );
  expect(parent?.attributes["output.history_saved"]).toBe(false);
});

it("pages through history without replacing edits until the selected launch is confirmed", async () => {
  const telemetry = captureTraces();
  const { library } = withSavedBattles();
  library.addSetup({ ...previous, duration_seconds: 420 }, null, "Oldest map");
  for (let i = 0; i < 30; i++) library.addSetup(previous);
  const host = await visitBattles();
  const duration = await host.asks(field("Battle duration (minutes)"));
  expect(duration).toHaveValue(10);
  await host.attemptsTo(replace(duration, "13"), press("Battle history (31)"));
  expect(await host.asks(message("Page 1 of 2"))).toBeVisible();
  expect(screen.queryByText("Oldest map")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Previous battle history page" })).toBeDisabled();
  await host.attemptsTo(press("Next battle history page"));
  const oldest = await host.asks(control("row", /Oldest map 1 1/));
  expect(await host.asks(message("Page 2 of 2"))).toBeVisible();
  expect(screen.getByRole("button", { name: "Next battle history page" })).toBeDisabled();
  expect(duration).toHaveValue(13);
  expect(library.loads).toHaveLength(1);
  const page = library.lists.find(({ collection, page }) => collection === "history" && page === 2);
  const { parent } = telemetry.expectRequest(
    page?.trace ?? null,
    "web.admin.list_battle_setups",
    "/api/admin/battles/history",
    200,
  );
  expect(parent?.attributes).toMatchObject({
    "input.collection": "history",
    "input.page": 2,
    "output.setups.count": 1,
    "output.setups.total": 31,
  });
  await host.attemptsTo(
    click(within(oldest).getByRole("button", { name: /Load/ })),
    press("Load battle"),
  );
  await waitFor(() => expect(duration).toHaveValue(7));
  expect(library.loads).toMatchObject([
    { collection: "history", id: "31" },
    { collection: "history", id: "1" },
  ]);
});

it("keeps a draft after a server name conflict with a saved battle on another page", async () => {
  const telemetry = captureTraces();
  const { library } = withSavedBattles();
  library.addSetup(previous, "Monday");
  for (let i = 0; i < 30; i++) library.addSetup(previous, `Setup ${i}`);
  const host = await visitBattles();
  await host.attemptsTo(
    select(field("Map and battle type"), "Prokhorovka"),
    saveBattle("  MONDAY  "),
  );
  expect(
    await host.asks(message("A setup with this name already exists. Choose another name.")),
  ).toBeVisible();
  expect(await host.asks(field("Setup name"))).toHaveValue("  MONDAY  ");
  expect(await host.asks(field("Map and battle type"))).toHaveDisplayValue("Prokhorovka");
  expect(library.saves[0].body.name).toBe("MONDAY");
  const { parent } = telemetry.expectRequest(
    library.saves[0].trace,
    "web.admin.save_battle_setup",
    "/api/admin/battles/saved",
    409,
  );
  expect(parent?.attributes["output.outcome"]).toBe("conflict");
  await host.attemptsTo(press("Saved battles (31)"), press("Next saved battles page"));
  expect(await host.asks(control("row", /Monday Prokhorovka 1 1/))).toBeVisible();
  expect(await host.asks(control("button", "Save setup"))).toBeDisabled();
});

it("retries a failed library request without resetting the form", async () => {
  const telemetry = captureTraces();
  const { library } = withSavedBattles();
  library.addSetup(previous, "Practice");
  let failedTrace: string | null = null;
  httpServer.use(
    http.get(
      `${origin}/battles/saved`,
      ({ request }) => {
        failedTrace = request.headers.get("traceparent");
        return HttpResponse.json({ message: "Temporarily unavailable." }, { status: 503 });
      },
      { once: true },
    ),
  );
  const host = await visitBattles();
  expect(await host.asks(message(/Saved battles could not be loaded/))).toBeVisible();
  const { parent } = telemetry.expectRequest(
    failedTrace,
    "web.admin.list_battle_setups",
    "/api/admin/battles/saved",
    503,
  );
  expect(parent?.attributes["output.outcome"]).toBe("server_error");
  await host.attemptsTo(
    replace(field("Battle duration (minutes)"), "13"),
    press("Retry saved battles"),
    press("Saved battles (1)"),
  );
  expect(await host.asks(control("row", /Practice Prokhorovka 1 1/))).toBeVisible();
  expect(await host.asks(field("Battle duration (minutes)"))).toHaveValue(13);
});

it("preserves the current draft when a selected setup is unavailable", async () => {
  const telemetry = captureTraces();
  const { library } = withSavedBattles();
  const id = library.addSetup(previous, "Practice");
  let trace: string | null = null;
  httpServer.use(
    http.get(`${origin}/battles/saved/${id}`, ({ request }) => {
      trace = request.headers.get("traceparent");
      return HttpResponse.json({ message: "This battle setup is unavailable." }, { status: 404 });
    }),
  );
  const host = await visitBattles();
  await host.attemptsTo(
    replace(field("Battle duration (minutes)"), "13"),
    press("Saved battles (1)"),
    loadBattle("Practice"),
  );
  expect(await host.asks(message("This battle setup is unavailable."))).toBeVisible();
  expect(await host.asks(field("Battle duration (minutes)"))).toHaveValue(13);
  expect(await host.asks(field("Map and battle type"))).toHaveValue("");
  const { parent } = telemetry.expectRequest(
    trace,
    "web.admin.get_battle_setup",
    "/api/admin/battles/saved/{id}",
    404,
  );
  expect(parent?.attributes["output.outcome"]).toBe("rejected");
});

type Host = Awaited<ReturnType<typeof visitBattles>>;

async function reviewInitialSettings(host: Host) {
  const toggle = screen.getByRole("button", { name: "Battle parameters" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByRole("heading", { name: "Gameplay" })).toBeNull();
  expect(screen.getByText("Loaded from your last launched battle")).toBeVisible();
  await host.attemptsTo(click(toggle));
  expect(screen.getByLabelText("Countdown")).toHaveValue(2);
  expect(
    screen.getAllByRole("heading", { level: 3 }).map(({ textContent }) => textContent),
  ).toEqual(expect.arrayContaining(["Gameplay", "Timing"]));
  const gameplayHeading = screen.getByRole("heading", { name: "Gameplay" });
  expect(
    gameplayHeading.compareDocumentPosition(screen.getByRole("heading", { name: "Timing" })) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(screen.getByRole("combobox", { name: "Spotting system" })).toHaveTextContent("Arcade");
  expect(screen.getByRole("spinbutton", { name: "Horsepower multiplier" })).toHaveValue(1);
  expect(screen.getByRole("spinbutton", { name: "Hull rotation speed multiplier" })).toHaveValue(1);
  expect(screen.getByRole("spinbutton", { name: "Turret rotation speed multiplier" })).toHaveValue(
    1,
  );
  expect(screen.getByRole("switch", { name: "Friendly fire" })).not.toBeChecked();
  expect(screen.getByRole("spinbutton", { name: "Reload time multiplier" })).toHaveValue(1);
  expect(screen.getByRole("spinbutton", { name: "Shell velocity multiplier" })).toHaveValue(1);
  expect(screen.getByRole("switch", { name: "Disable module damage" })).not.toBeChecked();
  expect(screen.getByRole("heading", { name: "Ramming" })).toBeVisible();
  expect(screen.getByRole("spinbutton", { name: "Ramming damage (HP per kJ)" })).toHaveValue(0.1);
  expect(screen.getByRole("spinbutton", { name: "Weight multiplier" })).toHaveValue(1);
  expect(screen.getByRole("switch", { name: "Vehicle speed limit" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "Unlimited ammo" })).not.toBeChecked();
  expect(screen.getByRole("switch", { name: "Max HP" })).not.toBeChecked();
  expect(screen.getByRole("switch", { name: "Regeneration" })).not.toBeChecked();
  expect(screen.getByRole("spinbutton", { name: "Regeneration delay (seconds)" })).toHaveValue(10);
  expect(screen.getByRole("switch", { name: "Combat RNG" })).toBeChecked();
  await host.attemptsTo(click(toggle));
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.getByText("Loaded from your last launched battle")).toBeVisible();
  expect(screen.getByText(/Bot 1: review equipment/)).toBeVisible();
  expect(screen.getByLabelText("Vehicle for Bot 1")).toHaveValue("T-34");
  expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T-34");
}

async function customizeGameplay(host: Host) {
  const start = screen.getByRole("button", { name: "Start battle" });
  const spotting = screen.getByRole("combobox", { name: "Spotting system" });
  await host.attemptsTo(click(spotting));
  expect(await host.asks(control("option", /Fog of war.*not implemented/))).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await host.attemptsTo(choose("Everyone visible"));
  for (const name of [
    "Vehicle speed limit",
    "Unlimited ammo",
    "Max HP",
    "Regeneration",
    "Combat RNG",
    "Disable module damage",
    "Automatically right immobilized vehicles",
    "Friendly fire",
    "Allow chat with the enemy team",
  ]) {
    await host.attemptsTo(click(screen.getByRole("switch", { name })));
  }
  await host.attemptsTo(setParameter("Regeneration delay (seconds)", "7.5"));
  expect(start).toBeDisabled();
  await host.attemptsTo(
    setParameter("Regeneration delay (seconds)", "7"),
    setParameter("Horsepower multiplier", "2.5"),
    setParameter("Hull rotation speed multiplier", "1.5"),
    setParameter("Turret rotation speed multiplier", "2.5"),
    setParameter("Reload time multiplier", "-1"),
  );
  expect(start).toBeDisabled();
  await host.attemptsTo(
    setParameter("Reload time multiplier", "0.5"),
    setParameter("Shell velocity multiplier", "2"),
    setParameter("Weight multiplier", "0"),
  );
  expect(start).toBeDisabled();
  await host.attemptsTo(
    setParameter("Weight multiplier", "0.5"),
    setParameter("Ramming damage (HP per kJ)", "-1"),
  );
  expect(start).toBeDisabled();
  await host.attemptsTo(setParameter("Ramming damage (HP per kJ)", "0"));
}

async function reviewRestoredSettings(host: Host) {
  const restoredToggle = screen.getByRole("button", { name: "Battle parameters" });
  expect(restoredToggle).toHaveAttribute("aria-expanded", "false");
  await host.attemptsTo(click(restoredToggle));
  expect(screen.getByRole("combobox", { name: "Spotting system" })).toHaveTextContent(
    "Everyone visible",
  );
  expect(screen.getByRole("switch", { name: "Unlimited ammo" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "Disable module damage" })).toBeChecked();
  expect(screen.getByRole("spinbutton", { name: "Hull rotation speed multiplier" })).toHaveValue(
    1.5,
  );
  expect(screen.getByRole("switch", { name: "Friendly fire" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "Allow chat with the enemy team" })).not.toBeChecked();
  expect(screen.getByRole("spinbutton", { name: "Turret rotation speed multiplier" })).toHaveValue(
    2.5,
  );
  expect(screen.getByRole("spinbutton", { name: "Reload time multiplier" })).toHaveValue(0.5);
  expect(screen.getByRole("spinbutton", { name: "Shell velocity multiplier" })).toHaveValue(2);
  expect(screen.getByRole("switch", { name: "Max HP" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "Regeneration" })).toBeChecked();
  expect(screen.getByRole("spinbutton", { name: "Regeneration delay (seconds)" })).toHaveValue(7);
  expect(screen.getByRole("switch", { name: "Combat RNG" })).not.toBeChecked();
  expect(screen.getByRole("spinbutton", { name: "Weight multiplier" })).toHaveValue(0.5);
  expect(screen.getByRole("spinbutton", { name: "Ramming damage (HP per kJ)" })).toHaveValue(0);
  await host.attemptsTo(click(restoredToggle));
}

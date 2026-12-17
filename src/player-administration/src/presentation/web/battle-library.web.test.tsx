import { screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vite-plus/test";
import {
  choose,
  click,
  control,
  enter,
  message,
  press,
  replace,
  select,
} from "../../../../server-runtime/src/infrastructure/web/test/browser";
import { actor } from "../../../../server-runtime/src/infrastructure/web/test/screenplay";
import { captureTraces } from "../../../../server-runtime/src/infrastructure/web/test/traces";
import {
  battleEntries,
  lastBattleKey,
  storeEntry,
} from "../../battle_setup/infrastructure/last-battle";
import type { BattleEntry, Collection } from "../../battle_setup/infrastructure/last-battle";
import { visitBattles, addPlayer, saveBattle, loadBattle, setParameter } from "./test/training";
import { withSavedBattles, withLegacyRoster } from "./test/battle-server";

it("lists and restores legacy bot rosters in the battle library", async () => {
  const legacySetup = {
    arena_type: 5,
    duration_seconds: 600,
    parameters: {},
    dummies: [{ team: 2, loadout: { vehicle: 81 } }],
  };
  localStorage.setItem(
    "wot.admin.battles.saved.v1",
    JSON.stringify([
      { name: "Old practice", mapName: "Prokhorovka", setup: legacySetup },
      { name: "Damaged", mapName: "Prokhorovka", setup: { ...legacySetup, dummies: null } },
    ]),
  );
  localStorage.setItem(
    "wot.admin.battles.history.v1",
    JSON.stringify([
      {
        name: "Previous launch",
        mapName: "Prokhorovka",
        setup: {
          ...legacySetup,
          dummies: [{ team: 2, behavior: "quickybaby", loadout: { vehicle: 81 } }],
        },
      },
    ]),
  );
  const telemetry = captureTraces();
  withLegacyRoster();
  const host = await visitBattles();
  const behavior = await host.asks(control("combobox", "Behavior for Bot 1"));
  expect(behavior).toHaveDisplayValue("Connector unavailable");
  expect(screen.getByText("Loaded from your last launched battle")).toBeVisible();
  await host.attemptsTo(press("Saved battles (1)"));
  expect(screen.getByRole("row", { name: /Old practice Prokhorovka 0 1/ })).toBeVisible();
  await host.attemptsTo(loadBattle("Old practice"));
  expect(await host.asks(message("Loaded Old practice."))).toBeVisible();
  expect(await host.asks(control("combobox", "Behavior for Bot 1"))).toHaveDisplayValue(
    "Stationary",
  );
  expect(screen.getByLabelText("Vehicle for Bot 1")).toHaveValue("T-34");
  const load = telemetry.spans().find((span) => span.name === "web.admin.load_battle_setup");
  expect(load?.attributes).toMatchObject({ "input.bots.count": 1, "output.outcome": "success" });
});

it("restores and resets saved battle setups", { timeout: 20_000 }, async () => {
  const previous = {
    arena_type: 5,
    duration_seconds: 600,
    parameters: { countdown: 2 },
    bots: [{ team: 2, loadout: { vehicle: 81, equipment: [120, 999], hit_points: 650 } }],
  };
  const stored = JSON.stringify({
    arena_type: previous.arena_type,
    duration_seconds: previous.duration_seconds,
    dummies: previous.bots,
    parameters: {
      ...previous.parameters,
      parked_vehicle_pose_interval_ticks: 5,
      bot_waypoint_metres: 8,
      unlimited_life: 1,
    },
  });
  localStorage.setItem(lastBattleKey, stored);
  const telemetry = captureTraces();
  const server = withSavedBattles();
  const { posts, launchTraces, reconnected } = server;

  const first = await visitBattles();
  await reviewLegacySettings(first);
  await first.attemptsTo(addPlayer("Commander"), press("Reset battle setup"));
  expect(screen.getByLabelText("Map and battle type")).toHaveValue("");
  expect(screen.getByText("Battle setup reset to defaults.")).toBeVisible();
  const toggle = screen.getByRole("button", { name: "Battle parameters" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  await first.attemptsTo(click(toggle));
  expect(screen.getByLabelText("Countdown")).toHaveValue(10);
  expect(screen.getByRole("switch", { name: "Allow chat with the enemy team" })).toBeChecked();
  expect(screen.getByLabelText("Battle duration (minutes)")).toHaveValue(15);
  expect(screen.queryByLabelText("Vehicle for Bot 1")).toBeNull();
  expect(screen.queryByLabelText("Vehicle for Commander")).toBeNull();
  expect(localStorage.getItem(lastBattleKey)).toBe(stored);

  await first.attemptsTo(press("Refresh players"));
  await waitFor(() => expect(screen.queryByLabelText("Loading battle options")).toBeNull());
  expect(screen.getByLabelText("Map and battle type")).toHaveValue("");
  await first.attemptsTo(
    select(screen.getByLabelText("Map and battle type"), "5"),
    addPlayer("Commander"),
    saveBattle("Training night"),
  );
  expect(await first.asks(message("Saved Training night."))).toBeVisible();
  expect(battleEntries("history")).toHaveLength(0);
  expect(
    telemetry.spans().find((span) => span.name === "web.admin.save_battle_setup")?.attributes,
  ).toMatchObject({ "input.players.count": 1, "output.outcome": "success" });
  await first.attemptsTo(enter(screen.getByLabelText("Setup name"), "training NIGHT"));
  expect(screen.getByRole("button", { name: "Save setup" })).toBeDisabled();
  await first.attemptsTo(
    press("Saved battles (1)"),
    press("Reset battle setup"),
    press("Load Training night"),
  );
  expect(screen.getByText(/Any unsaved changes will be lost/)).toBeVisible();
  await first.attemptsTo(press("Cancel"));
  expect(screen.getByLabelText("Map and battle type")).toHaveValue("");

  server.setCommanderOnline(false);
  await first.attemptsTo(loadBattle("Training night"));
  expect(await first.asks(message(/Cannot start while Commander.*Offline/))).toBeVisible();
  const loaded = telemetry.spans().find((span) => span.name === "web.admin.load_battle_setup");
  expect(loaded?.attributes).toMatchObject({
    "input.players.count": 1,
    "output.outcome": "success",
  });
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
  await first.attemptsTo(press("Refresh players"));
  await waitFor(() => expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T-34"));
  first.unmount();

  const second = await visitBattles();
  await second.attemptsTo(press("Battle parameters"));
  const duration = screen.getByLabelText("Battle duration (minutes)");
  expect(duration).toHaveValue(10);
  await second.attemptsTo(replace(duration, "12"));
  expect(screen.getByText(/Changes will be saved/)).toBeVisible();
  await second.attemptsTo(addPlayer("Commander"));
  await customizeGameplay(second);

  const start = screen.getByRole("button", { name: "Start battle" });
  const behavior = screen.getByRole("combobox", { name: "Behavior for Bot 1" });
  expect(behavior).toHaveDisplayValue("Stationary");
  await second.attemptsTo(select(behavior, "QuickyBaby"), click(start));
  expect(await second.asks(message("Launch refused"))).toBeVisible();
  expect(localStorage.getItem(lastBattleKey)).toBe(stored);

  server.acceptLaunches();
  await second.attemptsTo(click(start));
  expect(await second.asks(message("Battle started."))).toBeVisible();

  const updated = {
    ...previous,
    duration_seconds: 720,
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
        connector_name: "QuickyBaby",
        loadout: { vehicle: 81, equipment: [120, 0], hit_points: 650 },
      },
    ],
  };
  expect(battleEntries("history")[0]?.setup).toMatchObject(updated);
  expect(posts[1]).toMatchObject({ parameters: updated.parameters });
  expect(posts[1]).not.toHaveProperty("parameters.parked_vehicle_pose_interval_ticks");
  expect(posts[1]).not.toHaveProperty("parameters.bot_waypoint_metres");
  expect(posts[1]).not.toHaveProperty("parameters.unlimited_life");
  telemetry.expectRequest(launchTraces[0], "web.admin.start_battle", "/api/admin/battles", 409);
  telemetry.expectRequest(launchTraces[1], "web.admin.start_battle", "/api/admin/battles", 200);
  second.unmount();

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
  await waitFor(() =>
    expect(battleEntries("history")[0]?.setup).toMatchObject({
      ...updated,
      duration_seconds: 840,
    }),
  );
  expect(posts[2]).toMatchObject({
    bots: [{ team: 2, behavior: "connector", connector_id: reconnected.id }],
  });
  expect(posts[2]).not.toHaveProperty("bots.0.connector_name");
  telemetry.expectRequest(launchTraces[2], "web.admin.start_battle", "/api/admin/battles", 200);

  const write = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new Error("Storage unavailable");
  });
  try {
    expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T-34");
    await restored.attemptsTo(click(restoredStart));
    expect(await restored.asks(message(/could not save its settings/))).toBeVisible();
  } finally {
    write.mockRestore();
  }
});

type Host = Awaited<ReturnType<typeof visitBattles>>;

async function reviewLegacySettings(host: Host) {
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
  expect(screen.getByText(/They replace Unlimited life in your saved setup/)).toBeVisible();
  expect(screen.getByRole("switch", { name: "Combat RNG" })).toBeChecked();
  await host.attemptsTo(click(toggle));
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.getByText("Loaded from your last launched battle")).toBeVisible();
  expect(screen.getByText(/Bot 1: review equipment/)).toBeVisible();
  expect(screen.getByLabelText("Vehicle for Bot 1")).toHaveValue("T-34");
  expect(screen.queryByLabelText("Vehicle for Commander")).toBeNull();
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

type Library = { storeEntry: typeof storeEntry; battleEntries: typeof battleEntries };

const recordSetup =
  (collection: Collection, entry: BattleEntry) =>
  ({ storeEntry }: Library) =>
    storeEntry(collection, entry);

const entries =
  (collection: Collection) =>
  ({ battleEntries }: Library) =>
    battleEntries(collection);

it("retains the newest 30 starts independently of named setups", async () => {
  const entry = {
    name: "Practice",
    mapName: "Map",
    setup: { arena_type: 1, duration_seconds: 900, players: [], bots: [], parameters: {} },
  };

  const host = actor({ storeEntry, battleEntries });
  await host.attemptsTo(recordSetup("saved", entry));
  for (let i = 1; i <= 31; i++)
    await host.attemptsTo(recordSetup("history", { ...entry, name: String(i) }));

  const history = host.asks(entries("history"));
  expect(history).toHaveLength(30);
  expect(history[0]?.name).toBe("31");
  expect(history.at(-1)?.name).toBe("2");
  expect(host.asks(entries("saved"))).toEqual([entry]);
});

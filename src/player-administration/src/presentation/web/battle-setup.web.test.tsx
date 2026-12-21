import { SpanStatusCode } from "@opentelemetry/api";
import { screen, waitFor, within } from "@testing-library/react";
import { expect, it } from "vite-plus/test";
import {
  choose,
  clear,
  click,
  control,
  enter,
  field,
  keys,
  message,
  openPicker,
  paste,
  press,
  replace,
  select,
} from "../../../../server-runtime/src/infrastructure/web/test/browser";
import { captureTraces } from "../../../../server-runtime/src/infrastructure/web/test/traces";
import { quickyBabyConnector } from "./test/dashboard";
import {
  visitBattles,
  addPlayer,
  saveBattle,
  loadoutFor,
  changeModule,
  startBattle,
} from "./test/training";
import {
  withBotOnlyBattle,
  withTrainingRoster,
  withLateConnector,
  withPreviousLaunch,
  withSpottingRanges,
} from "./test/battle-server";

const chooseTank = (name: string) =>
  click(async ({ page }) => within(await page.findByRole("listbox")).getByRole("option", { name }));

type Host = Awaited<ReturnType<typeof visitBattles>>;
type TrainingRoster = ReturnType<typeof withTrainingRoster>;

const chooseCustom = press("Choose custom tank for Commander");

it("starts and restores a battle with only bots when no players are connected", async () => {
  const telemetry = captureTraces();
  const posts = withBotOnlyBattle();
  const host = await visitBattles();
  await host.attemptsTo(select(field("Map and battle type"), "Prokhorovka"));
  const start = await host.asks(control("button", "Start battle"));
  expect(start).toBeDisabled();

  await host.attemptsTo(press("Add bot"), openPicker("Vehicle for Bot 1"), chooseTank("T-34"));
  expect(await host.asks(field("Team for Bot 1"))).toHaveDisplayValue("Team 1");
  expect(await host.asks(message("Assign a combat vehicle to Team 2."))).toBeVisible();
  expect(start).toBeDisabled();
  await host.attemptsTo(press("Add bot"), openPicker("Vehicle for Bot 2"), chooseTank("T-34"));
  const secondTeam = await host.asks(field("Team for Bot 2"));
  expect(secondTeam).toHaveDisplayValue("Team 2");
  expect(start).toBeEnabled();
  await host.attemptsTo(select(secondTeam, "Team 1"));
  expect(start).toBeDisabled();
  expect(posts).toHaveLength(0);

  await host.attemptsTo(
    select(secondTeam, "Team 2"),
    select(field("Behavior for Bot 2"), "QuickyBaby"),
    startBattle,
  );
  expect(await host.asks(message(/Bot 2's connector is disconnected/))).toBeVisible();
  expect(await host.asks(control("button", "Battle history (0)"))).toBeVisible();
  telemetry.expectRequest(
    posts[0]?.trace ?? null,
    "web.admin.start_battle",
    "/api/admin/battles",
    409,
  );

  await host.attemptsTo(startBattle);
  expect(await host.asks(message("Battle started."))).toBeVisible();
  expect(posts[1]?.body).toMatchObject({
    arena_type: 5,
    duration_seconds: 900,
    players: [],
    bots: [
      { team: 1, behavior: "stationary", loadout: { vehicle: 81 } },
      {
        team: 2,
        behavior: "connector",
        connector_id: quickyBabyConnector.id,
        loadout: { vehicle: 81 },
      },
    ],
  });
  const { parent } = telemetry.expectRequest(
    posts[1]?.trace ?? null,
    "web.admin.start_battle",
    "/api/admin/battles",
    200,
  );
  expect(parent?.attributes).toMatchObject({
    "input.players.count": 0,
    "input.bots.count": 2,
    "input.bots.connector_count": 1,
    "output.players.handoff_count": 0,
    "output.history_saved": true,
    "output.battle.id": 7,
  });
  host.unmount();

  const restored = await visitBattles();
  expect(await restored.asks(message("Loaded from your last launched battle"))).toBeVisible();
  expect(await restored.asks(field("Behavior for Bot 2"))).toHaveDisplayValue("QuickyBaby");
  expect(await restored.asks(control("button", "Start battle"))).toBeEnabled();
  await restored.attemptsTo(press("Battle history (1)"));
  expect(await restored.asks(control("row", /Prokhorovka 0 2/))).toBeVisible();
});

it("reports a bot admission failure and retries the same two connector seats", async () => {
  const telemetry = captureTraces();
  const failure =
    "Bot 1 could not join the battle. Check its game server connection and try again.";
  const posts = withBotOnlyBattle(failure);
  const host = await visitBattles();
  await host.attemptsTo(select(field("Map and battle type"), "Prokhorovka"));
  for (const bot of ["Bot 1", "Bot 2"]) {
    await host.attemptsTo(
      press("Add bot"),
      openPicker(`Vehicle for ${bot}`),
      chooseTank("T-34"),
      select(field(`Behavior for ${bot}`), "QuickyBaby"),
    );
  }

  await host.attemptsTo(startBattle);
  expect(await host.asks(message(failure))).toBeVisible();
  expect(await host.asks(control("button", "Battle history (0)"))).toBeVisible();
  const { parent } = telemetry.expectRequest(
    posts[0]?.trace ?? null,
    "web.admin.start_battle",
    "/api/admin/battles",
    409,
  );
  expect(parent?.attributes).toMatchObject({
    "input.bots.connector_count": 2,
    "output.outcome": "conflict",
  });
  expect(telemetry.serializedSpanData()).not.toContain(failure);

  await host.attemptsTo(startBattle);
  expect(await host.asks(message("Battle started."))).toBeVisible();
  expect(screen.queryByText(failure)).toBeNull();
  expect(posts[1]?.body).toEqual(posts[0]?.body);
  telemetry.expectRequest(
    posts[1]?.trace ?? null,
    "web.admin.start_battle",
    "/api/admin/battles",
    200,
  );
});

it("starts Training with players and a customized bot", { timeout: 15_000 }, async () => {
  const telemetry = captureTraces();
  const roster = withTrainingRoster();
  const { posts } = roster;
  const host = await visitBattles();

  await host.attemptsTo(select(field("Map and battle type"), "Prokhorovka · Standard Battle"));
  const duration = screen.getByRole("spinbutton", { name: "Battle duration (minutes)" });
  expect(duration).toHaveValue(16);
  const parameters = screen.getByRole("button", { name: "Battle parameters" });
  expect(parameters).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByRole("spinbutton", { name: "Countdown (seconds)" })).toBeNull();
  expect(duration).toHaveAttribute("min", "8");
  expect(duration).toHaveAttribute("max", "20");
  expect(duration).toHaveAttribute("step", "2");

  await host.attemptsTo(addPlayer("Scout", "Scout · In battle"));
  expect(screen.getByText(/Cannot start while Scout/)).toBeVisible();
  await host.attemptsTo(press("Remove Scout"), addPlayer("Commander"), addPlayer("Wingmate"));

  await customizeCommanderTank(host);
  await upgradeWingmateTank(host);
  await configureBot(host);
  await adjustBattleParameters(host, duration, parameters);

  await host.attemptsTo(press("Show owned tanks for Commander"));
  const garageVehicle = screen.getByRole("combobox", { name: "Vehicle for Commander" });
  await host.attemptsTo(replace(garageVehicle, "obser"), choose("Observer"));
  for (const name of ["Commander", "Wingmate"]) {
    await host.attemptsTo(
      select(screen.getByRole("combobox", { name: `Tactical unit for ${name}` }), "1"),
    );
  }
  await host.attemptsTo(startBattle);
  expect(await host.asks(message("A selected player is no longer available."))).toBeVisible();
  expect(posts[0]?.body).toHaveProperty("players.0", {
    account_id: 123,
    team: 1,
    tactical_unit: 1,
    inventory_id: null,
  });

  await host.attemptsTo(chooseCustom, press("Refresh players"));
  expect(await screen.findByText("In battle", { exact: true })).toBeVisible();
  expect(screen.getByLabelText("Vehicle for Wingmate")).toBeDisabled();
  expect(screen.getByRole("button", { name: "Start battle" })).toBeDisabled();

  roster.releaseWingmate();
  await host.attemptsTo(press("Refresh players"));
  await waitFor(() => expect(screen.getByRole("button", { name: "Start battle" })).toBeEnabled());
  await host.attemptsTo(startBattle);
  expect(await host.asks(message("Battle started."))).toBeVisible();

  await host.attemptsTo(press("Battle history (1)"));
  expect(await host.asks(control("row", /Prokhorovka 2 1/))).toBeVisible();
  expectTrainingRequest(roster);
  expectTrainingTraces(telemetry, roster);
});

async function customizeCommanderTank(host: Host) {
  const commanderVehicle = screen.getByLabelText("Vehicle for Commander");
  await host.attemptsTo(click(commanderVehicle));
  const garageOptions = within(await screen.findByRole("listbox"));
  expect(garageOptions.getAllByRole("option").map((option) => option.textContent)).toEqual([
    "FT · Crew incomplete",
    "Observer",
    "T1 Cunningham",
    "T-2",
    "T-100",
  ]);
  const unreadyTank = garageOptions.getByRole("option", { name: "FT · Crew incomplete" });
  expect(unreadyTank).toHaveAttribute("aria-disabled", "true");
  expect(commanderVehicle).toHaveValue("T1 Cunningham");
  await host.attemptsTo(keys("{Escape}"));
  expect(screen.getByRole("button", { name: "Start battle" })).toBeDisabled();
  await host.attemptsTo(chooseCustom);
  expect(screen.queryByLabelText("Vehicle for Commander", { exact: true })).toBeNull();
  await host.attemptsTo(press("Show owned tanks for Commander"));
  expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T1 Cunningham");
  await host.attemptsTo(chooseCustom);
  const customize = screen.getByRole("button", { name: "Customize tank for Commander" });
  expect(customize).toBeDisabled();
  await host.attemptsTo(
    enter(screen.getByRole("combobox", { name: "Custom vehicle for Commander" }), "34"),
  );
  expect(within(await screen.findByRole("listbox")).getAllByRole("option")).toHaveLength(1);
  await host.attemptsTo(chooseTank("T-34"), click(customize));

  const playerDialog = await host.asks(loadoutFor("Commander"));
  expect(await playerDialog.findByLabelText("Gun", { exact: true })).toHaveValue("801");
  expect(playerDialog.getByRole("spinbutton", { name: "Hit points" })).toHaveAttribute(
    "placeholder",
    "450",
  );
  expect(playerDialog.getByText("77 / 77 rounds")).toBeVisible();
  expect(playerDialog.getByText("Module weight 500 / 500 kg")).toBeVisible();
  const applyPlayer = playerDialog.getByRole("button", { name: "Apply loadout" });

  await host.attemptsTo(changeModule(playerDialog, "Turret", "Upgraded turret"));
  expect(playerDialog.getByLabelText("Gun", { exact: true })).toHaveValue("802");
  const upgradedAmmo = playerDialog.getByRole("spinbutton", { name: "UBR-350A rounds" });
  expect(upgradedAmmo).toHaveValue(45);
  expect(upgradedAmmo).toHaveAttribute("max", "45");
  expect(playerDialog.getByText("45 / 45 rounds")).toBeVisible();
  expect(playerDialog.getByRole("spinbutton", { name: "Hit points" })).toHaveAttribute(
    "placeholder",
    "500",
  );
  expect(playerDialog.getByRole("alert")).toHaveTextContent("Module weight 550 / 500 kg");
  expect(applyPlayer).toBeDisabled();

  await host.attemptsTo(changeModule(playerDialog, "Suspension", "Upgraded suspension"));
  expect(playerDialog.getByText("Module weight 550 / 600 kg")).toBeVisible();
  expect(applyPlayer).toBeEnabled();
  await host.attemptsTo(enter(playerDialog.getByRole("spinbutton", { name: "Hit points" }), "700"));
  const rammingDealt = playerDialog.getByRole("spinbutton", {
    name: "Ramming damage dealt multiplier",
  });
  await host.attemptsTo(enter(rammingDealt, "-1"));
  expect(applyPlayer).toBeDisabled();
  await host.attemptsTo(replace(rammingDealt, "1.5"));
  await host.attemptsTo(
    enter(
      playerDialog.getByRole("spinbutton", { name: "Ramming damage received multiplier" }),
      "0",
    ),
  );

  await host.attemptsTo(click(applyPlayer), press("Show owned tanks for Commander"));
  expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T1 Cunningham");
  await host.attemptsTo(chooseCustom);
  expect(screen.getByRole("combobox", { name: "Custom vehicle for Commander" })).toHaveValue(
    "T-34",
  );
}

async function upgradeWingmateTank(host: Host) {
  await host.attemptsTo(press("Customize tank for Wingmate"));
  const ownedDialog = await host.asks(loadoutFor("Wingmate"));
  expect(await ownedDialog.findByLabelText("Gun", { exact: true })).toHaveValue("801");
  expect(ownedDialog.getByRole("spinbutton", { name: "Hit points" })).toHaveValue(510);
  expect(ownedDialog.getByRole("spinbutton", { name: "UBR-354A rounds" })).toHaveValue(8);
  expect(ownedDialog.getByLabelText("Equipment slot 1")).toHaveValue("120");
  expect(ownedDialog.getByLabelText("Consumable slot 1")).toHaveValue("121");
  expect(
    ownedDialog.getByRole("slider", { name: "Commander perk efficiency (seat 1)" }),
  ).toHaveAttribute("aria-valuetext", "62%");
  expect(ownedDialog.getByText("Brothers in Arms")).toBeVisible();
  await host.attemptsTo(
    changeModule(ownedDialog, "Suspension", "Upgraded suspension"),
    changeModule(ownedDialog, "Turret", "Upgraded turret"),
  );
  expect(ownedDialog.getByRole("spinbutton", { name: "Hit points" })).toHaveValue(560);
  expect(ownedDialog.getByRole("spinbutton", { name: "UBR-350A rounds" })).toHaveValue(45);
  await host.attemptsTo(
    changeModule(ownedDialog, "Engine", "Upgraded engine"),
    click(ownedDialog.getByRole("button", { name: "Apply loadout" })),
  );
}

async function configureBot(host: Host) {
  await host.attemptsTo(press("Add bot"));
  expect(screen.getByRole("button", { name: "Add bot" })).toBeDisabled();
  expect(screen.getByText(/Up to 3 entrants/)).toBeVisible();
  const behavior = screen.getByRole("combobox", { name: "Behavior for Bot 1" });
  expect(behavior).toHaveDisplayValue("Stationary");
  await host.attemptsTo(select(behavior, "QuickyBaby"), openPicker("Vehicle for Bot 1"));
  expect(
    within(await screen.findByRole("listbox"))
      .getAllByRole("option")
      .map((option) => option.textContent),
  ).toEqual(["T-2", "T-34", "T-100"]);
  await host.attemptsTo(chooseTank("T-34"), press("Customize Bot 1"));

  const dialog = await host.asks(loadoutFor("Bot 1"));
  await host.attemptsTo(
    select(await dialog.findByLabelText("Equipment slot 1"), "Improved Hardening"),
  );
  await host.attemptsTo(select(dialog.getByLabelText("Consumable slot 1"), "Small Repair Kit"));
  const hp = dialog.getByRole("spinbutton", { name: "Hit points" });
  const commander = dialog.getByRole("slider", { name: "Commander perk efficiency (seat 1)" });
  const driver = dialog.getByRole("slider", { name: "Driver perk efficiency (seat 2)" });
  const ap = dialog.getByRole("spinbutton", { name: "UBR-354A rounds" });
  const he = dialog.getByRole("spinbutton", { name: "UOF-354M rounds" });
  const apply = dialog.getByRole("button", { name: "Apply loadout" });
  expect(hp).toHaveAttribute("placeholder", "510");
  expect(dialog.getByLabelText("Engine", { exact: true })).toHaveValue("901");
  await host.attemptsTo(changeModule(dialog, "Engine", "Upgraded engine"));
  expect(commander).toHaveAttribute("aria-valuetext", "100%");
  expect(driver).toHaveAttribute("aria-valuetext", "100%");
  expect(ap).toHaveValue(77);
  expect(he).toHaveValue(0);
  await host.attemptsTo(enter(hp, "650"));
  commander.focus();
  await host.attemptsTo(keys("{Home}{ArrowRight}"));
  expect(commander).toHaveAttribute("aria-valuetext", "1%");
  await host.attemptsTo(keys("{Home}"));
  expect(commander).toHaveAttribute("aria-valuetext", "0%");
  expect(driver).toHaveAttribute("aria-valuetext", "100%");
  await host.attemptsTo(replace(he, "1"));
  expect(dialog.getByText("78 / 77 rounds · over capacity")).toBeVisible();
  expect(apply).toBeDisabled();
  await host.attemptsTo(
    replace(ap, "25"),
    replace(he, "0"),
    click(dialog.getByRole("combobox", { name: "Commander perks (seat 1)" })),
    choose("Brothers in Arms"),
    click(apply),
    press("Customize Bot 1"),
  );

  const saved = await host.asks(loadoutFor("Bot 1"));
  expect(await saved.findByRole("spinbutton", { name: "Hit points" })).toHaveValue(650);
  expect(saved.getByRole("slider", { name: "Commander perk efficiency (seat 1)" })).toHaveAttribute(
    "aria-valuetext",
    "0%",
  );
  expect(saved.getByRole("spinbutton", { name: "UBR-354A rounds" })).toHaveValue(25);
  await host.attemptsTo(click(saved.getByRole("button", { name: "Cancel" })));
}

async function adjustBattleParameters(host: Host, duration: HTMLElement, parameters: HTMLElement) {
  const start = screen.getByRole("button", { name: "Start battle" });
  for (const value of ["6", "22", "11", "15.5"]) {
    await host.attemptsTo(replace(duration, value));
    expect(start).toBeDisabled();
  }
  await host.attemptsTo(replace(duration, "10"), click(parameters));
  const countdown = screen.getByRole("spinbutton", { name: "Countdown (seconds)" });
  expect(countdown).toHaveValue(10);
  const retention = screen.getByRole("spinbutton", { name: "Spotted retention (100 ms ticks)" });
  expect(retention).toHaveValue(100);
  await host.attemptsTo(clear(retention), paste("4294967296"));
  expect(start).toBeDisabled();
  await host.attemptsTo(clear(retention), paste("4294967295"), replace(countdown, "61"));
  expect(start).toBeEnabled();
  expect(screen.queryByRole("combobox", { name: "Hull physics model" })).not.toBeInTheDocument();
  const suspension = screen.getByRole("spinbutton", { name: "Suspension frequency (Hz)" });
  expect(suspension).toHaveValue(3);
  await host.attemptsTo(replace(suspension, "24"));
  const obstacleHeight = screen.getByRole("spinbutton", { name: /Maximum obstacle height/ });
  expect(obstacleHeight).toHaveValue(1);
  await host.attemptsTo(replace(obstacleHeight, "0.75"));
  const gravity = screen.getByRole("spinbutton", { name: "Gravity (m/s²)" });
  await host.attemptsTo(clear(gravity), paste("-42.125"), click(parameters));
  expect(parameters).toHaveAttribute("aria-expanded", "false");
}

function expectTrainingRequest({ posts, loadoutOptions }: TrainingRoster) {
  expect(posts).toHaveLength(2);
  expect(posts[1]?.body).toEqual({
    arena_type: 5,
    duration_seconds: 600,
    parameters: {
      countdown_seconds: 61,
      spotting_retention_ticks: 4_294_967_295,
      suspension_frequency_hz: 24,
      track_step_height_scale: 0.75,
      gravity_mps2: -42.125,
    },
    players: [
      {
        account_id: 123,
        team: 1,
        tactical_unit: 1,
        inventory_id: null,
        loadout: {
          vehicle: 81,
          equipment: [],
          consumables: [],
          crew_perks: [],
          modules: { Chassis: 602, Turret: 702, Gun: 802 },
          hit_points: 700,
          ramming_dealt_multiplier: 1.5,
          ramming_received_multiplier: 0,
        },
      },
      {
        account_id: 124,
        team: 1,
        tactical_unit: 1,
        inventory_id: 210,
        owned_overrides: {
          vehicle: 81,
          modules: {
            ...loadoutOptions.stock_modules,
            Chassis: 602,
            Turret: 702,
            Gun: 802,
            Engine: 902,
          },
          equipment: [120],
          consumables: [121],
          crew_perks: [[9], []],
          crew_perk_efficiency: [62, 100],
          ammunition: [[403, 45]],
        },
      },
    ],
    bots: [
      {
        team: 2,
        behavior: "connector",
        connector_id: quickyBabyConnector.id,
        loadout: {
          vehicle: 81,
          equipment: [120],
          consumables: [121],
          crew_perks: [[9], null],
          crew_perk_efficiency: [0, null],
          modules: { Engine: 902 },
          hit_points: 650,
          ammunition: [
            [401, 25],
            [402, 0],
          ],
        },
      },
    ],
  });
}

function expectTrainingTraces(telemetry: ReturnType<typeof captureTraces>, roster: TrainingRoster) {
  const { posts, loadoutTraces } = roster;
  const connectorRequest = telemetry.expectRequest(
    roster.connectorTrace,
    "web.admin.bot_connectors",
    "/api/admin/battles/bot-connectors",
    200,
  );
  expect(connectorRequest.parent?.attributes["output.bots.connector_count"]).toBe(1);
  telemetry.expectRequest(
    roster.optionsTrace,
    "web.admin.battle_options",
    "/api/admin/battles",
    200,
  );
  expect(loadoutTraces).toHaveLength(5);
  telemetry.expectRequest(
    roster.ownedTrace,
    "web.admin.owned_battle_loadout",
    "/api/admin/battles/players/{account}/vehicles/{inventory}",
    200,
  );
  for (const trace of loadoutTraces) {
    telemetry.expectRequest(
      trace,
      "web.admin.battle_loadout",
      "/api/admin/battles/vehicles/{vehicle}",
      200,
    );
  }
  telemetry.expectRequest(
    posts[0]?.trace ?? null,
    "web.admin.start_battle",
    "/api/admin/battles",
    409,
  );
  const { http, parent } = telemetry.expectRequest(
    posts[1]?.trace ?? null,
    "web.admin.start_battle",
    "/api/admin/battles",
    200,
  );
  const workflow = telemetry
    .spans()
    .find((span) => span.spanContext().spanId === parent?.parentSpanContext?.spanId);
  expect(workflow?.name).toBe("web.admin.launch_battle_setup");
  expect(http?.attributes["ddd.bounded_context.name"]).toBe("player_administration");
  expect(parent?.attributes).toMatchObject({
    "ddd.bounded_context.name": "player_administration",
    "input.arena_type_id": 5,
    "input.round_length.seconds": 600,
    "input.battle.parameters.count": 5,
    "input.players.count": 2,
    "input.players.custom_loadout_count": 1,
    "output.history_saved": true,
    "input.players.tactical_unit_member_count": 2,
    "input.players.owned_override_count": 1,
    "input.bots.count": 1,
    "input.bots.connector_count": 1,
    "output.battle.id": 7,
  });
}

it(
  "offers a newly connected bot on the next poll without refreshing the roster",
  { timeout: 10_000 },
  async () => {
    const telemetry = captureTraces();
    const traces = withLateConnector();
    const host = await visitBattles();
    await host.attemptsTo(press("Add bot"));
    const behavior = await host.asks(control("combobox", "Behavior for Bot 1"));
    expect(
      within(behavior)
        .getAllByRole("option")
        .map((option) => option.textContent),
    ).toEqual(["Stationary"]);

    expect(
      await within(behavior).findByRole("option", { name: "QuickyBaby" }, { timeout: 4500 }),
    ).toBeVisible();
    await host.attemptsTo(select(behavior, "QuickyBaby"));
    expect(behavior).toHaveDisplayValue("QuickyBaby");

    for (const [index, count] of [0, 1].entries()) {
      const { parent } = telemetry.expectRequest(
        traces[index],
        "web.admin.bot_connectors",
        "/api/admin/battles/bot-connectors",
        200,
      );
      expect(parent?.attributes["output.bots.connector_count"]).toBe(count);
    }
  },
);

it("highlights both rejected spotting ranges and launches after either one is corrected", async () => {
  const telemetry = captureTraces();
  const { library, proximity, traces, error } = withSpottingRanges();
  library.addSetup({
    arena_type: 5,
    duration_seconds: 600,
    parameters: { [proximity]: 200 },
    bots: [{ team: 2, behavior: "stationary", loadout: { vehicle: 81 } }],
    players: [
      {
        account_id: 123,
        name: "Commander",
        team: 1,
        inventory_id: null,
        loadout: { vehicle: 81 },
      },
    ],
  });
  const host = await visitBattles();
  const launch = await host.asks(control("button", "Start battle"));
  await waitFor(() => expect(launch).toBeEnabled());
  await host.attemptsTo(click(launch));
  const changed = await host.asks(control("spinbutton", "Proximity range"));
  const other = screen.getByRole("spinbutton", { name: "Near range" });
  for (const field of [changed, other]) {
    expect(field).toBeInvalid();
    expect(field).toHaveAccessibleDescription(error);
  }
  expect(launch).toBeDisabled();
  await host.attemptsTo(replace(changed, "50"));
  expect(other).toBeValid();
  await host.attemptsTo(click(launch));
  expect(await host.asks(message("Battle started."))).toBeVisible();
  expect(await host.asks(control("button", "Battle history (2)"))).toBeVisible();
  for (const [index, status] of [400, 200].entries()) {
    const { parent } = telemetry.expectRequest(
      traces[index] ?? null,
      "web.admin.start_battle",
      "/api/admin/battles",
      status,
    );
    const workflow = telemetry
      .spans()
      .find((span) => span.spanContext().spanId === parent?.parentSpanContext?.spanId);
    expect(workflow?.name).toBe("web.admin.launch_battle_setup");
  }
});

it("saves and launches restored owned, custom and bot ammunition without opening the editor", async () => {
  const telemetry = captureTraces();
  const expectedRounds = [[403, 45]];
  const previous = withPreviousLaunch();
  const { library, customTraces } = previous;
  library.addSetup({
    arena_type: 5,
    duration_seconds: 600,
    parameters: {},
    bots: [
      {
        team: 2,
        behavior: "connector",
        connector_name: quickyBabyConnector.name,
        loadout: { vehicle: 81, modules: { Gun: 802 }, ammunition: [[404, 2]] },
      },
      { team: 2, behavior: "stationary", loadout: { vehicle: 81 } },
    ],
    players: [
      {
        account_id: 123,
        name: "Commander",
        team: 1,
        inventory_id: 209,
        owned_overrides: {
          vehicle: 81,
          modules: { Turret: 702, Gun: 802 },
          ammunition: [[401, 12]],
        },
      },
      {
        account_id: 124,
        name: "Wingmate",
        team: 2,
        inventory_id: null,
        loadout: { vehicle: 81, modules: { Gun: 802 }, ammunition: [[403, 50]] },
      },
    ],
  });
  const host = await visitBattles();
  await host.attemptsTo(saveBattle("Updated loadout"));
  expect(await host.asks(message("Saved Updated loadout."))).toBeVisible();
  const saved = library.saves[0]?.body.setup;
  const expectedCustom = { vehicle: 81, modules: { Gun: 802 }, ammunition: expectedRounds };
  expect(saved?.players?.[0].owned_overrides?.ammunition).toEqual(expectedRounds);
  expect(saved?.players?.[1].loadout).toEqual(expectedCustom);
  expect(saved?.bots).toEqual([
    {
      team: 2,
      behavior: "connector",
      connector_name: quickyBabyConnector.name,
      loadout: expectedCustom,
    },
    { team: 2, behavior: "stationary", loadout: { vehicle: 81 } },
  ]);

  previous.setCatalogAvailable(false);
  await host.attemptsTo(startBattle);
  expect(await host.asks(message("Loadout catalog unavailable."))).toBeVisible();
  expect(previous.launch).toBeUndefined();
  expect(await host.asks(control("button", "Battle history (1)"))).toBeVisible();
  previous.setCatalogAvailable(true);
  await host.attemptsTo(startBattle);
  expect(
    await host.asks(message("Battle started. 1 of 2 players were sent to the arena.")),
  ).toBeVisible();
  expect(previous.launch).toHaveProperty("players.0.owned_overrides.ammunition", expectedRounds);
  expect(previous.launch).toHaveProperty("players.1.loadout", expectedCustom);
  expect(previous.launch).toHaveProperty("bots", [
    {
      team: 2,
      behavior: "connector",
      connector_id: quickyBabyConnector.id,
      loadout: expectedCustom,
    },
    { team: 2, behavior: "stationary", loadout: { vehicle: 81 } },
  ]);
  expect(await host.asks(control("button", "Battle history (2)"))).toBeVisible();
  expect(customTraces).toHaveLength(3);
  const workflows = [
    ["web.admin.capture_battle_setup", 200],
    ["web.admin.launch_battle_setup", 503],
    ["web.admin.launch_battle_setup", 200],
  ] as const;
  for (const [index, [workflow, status]] of workflows.entries()) {
    const { parent } = telemetry.expectRequest(
      customTraces[index],
      "web.admin.battle_loadout",
      "/api/admin/battles/vehicles/{vehicle}",
      status,
    );
    expect(parent?.attributes["input.vehicle_type"]).toBe(81);
    const root = telemetry
      .spans()
      .find((span) => span.spanContext().spanId === parent?.parentSpanContext?.spanId);
    expect(root?.name).toBe(workflow);
    if (status === 503) expect(root?.status.code).toBe(SpanStatusCode.ERROR);
  }
  const { parent } = telemetry.expectRequest(
    previous.launchTrace,
    "web.admin.start_battle",
    "/api/admin/battles",
    200,
  );
  expect(parent?.attributes).toMatchObject({
    "output.history_saved": true,
    "output.players.handoff_count": 1,
  });
  const save = telemetry.expectRequest(
    library.saves[0].trace,
    "web.admin.save_battle_setup",
    "/api/admin/battles/saved",
    201,
  );
  expect(save.parent?.parentSpanContext?.spanId).toBe(
    telemetry
      .spans()
      .find((span) => span.name === "web.admin.capture_battle_setup")
      ?.spanContext().spanId,
  );
  await host.attemptsTo(press("Customize tank for Commander"));
  const editor = await host.asks(loadoutFor("Commander"));
  expect(await editor.findByRole("spinbutton", { name: "UBR-350A rounds" })).toHaveValue(45);
}, 15_000);

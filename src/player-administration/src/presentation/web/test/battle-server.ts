import { http, HttpResponse } from "msw";
import { expect, onTestFinished } from "vite-plus/test";
import { httpServer } from "../../../../../server-runtime/src/infrastructure/web/test/setup";
import type { AdminBattleSetup } from "../../../battle_setup/application/battle-contracts";
import { withBattleLibrary } from "./battle-library";
import { origin, quickyBabyConnector, players } from "./dashboard";

const standardBattle = {
  maps: [{ id: 5, name: "Prokhorovka" }],
  limits: {
    max_entrants: 30,
    min_duration_seconds: 300,
    max_duration_seconds: 1800,
    duration_step_seconds: 60,
    default_duration_seconds: 900,
  },
};

export function withTrainingRoster() {
  const library = withBattleLibrary();
  const posts: { trace: string | null; body: AdminBattleSetup }[] = [];
  let connectorTrace: string | null = null;
  let optionsTrace: string | null = null;
  const loadoutTraces: (string | null)[] = [];
  let wingmateBusy = false;
  let ownedTrace: string | null = null;
  const stockAmmo = [
    { id: 401, name: "UBR-354A", default_count: 77 },
    { id: 402, name: "UOF-354M", default_count: 0 },
  ];
  const module = (id: number, name: string, weight: number, max_weight: number | null = null) => ({
    id,
    name,
    weight,
    max_weight,
  });
  const loadoutOptions = {
    equipment_slots: 3,
    consumable_slots: 3,
    equipment: [{ id: 120, name: "Improved Hardening" }],
    consumables: [{ id: 121, name: "Small Repair Kit" }],
    crew: [
      { name: "Commander", perks: [{ id: 9, name: "Brothers in Arms" }] },
      { name: "Driver", perks: [] },
    ],
    stock_hit_points: 450,
    ammunition_capacity: 77,
    ammunition: stockAmmo,
    hull_weight: 0,
    equipment_health_factors: { 120: [1.12, 1.1, 1.1] },
    consumable_health_factors: {},
    stock_modules: {
      Chassis: 601,
      Turret: 701,
      Gun: 801,
      Engine: 901,
      FuelTank: 1001,
      Radio: 1101,
    },
    modules: {
      Chassis: [
        module(601, "Stock suspension", 0, 500),
        module(602, "Upgraded suspension", 0, 600),
      ],
      Turret: [module(701, "Stock turret", 200), module(702, "Upgraded turret", 250)],
      Gun: [module(801, "Stock gun", 120), module(802, "Upgraded gun", 120)],
      Engine: [module(901, "Stock engine", 180), module(902, "Upgraded engine", 180)],
      FuelTank: [module(1001, "Stock fuel tank", 0)],
      Radio: [module(1101, "Stock radio", 0)],
    },
    weapons: [
      { turret: 701, gun: 801, hit_points: 450, ammunition_capacity: 77, ammunition: stockAmmo },
      {
        turret: 702,
        gun: 802,
        hit_points: 500,
        ammunition_capacity: 45,
        ammunition: [{ id: 403, name: "UBR-350A", default_count: 45 }],
      },
    ],
  };
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, ({ request }) => {
      optionsTrace = request.headers.get("traceparent");
      return HttpResponse.json({
        maps: [{ id: 5, name: "Prokhorovka · Standard Battle" }],
        limits: {
          max_entrants: 3,
          min_duration_seconds: 480,
          max_duration_seconds: 1200,
          duration_step_seconds: 120,
          default_duration_seconds: 960,
        },
        players: [
          {
            id: 123,
            name: "Commander",
            vehicles: [
              { id: 208, name: "FT", unavailable_reason: "Crew incomplete" },
              { id: 209, name: "T1 Cunningham" },
              { id: 211, name: "T-100" },
              { id: 212, name: "T-2" },
            ],
          },
          {
            id: 124,
            name: "Wingmate",
            unavailable_reason: wingmateBusy ? "In battle" : null,
            vehicles: [{ id: 210, name: "T-34" }],
          },
          { id: 125, name: "Scout", unavailable_reason: "In battle", vehicles: [] },
        ],
        observer_available: true,
        bot_connectors: [quickyBabyConnector],
        custom_vehicles: [
          { id: 82, key: "ussr:T-100", name: "T-100", tier: 10 },
          { id: 81, key: "ussr:R04_T-34", name: "T-34", tier: 5 },
          { id: 83, key: "ussr:T-2", name: "T-2", tier: 2 },
        ],
        parameters: [
          {
            key: "spotting_retention_ticks",
            label: "Spotted retention (100 ms ticks)",
            group: "Spotting",
            default: 100,
            min: 0,
            max: 4_294_967_295,
            integer: true,
          },
          {
            key: "track_step_height_scale",
            label: "Maximum obstacle height (multiple of track or wheel height)",
            group: "Hull physics",
            default: 1,
            min: 0,
            max: 3.4028234663852886e38,
            integer: false,
          },
          {
            key: "suspension_frequency_hz",
            label: "Suspension frequency (Hz)",
            group: "Hull physics",
            default: 3,
            min: 0,
            max: 3.4028234663852886e38,
            integer: false,
          },
          {
            key: "countdown_seconds",
            label: "Countdown (seconds)",
            group: "Round timing",
            default: 10,
            min: 0,
            max: 429_496_729,
            integer: true,
          },
          {
            key: "gravity_mps2",
            label: "Gravity (m/s²)",
            group: "Vehicle movement",
            default: 9.81,
            min: -30_198_988,
            max: 30_198_988,
            integer: false,
          },
        ],
      });
    }),
    http.get(`${origin}/battles/bot-connectors`, ({ request }) => {
      connectorTrace ??= request.headers.get("traceparent");
      return HttpResponse.json([quickyBabyConnector]);
    }),
    http.get(`${origin}/battles/vehicles/81`, ({ request }) => {
      loadoutTraces.push(request.headers.get("traceparent"));
      return HttpResponse.json(loadoutOptions);
    }),
    http.get(`${origin}/battles/players/124/vehicles/210`, ({ request }) => {
      ownedTrace = request.headers.get("traceparent");
      return HttpResponse.json({
        ...loadoutOptions,
        equipped_hit_points: 510,
        current: {
          vehicle: 81,
          modules: loadoutOptions.stock_modules,
          equipment: [120],
          consumables: [121],
          crew_perks: [[9], []],
          crew_perk_efficiency: [62, 100],
          ammunition: [
            [401, 8],
            [402, 6],
          ],
        },
      });
    }),
    http.post(`${origin}/battles`, async ({ request }) => {
      expect(request.headers.get("x-wot-admin")).toBe("1");
      const body = (await request.json()) as AdminBattleSetup;
      posts.push({ trace: request.headers.get("traceparent"), body });
      if (posts.length === 1) {
        wingmateBusy = true;
        return HttpResponse.json(
          { message: "A selected player is no longer available." },
          { status: 409 },
        );
      }
      return library.launch(body);
    }),
  );

  return {
    posts,
    loadoutOptions,
    loadoutTraces,
    get connectorTrace() {
      return connectorTrace;
    },
    get optionsTrace() {
      return optionsTrace;
    },
    get ownedTrace() {
      return ownedTrace;
    },
    releaseWingmate() {
      wingmateBusy = false;
    },
  };
}

export function withSpottingRanges() {
  const library = withBattleLibrary();
  const proximity = "spotting_proximity_metres";
  const near = "spotting_near_metres";
  const message = "Proximity spotting range must be less than near spotting range.";
  const parameter = (key: string, label: string, value: number) => ({
    key,
    label,
    default: value,
    group: "Spotting",
    min: 0,
    max: 1000,
    integer: false,
  });
  const traces: (string | null)[] = [];
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, () =>
      HttpResponse.json({
        ...standardBattle,
        players: [{ id: 123, name: "Commander", vehicles: [] }],
        custom_vehicles: [{ id: 81, name: "T-34" }],
        bot_connectors: [],
        parameters: [
          parameter(proximity, "Proximity range", 50),
          parameter(near, "Near range", 150),
        ],
        observer_available: false,
      }),
    ),
    http.get(`${origin}/battles/bot-connectors`, () => HttpResponse.json([])),
    http.post(`${origin}/battles`, async ({ request }) => {
      traces.push(request.headers.get("traceparent"));
      const body = (await request.json()) as AdminBattleSetup;
      if (body.parameters?.[proximity] === 200) {
        return HttpResponse.json(
          { message, errors: { [proximity]: message, [near]: message } },
          { status: 400 },
        );
      }
      return library.launch(body);
    }),
  );

  return { library, traces, proximity, error: message };
}

export function withPreviousLaunch() {
  const library = withBattleLibrary();
  const ammunition = [{ id: 403, name: "UBR-350A", default_count: 45 }];
  const catalog = {
    stock_modules: { Turret: 702, Gun: 801 },
    modules: {},
    weapons: [{ turret: 702, gun: 802, ammunition_capacity: 45, ammunition, hit_points: 500 }],
    crew: [],
  };
  const customTraces: (string | null)[] = [];
  let catalogAvailable = true;
  let launch: AdminBattleSetup | undefined;
  let launchTrace: string | null = null;
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, () =>
      HttpResponse.json({
        ...standardBattle,
        players: [
          { id: 123, name: "Commander", vehicles: [{ id: 209, name: "T-34" }] },
          { id: 124, name: "Wingmate", vehicles: [] },
        ],
        custom_vehicles: [{ id: 81, name: "T-34" }],
        bot_connectors: [quickyBabyConnector],
        parameters: [],
        observer_available: false,
      }),
    ),
    http.get(`${origin}/battles/bot-connectors`, () => HttpResponse.json([quickyBabyConnector])),
    http.get(`${origin}/battles/players/123/vehicles/209`, () =>
      HttpResponse.json({ ...catalog, current: { vehicle: 81, ammunition: [[403, 3]] } }),
    ),
    http.get(`${origin}/battles/vehicles/81`, ({ request }) => {
      customTraces.push(request.headers.get("traceparent"));
      return catalogAvailable
        ? HttpResponse.json(catalog)
        : HttpResponse.json({ message: "Loadout catalog unavailable." }, { status: 503 });
    }),
    http.post(`${origin}/battles`, async ({ request }) => {
      launch = (await request.json()) as AdminBattleSetup;
      launchTrace = request.headers.get("traceparent");
      return library.launch(launch, 1);
    }),
  );

  return {
    library,
    customTraces,
    get launch() {
      return launch;
    },
    get launchTrace() {
      return launchTrace;
    },
    setCatalogAvailable(available: boolean) {
      catalogAvailable = available;
    },
  };
}

function emptyRoster(connectors: (typeof quickyBabyConnector)[] = []) {
  return http.get(`${origin}/battles`, () =>
    HttpResponse.json({
      ...standardBattle,
      parameters: [],
      players: [],
      bot_connectors: connectors,
      custom_vehicles: [{ id: 81, name: "T-34" }],
      observer_available: false,
    }),
  );
}

export function withBotOnlyBattle(
  firstConflict = "Bot 2's connector is disconnected or at capacity.",
) {
  const library = withBattleLibrary();
  const posts: { trace: string | null; body: AdminBattleSetup }[] = [];
  httpServer.use(
    players(),
    emptyRoster([quickyBabyConnector]),
    http.get(`${origin}/battles/bot-connectors`, () => HttpResponse.json([quickyBabyConnector])),
    http.post(`${origin}/battles`, async ({ request }) => {
      const body = (await request.json()) as AdminBattleSetup;
      posts.push({ trace: request.headers.get("traceparent"), body });
      if (posts.length === 1) {
        return HttpResponse.json({ message: firstConflict }, { status: 409 });
      }
      return library.launch(body);
    }),
  );
  return posts;
}

export function withLateConnector() {
  withBattleLibrary();
  const traces: (string | null)[] = [];
  httpServer.use(
    players(),
    emptyRoster(),
    http.get(`${origin}/battles/bot-connectors`, ({ request }) => {
      traces.push(request.headers.get("traceparent"));
      return HttpResponse.json(traces.length === 1 ? [] : [quickyBabyConnector]);
    }),
  );
  return traces;
}

export function withSavedBattles() {
  const library = withBattleLibrary();
  let commanderOnline = true;
  const reconnected = { id: "abcdef0123456789abcdef0123456789", name: "QuickyBaby" };
  let connectorOptions = [quickyBabyConnector];
  let pendingReconnect: Promise<void> | undefined;
  let finishReconnect: (() => void) | undefined;
  onTestFinished(() => finishReconnect?.());
  let reject = true;
  const posts: AdminBattleSetup[] = [];
  const launchTraces: (string | null)[] = [];
  const gameplay = (key: string, label: string, defaultValue: number, control = "switch") => ({
    key,
    label,
    group: "Gameplay",
    default: defaultValue,
    control,
    min: 0,
    max: 1,
    integer: control !== "number",
  });
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, () =>
      HttpResponse.json({
        ...standardBattle,
        parameters: [
          {
            ...gameplay("spotting_system", "Spotting system", 0, "select"),
            options: [
              { value: 0, label: "Arcade", disabled: false },
              { value: 1, label: "Everyone visible", disabled: false },
              { value: 2, label: "Fog of war (not implemented)", disabled: true },
            ],
          },
          { ...gameplay("horsepower_multiplier", "Horsepower multiplier", 1, "number"), max: 100 },
          {
            ...gameplay(
              "hull_rotation_speed_multiplier",
              "Hull rotation speed multiplier",
              1,
              "number",
            ),
            max: 3.4028234663852886e38,
          },
          {
            ...gameplay(
              "turret_rotation_speed_multiplier",
              "Turret rotation speed multiplier",
              1,
              "number",
            ),
            max: 3.4028234663852886e38,
          },
          {
            ...gameplay("reload_time_multiplier", "Reload time multiplier", 1, "number"),
            max: 3.4028234663852886e38,
          },
          {
            ...gameplay("shell_velocity_multiplier", "Shell velocity multiplier", 1, "number"),
            max: 3.4028234663852886e38,
          },
          gameplay("speed_limit_enabled", "Vehicle speed limit", 1),
          gameplay("unlimited_ammo", "Unlimited ammo", 0),
          gameplay("max_hp", "Max HP", 0),
          gameplay("regeneration", "Regeneration", 0),
          {
            ...gameplay("regeneration_delay_seconds", "Regeneration delay (seconds)", 10, "number"),
            max: 429496729,
            integer: true,
          },
          {
            ...gameplay("weight_multiplier", "Weight multiplier", 1, "number"),
            min: 0.01,
            max: 100,
          },
          gameplay("global_chat_enabled", "Allow chat with the enemy team", 1),
          gameplay("friendly_fire", "Friendly fire", 0),
          {
            ...gameplay("auto_flip_enabled", "Automatically right immobilized vehicles", 1),
            group: "Hull physics",
          },
          gameplay("combat_rng", "Combat RNG", 1),
          gameplay("disable_module_damage", "Disable module damage", 0),
          {
            key: "ramming_damage_per_kilojoule",
            label: "Ramming damage (HP per kJ)",
            group: "Ramming",
            min: 0,
            max: 3.4028234663852886e38,
            default: 0.1,
            control: "number",
            integer: false,
          },
          {
            key: "countdown",
            label: "Countdown",
            group: "Timing",
            min: 0,
            max: 60,
            default: 10,
            integer: true,
          },
        ],
        players: commanderOnline
          ? [{ id: 123, name: "Commander", vehicles: [{ id: 209, name: "T-34" }] }]
          : [],
        bot_connectors: connectorOptions,
        custom_vehicles: [{ id: 81, name: "T-34" }],
        observer_available: false,
      }),
    ),
    http.get(`${origin}/battles/bot-connectors`, async () => {
      await pendingReconnect;
      return HttpResponse.json(connectorOptions);
    }),
    http.get(`${origin}/battles/vehicles/81`, () =>
      HttpResponse.json({
        equipment_slots: 3,
        equipment: [{ id: 120, name: "Hardening" }],
      }),
    ),
    http.get(`${origin}/battles/players/123/vehicles/209`, () =>
      HttpResponse.json({ stock_modules: {}, weapons: [], current: { vehicle: 81 } }),
    ),
    http.post(`${origin}/battles`, async ({ request }) => {
      launchTraces.push(request.headers.get("traceparent"));
      const body = (await request.json()) as AdminBattleSetup;
      posts.push(body);
      return reject
        ? HttpResponse.json({ message: "Launch refused" }, { status: 409 })
        : library.launch(body);
    }),
  );

  return {
    library,
    posts,
    launchTraces,
    reconnected,
    setCommanderOnline(online: boolean) {
      commanderOnline = online;
    },
    acceptLaunches() {
      reject = false;
    },
    disconnectBot() {
      pendingReconnect = new Promise<void>((resolve) => {
        finishReconnect = resolve;
      });
      connectorOptions = [{ id: "11111111111111111111111111111111", name: "Other connector" }];
    },
    reconnectBot() {
      connectorOptions = [...connectorOptions, reconnected];
      finishReconnect?.();
    },
  };
}

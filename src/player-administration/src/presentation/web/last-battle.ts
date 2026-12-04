import type { Context } from "@opentelemetry/api";
import {
  webOperation,
  WebFailure,
} from "../../../../shared-infrastructure/src/infrastructure/web/telemetry";
import type {
  AdminBattleSetup,
  BattleOptions,
  BotConnectorChoice,
  CustomBattleLoadout,
} from "../../application/admin-contracts";
import { getBattleLoadout } from "../../infrastructure/admin-api";

export const lastBattleKey = "wot.admin.last-battle.v1";
export type SavedPlayer = AdminBattleSetup["players"][number] & {
  name: string;
  unselected?: boolean;
};
export type BattleBotDraft = AdminBattleSetup["bots"][number] & { connector_name?: string };

type LastBattle = Omit<AdminBattleSetup, "players" | "parameters" | "bots"> & {
  bots: Omit<BattleBotDraft, "connector_id">[];
  parameters: Record<string, number>;
  players?: SavedPlayer[];
};

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function integer(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function numbers(value: unknown): value is number[] {
  return Array.isArray(value) && value.every(integer);
}

export const maxRammingMultiplier = 3.4028234663852886e38;

export function validRammingMultiplier(value: unknown): value is number {
  return typeof value === "number" && value >= 0 && value <= maxRammingMultiplier;
}

function loadout(value: unknown): value is CustomBattleLoadout {
  return (
    record(value) &&
    integer(value.vehicle) &&
    (value.equipment == null || numbers(value.equipment)) &&
    (value.consumables == null || numbers(value.consumables)) &&
    (value.hit_points === undefined || integer(value.hit_points)) &&
    (value.ramming_dealt_multiplier === undefined ||
      validRammingMultiplier(value.ramming_dealt_multiplier)) &&
    (value.ramming_received_multiplier === undefined ||
      validRammingMultiplier(value.ramming_received_multiplier)) &&
    (value.modules === undefined ||
      (record(value.modules) && Object.values(value.modules).every(integer))) &&
    (value.crew_perks === undefined ||
      (Array.isArray(value.crew_perks) &&
        value.crew_perks.every((seat) => seat === null || numbers(seat)))) &&
    (value.crew_perk_efficiency === undefined ||
      (Array.isArray(value.crew_perk_efficiency) &&
        value.crew_perk_efficiency.every((seat) => seat === null || integer(seat)))) &&
    (value.ammunition === undefined ||
      (Array.isArray(value.ammunition) &&
        value.ammunition.every((pair) => numbers(pair) && pair.length === 2)))
  );
}

type StoredBot = Omit<BattleBotDraft, "behavior"> & {
  behavior?: BattleBotDraft["behavior"] | "quickybaby";
};

type StoredBattle = Omit<LastBattle, "bots"> & { bots: StoredBot[] };

function decode(parsed: unknown, maxEntrants: number): StoredBattle | undefined {
  if (!record(parsed)) return;
  const { dummies: legacyBots, ...setup } = parsed;
  const data: Record<string, unknown> = { ...setup, bots: setup.bots ?? legacyBots };
  if (
    !integer(data.arena_type) ||
    !integer(data.duration_seconds) ||
    !record(data.parameters) ||
    !Object.values(data.parameters).every(Number.isFinite) ||
    !Array.isArray(data.bots) ||
    data.bots.length > maxEntrants ||
    (data.players !== undefined &&
      (!Array.isArray(data.players) ||
        data.players.length + data.bots.length > maxEntrants ||
        !data.players.every(
          (player) =>
            record(player) &&
            integer(player.account_id) &&
            typeof player.name === "string" &&
            (player.team === 1 || player.team === 2) &&
            (player.tactical_unit === undefined ||
              (integer(player.tactical_unit) &&
                player.tactical_unit > 0 &&
                player.tactical_unit <= 255)) &&
            (player.inventory_id === null || integer(player.inventory_id)) &&
            (player.loadout === undefined || loadout(player.loadout)) &&
            (player.owned_overrides === undefined || loadout(player.owned_overrides)),
        ))) ||
    !data.bots.every(
      (bot) =>
        record(bot) &&
        (bot.team === 1 || bot.team === 2) &&
        (bot.connector_id === undefined || typeof bot.connector_id === "string") &&
        (bot.connector_name === undefined || typeof bot.connector_name === "string") &&
        (bot.behavior === undefined ||
          bot.behavior === "stationary" ||
          bot.behavior === "quickybaby" ||
          (bot.behavior === "connector" &&
            (Boolean(bot.connector_name) || typeof bot.connector_id === "string"))) &&
        loadout(bot.loadout),
    )
  )
    return;
  return data as StoredBattle;
}

export type BattleEntry = { name: string; mapName: string; setup: LastBattle };
export type Collection = "saved" | "history";
const storageKey = (collection: Collection) => `wot.admin.battles.${collection}.v1`;

export function battleEntries(collection: Collection): BattleEntry[] {
  try {
    const rows: unknown = JSON.parse(localStorage.getItem(storageKey(collection)) ?? "[]");
    if (!Array.isArray(rows)) return [];
    return rows.filter(
      (row) =>
        record(row) &&
        typeof row.name === "string" &&
        typeof row.mapName === "string" &&
        decode(row.setup, Number.MAX_SAFE_INTEGER),
    );
  } catch {
    return [];
  }
}

export function findBotConnector(
  { behavior, connector_id, connector_name }: BattleBotDraft,
  choices: BotConnectorChoice[],
) {
  if (behavior === "connector") {
    return choices.find(({ id, name }) =>
      connector_name ? name === connector_name : id === connector_id,
    );
  }
}

export function storeEntry(collection: Collection, entry: BattleEntry, workflow?: Context) {
  return webOperation(
    "player_administration",
    collection === "saved" ? "web.admin.save_battle_setup" : "web.admin.record_battle_start",
    {
      "input.players.count": entry.setup.players?.length ?? 0,
      "input.bots.count": entry.setup.bots.length,
      "input.arena_type_id": entry.setup.arena_type,
    },
    async () => {
      const write = () => {
        const rows = battleEntries(collection);
        if (
          collection === "saved" &&
          rows.some((row) => row.name.toLowerCase() === entry.name.toLowerCase())
        ) {
          throw new WebFailure(
            "A setup with this name already exists. Choose another name.",
            "conflict",
          );
        }
        rows.unshift(entry);
        localStorage.setItem(
          storageKey(collection),
          JSON.stringify(collection === "history" ? rows.slice(0, 30) : rows),
        );
      };
      if (navigator.locks) await navigator.locks.request(storageKey(collection), write);
      else write();
    },
    workflow,
  );
}

export async function restoreLastBattle(
  options: BattleOptions,
  signal: AbortSignal,
  entry?: BattleEntry,
  workflow?: Context,
) {
  let parsed: unknown = entry?.setup ?? battleEntries("history")[0]?.setup;
  if (!parsed) {
    try {
      parsed = JSON.parse(localStorage.getItem(lastBattleKey) ?? "null");
    } catch {
      return;
    }
  }
  const saved = decode(parsed, options.limits.max_entrants);
  if (!saved) return;
  const warnings: string[] = [];
  const map = options.maps.some((choice) => choice.id === saved.arena_type)
    ? saved.arena_type
    : ("" as const);
  if (map === "") warnings.push("Select a map. The saved map is unavailable.");
  if (saved.parameters.unlimited_life === 1) {
    warnings.push(
      "Review Max HP and Regeneration. They replace Unlimited life in your saved setup.",
    );
  }
  const parameters: Record<string, string> = {};
  for (const definition of options.parameters) {
    const value = saved.parameters[definition.key];
    if (value === undefined) continue;
    if (
      value < definition.min ||
      value > definition.max ||
      (definition.integer && !Number.isInteger(value))
    ) {
      warnings.push(`Review ${definition.label}. Its saved value is outside the current range.`);
    } else {
      parameters[definition.key] = String(value);
    }
  }
  const catalogs = new Map<number, ReturnType<typeof getBattleLoadout>>();
  const bots = await Promise.all(
    saved.bots.map(async ({ behavior: savedBehavior = "stationary", ...savedBot }, index) => {
      const behavior = savedBehavior === "quickybaby" ? "connector" : savedBehavior;
      const bot = { ...savedBot, behavior };
      const connector = findBotConnector(bot, options.bot_connectors);
      const { loadout } = bot;
      const draft = { ...bot, connector_name: connector?.name ?? bot.connector_name };
      const name = `Bot ${index + 1}`;
      if (!options.custom_vehicles.some((choice) => choice.id === loadout.vehicle)) {
        warnings.push(`${name}: select a vehicle. The saved vehicle is unavailable.`);
        return { ...draft, loadout: { vehicle: 0 } };
      }
      if (loadout.equipment?.some(Boolean) || loadout.consumables?.some(Boolean)) {
        let request = catalogs.get(loadout.vehicle);
        if (!request) {
          request = getBattleLoadout(loadout.vehicle, signal, workflow);
          catalogs.set(loadout.vehicle, request);
        }
        try {
          const catalog = await request;
          for (const kind of ["equipment", "consumables"] as const) {
            const items = loadout[kind];
            if (!items) continue;
            const slots = kind === "equipment" ? catalog.equipment_slots : catalog.consumable_slots;
            const current = items
              .slice(0, slots)
              .map((id) => (catalog[kind].some((choice) => choice.id === id) ? id : 0));
            if (items.some((id, i) => id !== 0 && id !== current[i])) {
              warnings.push(`${name}: review ${kind}. A saved selection is unavailable.`);
            }
            draft.loadout = { ...draft.loadout, [kind]: current };
          }
        } catch {
          warnings.push(`${name}: could not verify saved equipment and consumables.`);
        }
      }
      return draft;
    }),
  );
  return {
    map,
    duration: String(saved.duration_seconds / 60),
    parameters,
    players: saved.players ?? [],
    bots,
    warnings,
  };
}

import type {
  AdminBattleSetup,
  BattleOptions,
  BotConnectorChoice,
  CustomBattleLoadout,
} from "../../application/admin-contracts";
import { getBattleLoadout } from "../../infrastructure/admin-api";

export const lastBattleKey = "wot.admin.last-battle.v1";
export type BattleBotDraft = AdminBattleSetup["bots"][number] & { connector_name?: string };

type LastBattle = Omit<AdminBattleSetup, "players" | "parameters" | "bots"> & {
  bots: Omit<BattleBotDraft, "connector_id">[];
  parameters: Record<string, number>;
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

function read(maxEntrants: number): StoredBattle | undefined {
  try {
    const raw = localStorage.getItem(lastBattleKey);
    if (!raw) return;
    const parsed = JSON.parse(raw) as unknown;
    if (!record(parsed)) return;
    const { dummies: legacyBots, ...setup } = parsed;
    const data: Record<string, unknown> = { ...setup, bots: setup.bots ?? legacyBots };
    if (
      !integer(data.arena_type) ||
      !integer(data.duration_seconds) ||
      !record(data.parameters) ||
      !Object.values(data.parameters).every(Number.isFinite) ||
      !Array.isArray(data.bots) ||
      data.bots.length >= maxEntrants ||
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
  } catch {
    return undefined;
  }
}

export function saveLastBattle(setup: LastBattle) {
  try {
    localStorage.setItem(lastBattleKey, JSON.stringify(setup));
    return true;
  } catch {
    return false;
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

export async function restoreLastBattle(options: BattleOptions, signal: AbortSignal) {
  const saved = read(options.limits.max_entrants);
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
          request = getBattleLoadout(loadout.vehicle, signal);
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
            loadout[kind] = current;
          }
        } catch {
          warnings.push(`${name}: could not verify saved equipment and consumables.`);
        }
      }
      return draft;
    }),
  );
  return { map, duration: String(saved.duration_seconds / 60), parameters, bots, warnings };
}

import type {
  BattleBotDraft,
  BattleOptions,
  CustomBattleLoadoutOptions,
  SavedBattleSetup,
} from "./battle-contracts";

export async function restoreBattle(
  options: BattleOptions,
  saved: SavedBattleSetup,
  getLoadout: (vehicle: number) => Promise<CustomBattleLoadoutOptions>,
) {
  if (saved.players.length + saved.bots.length > options.limits.max_entrants) {
    throw new Error("This setup exceeds the current battle limits.");
  }
  const warnings: string[] = [];
  const map = options.maps.some((choice) => choice.id === saved.arena_type)
    ? saved.arena_type
    : ("" as const);
  if (map === "") warnings.push("Select a map. The saved map is unavailable.");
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
  const catalogs = new Map<number, Promise<CustomBattleLoadoutOptions>>();
  const bots: BattleBotDraft[] = [];
  for (const [index, bot] of saved.bots.entries()) {
    const { loadout } = bot;
    const draft = { ...bot };
    const name = `Bot ${index + 1}`;
    if (
      loadout.vehicle &&
      !options.custom_vehicles.some((choice) => choice.id === loadout.vehicle)
    ) {
      warnings.push(`${name}: select a vehicle. The saved vehicle is unavailable.`);
      bots.push({ ...bot, loadout: { vehicle: 0 } });
      continue;
    }
    if (loadout.equipment?.some(Boolean) || loadout.consumables?.some(Boolean)) {
      let request = catalogs.get(loadout.vehicle);
      if (!request) {
        request = getLoadout(loadout.vehicle);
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
    bots.push(draft);
  }
  return {
    map,
    duration: String(saved.duration_seconds / 60),
    parameters,
    players: saved.players,
    bots,
    warnings,
  };
}

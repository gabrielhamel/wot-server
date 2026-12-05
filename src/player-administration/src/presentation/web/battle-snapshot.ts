import type { Context } from "@opentelemetry/api";
import type { BattleOptions, CustomBattleLoadoutOptions } from "../../application/admin-contracts";
import { getOwnedBattleLoadout } from "../../infrastructure/admin-api";
import type { PlayerDraft } from "./battle-player-seat";
import type { SavedPlayer } from "./last-battle";

function ownedConfiguration(
  catalog: CustomBattleLoadoutOptions,
  edits: SavedPlayer["owned_overrides"],
) {
  const base = catalog.current;
  if (!base) throw new Error("The current garage configuration could not be read.");
  const modules = { ...catalog.stock_modules, ...base.modules, ...edits?.modules };
  const weapon = catalog.weapons.find(
    (choice) => choice.turret === modules.Turret && choice.gun === modules.Gun,
  );
  let ammunition = base.ammunition;
  if (
    weapon &&
    ammunition &&
    (ammunition.some(([id]) => !weapon.ammunition.some((shell) => shell.id === id)) ||
      ammunition.reduce((sum, [, count]) => sum + count, 0) > weapon.ammunition_capacity)
  ) {
    ammunition = weapon.ammunition.map((shell) => [shell.id, shell.default_count]);
  }
  return {
    vehicle: base.vehicle,
    modules,
    equipment: edits?.equipment ?? base.equipment,
    consumables: edits?.consumables ?? base.consumables,
    crew_perks: base.crew_perks?.map((value, slot) => edits?.crew_perks?.[slot] ?? value),
    crew_perk_efficiency: base.crew_perk_efficiency?.map(
      (value, slot) => edits?.crew_perk_efficiency?.[slot] ?? value,
    ),
    ammunition: edits?.ammunition ?? ammunition,
    hit_points: edits?.hit_points,
    ramming_dealt_multiplier: edits?.ramming_dealt_multiplier,
    ramming_received_multiplier: edits?.ramming_received_multiplier,
  };
}

export async function snapshotPlayer(
  player: PlayerDraft,
  options: BattleOptions,
  signal: AbortSignal,
  workflow: Context,
): Promise<SavedPlayer> {
  const available = options.players.find((choice) => choice.id === player.account_id);
  const seat = player.picker === "garage" ? player.garageSeat : player.catalogSeat;
  const result: SavedPlayer = {
    name: available?.name ?? player.name,
    account_id: player.account_id,
    team: player.team,
    tactical_unit: player.tactical_unit,
    inventory_id: null,
  };
  switch (seat.kind) {
    case "custom":
      return { ...result, loadout: seat.loadout };
    case "observer":
      return result;
    case "unselected":
      return { ...result, unselected: true };
    case "owned": {
      let configuration = player.ownedEdits[seat.inventoryId];
      const vehicle = available?.vehicles.find((choice) => choice.id === seat.inventoryId);
      if (available && !available.unavailable_reason && vehicle && !vehicle.unavailable_reason) {
        const catalog = await getOwnedBattleLoadout(
          player.account_id,
          seat.inventoryId,
          signal,
          workflow,
        );
        configuration = ownedConfiguration(catalog, configuration);
      }
      return { ...result, inventory_id: seat.inventoryId, owned_overrides: configuration };
    }
  }
}

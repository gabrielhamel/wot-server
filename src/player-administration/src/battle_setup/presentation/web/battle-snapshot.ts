import type { Context } from "@opentelemetry/api";
import type { BattleOptions, CustomBattleLoadoutOptions } from "../../application/battle-contracts";
import { resolveBattleWeapon } from "../../application/battle-weapon-loadout";
import { getOwnedBattleLoadout } from "../../infrastructure/battle-api";
import type { PlayerDraft } from "./battle-player-seat";
import type { SavedPlayer } from "../../infrastructure/last-battle";

function ownedConfiguration(
  catalog: CustomBattleLoadoutOptions,
  edits: SavedPlayer["owned_overrides"],
) {
  const base = catalog.current;
  if (!base) throw new Error("The current garage configuration could not be read.");
  const { modules, ammunition } = resolveBattleWeapon(catalog, edits);
  return {
    vehicle: base.vehicle,
    modules,
    equipment: edits?.equipment ?? base.equipment,
    consumables: edits?.consumables ?? base.consumables,
    crew_perks: base.crew_perks?.map((value, slot) => edits?.crew_perks?.[slot] ?? value),
    crew_perk_efficiency: base.crew_perk_efficiency?.map(
      (value, slot) => edits?.crew_perk_efficiency?.[slot] ?? value,
    ),
    ammunition,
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

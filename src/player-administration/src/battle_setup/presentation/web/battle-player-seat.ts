import type {
  AdminBattleSetup,
  BattleOptions,
  CustomBattleLoadout,
} from "../../application/battle-contracts";

import type { SavedPlayer } from "../../infrastructure/last-battle";

type Unselected = { kind: "unselected" };
type GarageSeat = Unselected | { kind: "observer" } | { kind: "owned"; inventoryId: number };
type CatalogSeat = Unselected | { kind: "custom"; loadout: CustomBattleLoadout };

export type PlayerDraft = {
  name: string;
  account_id: number;
  team: number;
  tactical_unit?: number;
  picker: "garage" | "catalog";
  garageSeat: GarageSeat;
  catalogSeat: CatalogSeat;
  ownedEdits: Record<number, CustomBattleLoadout>;
};

export const observerChoice = 0;

export function garageSeatFromChoice(id: number | undefined): GarageSeat {
  if (id === undefined) return { kind: "unselected" };
  return id === observerChoice ? { kind: "observer" } : { kind: "owned", inventoryId: id };
}

export function garageChoice(seat: GarageSeat): number | undefined {
  if (seat.kind === "owned") return seat.inventoryId;
  return seat.kind === "observer" ? observerChoice : undefined;
}

export function rosterBlockers(
  options: BattleOptions,
  players: PlayerDraft[],
  bots: AdminBattleSetup["bots"],
): string[] {
  const issues: string[] = [];
  if (!players.length) issues.push("Add a connected player.");
  if (players.length + bots.length > options.limits.max_entrants)
    issues.push(`Remove entrants to meet the limit of ${options.limits.max_entrants}.`);
  const combatTeams = new Set(bots.filter((bot) => bot.loadout.vehicle).map((bot) => bot.team));
  for (const player of players) {
    const available = options.players.find((choice) => choice.id === player.account_id);
    const reason = available ? available.unavailable_reason : "Offline";
    if (reason)
      issues.push(
        `Cannot start while ${player.name} is unavailable (${reason}). Refresh players when they return to the garage.`,
      );
    const seat = player.picker === "garage" ? player.garageSeat : player.catalogSeat;
    if (seat.kind === "unselected" || (seat.kind === "observer" && !options.observer_available)) {
      issues.push(`Select an available seat for ${player.name}.`);
    } else if (seat.kind === "owned" || seat.kind === "custom") {
      combatTeams.add(player.team);
      const choice =
        seat.kind === "owned"
          ? available?.vehicles.find((vehicle) => vehicle.id === seat.inventoryId)
          : options.custom_vehicles.find((vehicle) => vehicle.id === seat.loadout.vehicle);
      if (available && (!choice || ("unavailable_reason" in choice && choice.unavailable_reason))) {
        issues.push(`Select an available vehicle for ${player.name}.`);
      }
    }
  }
  for (const team of [1, 2]) {
    if (!combatTeams.has(team)) issues.push(`Assign a combat vehicle to Team ${team}.`);
  }
  return issues;
}

export function restorePlayer(player: SavedPlayer): PlayerDraft {
  return {
    account_id: player.account_id,
    name: player.name,
    team: player.team,
    tactical_unit: player.tactical_unit,
    picker: player.loadout ? "catalog" : "garage",
    garageSeat: garageSeatFromChoice(
      player.unselected || player.loadout ? undefined : (player.inventory_id ?? observerChoice),
    ),
    catalogSeat: player.loadout
      ? { kind: "custom", loadout: player.loadout }
      : { kind: "unselected" },
    ownedEdits:
      player.inventory_id && player.owned_overrides
        ? { [player.inventory_id]: player.owned_overrides }
        : {},
  };
}

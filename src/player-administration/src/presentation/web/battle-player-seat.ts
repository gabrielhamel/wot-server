import type {
  AdminBattleSetup,
  BattleOptions,
  CustomBattleLoadout,
} from "../../application/admin-contracts";

type Unselected = { kind: "unselected" };
type GarageSeat = Unselected | { kind: "observer" } | { kind: "owned"; inventoryId: number };
type CatalogSeat = Unselected | { kind: "custom"; loadout: CustomBattleLoadout };

export type PlayerDraft = {
  account_id: number;
  team: number;
  picker: "garage" | "catalog";
  garageSeat: GarageSeat;
  catalogSeat: CatalogSeat;
  ownedEdits: Record<number, CustomBattleLoadout>;
};

export const observerChoice = 0;

export function garageSeatFromChoice(id: number | "" | undefined): GarageSeat {
  if (id === undefined || id === "") return { kind: "unselected" };
  return id === observerChoice ? { kind: "observer" } : { kind: "owned", inventoryId: id };
}

export function garageChoice(seat: GarageSeat): number | "" {
  if (seat.kind === "owned") return seat.inventoryId;
  return seat.kind === "observer" ? observerChoice : "";
}

export function rosterForLaunch(
  options: BattleOptions,
  players: PlayerDraft[],
  bots: AdminBattleSetup["bots"],
): AdminBattleSetup["players"] | undefined {
  if (!players.length || players.length + bots.length > options.limits.max_entrants) return;

  const combatTeams = new Set(bots.map(({ team }) => team));
  const roster: AdminBattleSetup["players"] = [];
  for (const player of players) {
    const { account_id, team } = player;
    const available = options.players.find(({ id }) => id === account_id);
    if (!available || available.unavailable_reason) return;

    const seat = player.picker === "garage" ? player.garageSeat : player.catalogSeat;
    switch (seat.kind) {
      case "unselected":
        return;
      case "observer":
        if (!options.observer_available) return;
        roster.push({ account_id, team, inventory_id: null });
        break;
      case "owned":
        if (
          !available.vehicles.some(
            ({ id, unavailable_reason }) => id === seat.inventoryId && !unavailable_reason,
          )
        )
          return;
        roster.push({
          account_id,
          team,
          inventory_id: seat.inventoryId,
          owned_overrides: player.ownedEdits[seat.inventoryId],
        });
        combatTeams.add(team);
        break;
      case "custom":
        if (!options.custom_vehicles.some(({ id }) => id === seat.loadout.vehicle)) return;
        roster.push({ account_id, team, inventory_id: null, loadout: seat.loadout });
        combatTeams.add(team);
        break;
    }
  }
  if (combatTeams.has(1) && combatTeams.has(2)) return roster;
}

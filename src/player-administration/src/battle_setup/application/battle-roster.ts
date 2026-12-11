import type {
  BattleBotDraft,
  BattleOptions,
  BotConnectorChoice,
  CustomBattleLoadout,
  CustomBattleLoadoutOptions,
  PlayerDraft,
  SavedPlayer,
} from "./battle-contracts";
import { resolveBattleWeapon } from "./battle-weapon-loadout";

type LoadoutCatalogs = {
  owned: (account: number, inventory: number) => Promise<CustomBattleLoadoutOptions>;
  custom: (vehicle: number) => Promise<CustomBattleLoadoutOptions>;
};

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

async function snapshotPlayer(
  player: PlayerDraft,
  options: BattleOptions,
  ownedCatalog: LoadoutCatalogs["owned"],
  prepareCustom: (loadout: CustomBattleLoadout) => Promise<CustomBattleLoadout>,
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
      return { ...result, loadout: await prepareCustom(seat.loadout) };
    case "observer":
      return result;
    case "unselected":
      return { ...result, unselected: true };
    case "owned": {
      let configuration = player.ownedEdits[seat.inventoryId];
      const vehicle = available?.vehicles.find((choice) => choice.id === seat.inventoryId);
      if (available && !available.unavailable_reason && vehicle && !vehicle.unavailable_reason) {
        const catalog = await ownedCatalog(player.account_id, seat.inventoryId);
        configuration = ownedConfiguration(catalog, configuration);
      }
      return { ...result, inventory_id: seat.inventoryId, owned_overrides: configuration };
    }
  }
}

export async function prepareBattleRoster(
  options: BattleOptions,
  players: PlayerDraft[],
  bots: (BattleBotDraft & { connector?: BotConnectorChoice })[],
  catalogs: LoadoutCatalogs,
) {
  const vehicles = new Map<number, CustomBattleLoadoutOptions>();
  async function prepareCustom(loadout: CustomBattleLoadout): Promise<CustomBattleLoadout> {
    if (
      !loadout.ammunition?.length ||
      !options.custom_vehicles.some(({ id }) => id === loadout.vehicle)
    )
      return loadout;

    let catalog = vehicles.get(loadout.vehicle);
    if (!catalog) {
      catalog = await catalogs.custom(loadout.vehicle);
      vehicles.set(loadout.vehicle, catalog);
    }
    const { ammunition } = resolveBattleWeapon(catalog, loadout);
    return { ...loadout, ammunition };
  }

  const playerSeats = [];
  for (const player of players) {
    playerSeats.push(await snapshotPlayer(player, options, catalogs.owned, prepareCustom));
  }
  const botSeats = [];
  for (const { team, behavior, connector, connector_name, connector_id, loadout } of bots) {
    botSeats.push({
      team,
      behavior,
      connector_name: connector?.name ?? connector_name,
      connector_id: connector || connector_name ? undefined : connector_id,
      loadout: await prepareCustom(loadout),
    });
  }
  return { players: playerSeats, bots: botSeats };
}

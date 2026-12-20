import type { Context } from "@opentelemetry/api";
import { webOperation } from "../../../../shared-infrastructure/src/infrastructure/web/telemetry";
import { adminRequest, owner } from "../../infrastructure/admin-request";
import type {
  AdminBattleSetup,
  BattleCollection,
  BattleOptions,
  BattlePage,
  BotConnectorChoice,
  CustomBattleLoadoutOptions,
  SavedBattleSetup,
} from "../application/battle-contracts";

export function listBattleSetups(
  collection: BattleCollection,
  page: number,
  signal: AbortSignal,
  workflow?: Context,
) {
  const route = `/battles/${collection}`;
  return webOperation(
    owner,
    "web.admin.list_battle_setups",
    { "input.collection": collection, "input.page": page },
    async (parent, span) => {
      const result = await adminRequest<BattlePage>(parent, route, {
        path: `${route}?page=${page}`,
        signal,
      });
      span.setAttribute("output.setups.count", result.data.length);
      span.setAttribute("output.setups.total", result.total);
      return result;
    },
    workflow,
  );
}

export function getBattleSetup(
  collection: BattleCollection,
  id: string,
  signal: AbortSignal,
  workflow: Context,
) {
  const route = `/battles/${collection}`;
  return webOperation(
    owner,
    "web.admin.get_battle_setup",
    { "input.collection": collection, "input.setup.id": id },
    async (parent, span) => {
      const setup = await adminRequest<SavedBattleSetup>(parent, `${route}/{id}`, {
        path: `${route}/${encodeURIComponent(id)}`,
        signal,
      });
      span.setAttribute("output.players.count", setup.players.length);
      span.setAttribute("output.bots.count", setup.bots.length);
      return setup;
    },
    workflow,
  );
}

export function saveBattleSetup(
  name: string,
  mapName: string,
  setup: SavedBattleSetup,
  workflow: Context,
) {
  return webOperation(
    owner,
    "web.admin.save_battle_setup",
    {
      "input.arena_type_id": setup.arena_type,
      "input.players.count": setup.players.length,
      "input.bots.count": setup.bots.length,
    },
    async (parent, span) => {
      const result = await adminRequest<{ id: string }>(parent, "/battles/saved", {
        body: { name, map_name: mapName, setup },
      });
      span.setAttribute("output.setup.id", result.id);
    },
    workflow,
  );
}

export function getBattleOptions(signal: AbortSignal, workflow?: Context) {
  return webOperation(
    owner,
    "web.admin.battle_options",
    {},
    async (parent, span) => {
      const options = await adminRequest<BattleOptions>(parent, "/battles", { signal });
      span.setAttribute("output.maps.count", options.maps.length);
      span.setAttribute("output.players.count", options.players.length);
      return options;
    },
    workflow,
  );
}

export function getBotConnectors(signal: AbortSignal) {
  return webOperation(owner, "web.admin.bot_connectors", {}, async (parent, span) => {
    const connectors = await adminRequest<BotConnectorChoice[]>(parent, "/battles/bot-connectors", {
      signal,
    });
    span.setAttribute("output.bots.connector_count", connectors.length);
    return connectors;
  });
}

export function getBattleLoadout(vehicle: number, signal: AbortSignal, workflow?: Context) {
  return webOperation(
    owner,
    "web.admin.battle_loadout",
    { "input.vehicle_type": vehicle },
    (parent) =>
      adminRequest<CustomBattleLoadoutOptions>(parent, "/battles/vehicles/{vehicle}", {
        path: `/battles/vehicles/${vehicle}`,
        signal,
      }),
    workflow,
  );
}

export function getOwnedBattleLoadout(
  account: number,
  inventory: number,
  signal: AbortSignal,
  workflow?: Context,
) {
  return webOperation(
    owner,
    "web.admin.owned_battle_loadout",
    { "user.id": account, "input.inventory_id": inventory },
    (parent) =>
      adminRequest<CustomBattleLoadoutOptions>(
        parent,
        "/battles/players/{account}/vehicles/{inventory}",
        {
          path: `/battles/players/${account}/vehicles/${inventory}`,
          signal,
        },
      ),
    workflow,
  );
}

export function startBattle(body: AdminBattleSetup, workflow?: Context) {
  return webOperation(
    owner,
    "web.admin.start_battle",
    {
      "input.arena_type_id": body.arena_type,
      "input.round_length.seconds": body.duration_seconds,
      "input.players.count": body.players.length,
      "input.bots.count": body.bots.length,
      "input.bots.connector_count": body.bots.filter(({ behavior }) => behavior === "connector")
        .length,
      "input.players.custom_loadout_count": body.players.filter(({ loadout }) => loadout).length,
      "input.players.tactical_unit_member_count": body.players.filter(
        ({ tactical_unit }) => tactical_unit !== undefined,
      ).length,
      "input.players.owned_override_count": body.players.filter(
        ({ owned_overrides }) => owned_overrides,
      ).length,
      "input.battle.parameters.count": Object.keys(body.parameters ?? {}).length,
    },
    async (parent, span) => {
      const result = await adminRequest<{
        battle_id: number;
        players_handed_off: number;
        history_saved: boolean;
      }>(parent, "/battles", { body });
      span.setAttribute("output.battle.id", result.battle_id);
      span.setAttribute("output.players.handoff_count", result.players_handed_off);
      span.setAttribute("output.history_saved", result.history_saved);
      return result;
    },
    workflow,
  );
}

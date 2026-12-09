import type { Context } from "@opentelemetry/api";
import { webOperation } from "../../../../shared-infrastructure/src/infrastructure/web/telemetry";
import { adminRequest, owner } from "../../infrastructure/admin-request";
import type {
  AdminBattleSetup,
  BattleOptions,
  BotConnectorChoice,
  CustomBattleLoadoutOptions,
} from "../application/battle-contracts";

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
      const result = await adminRequest<{ battle_id: number; players_handed_off: number }>(
        parent,
        "/battles",
        { body },
      );
      span.setAttribute("output.battle.id", result.battle_id);
      span.setAttribute("output.players.handoff_count", result.players_handed_off);
      return result;
    },
    workflow,
  );
}

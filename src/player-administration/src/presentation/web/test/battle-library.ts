import { http, HttpResponse } from "msw";
import { expect } from "vite-plus/test";
import { httpServer } from "../../../../../server-runtime/src/infrastructure/web/test/setup";
import type {
  AdminBattleSetup,
  BattleCollection,
  SavedBattleSetup,
} from "../../../battle_setup/application/battle-contracts";
import { origin, quickyBabyConnector } from "./dashboard";

type SaveRequest = { name: string; map_name: string; setup: SavedBattleSetup };
type Entry = { id: string; name: string | null; map_name: string; setup: SavedBattleSetup };

export function withBattleLibrary() {
  const saved: Entry[] = [];
  const history: Entry[] = [];
  const lists: { collection: BattleCollection; page: number; trace: string | null }[] = [];
  const loads: { collection: BattleCollection; id: string; trace: string | null }[] = [];
  const saves: { body: SaveRequest; trace: string | null }[] = [];
  let historyAvailable = true;

  function addSetup(setup: SavedBattleSetup, name: string | null = null, mapName = "Prokhorovka") {
    const rows = name === null ? history : saved;
    const id = String(rows.length + 1);
    rows.unshift({ id, name, map_name: mapName, setup });
    return id;
  }

  for (const collection of ["saved", "history"] as const) {
    const rows = collection === "saved" ? saved : history;
    const endpoint = `${origin}/battles/${collection}`;
    httpServer.use(
      http.get(endpoint, ({ request }) => {
        const page = Number(new URL(request.url).searchParams.get("page"));
        lists.push({ collection, page, trace: request.headers.get("traceparent") });
        const data = rows
          .slice((page - 1) * 30, page * 30)
          .map(({ id, name, map_name, setup }) => ({
            id,
            name,
            map_name,
            player_count: setup.players.length,
            bot_count: setup.bots.length,
            created_at: Date.UTC(2026, 0, 1, 0, Number(id)),
          }));
        return HttpResponse.json({ data, total: rows.length });
      }),
      http.get(`${endpoint}/:id`, ({ request, params }) => {
        const id = String(params.id);
        loads.push({ collection, id, trace: request.headers.get("traceparent") });
        const row = rows.find((entry) => entry.id === id);
        return row
          ? HttpResponse.json(row.setup)
          : HttpResponse.json({ message: "This battle setup is unavailable." }, { status: 404 });
      }),
    );
  }
  httpServer.use(
    http.post(`${origin}/battles/saved`, async ({ request }) => {
      expect(request.headers.get("x-wot-admin")).toBe("1");
      const body = (await request.json()) as SaveRequest;
      saves.push({ body, trace: request.headers.get("traceparent") });
      if (saved.some(({ name }) => name?.toLowerCase() === body.name.toLowerCase()))
        return HttpResponse.json(
          { message: "A setup with this name already exists. Choose another name." },
          { status: 409 },
        );
      const id = addSetup(body.setup, body.name, body.map_name);
      return HttpResponse.json({ id }, { status: 201 });
    }),
  );

  return {
    addSetup,
    lists,
    loads,
    saves,
    failHistoryWrites() {
      historyAvailable = false;
    },
    launch(body: AdminBattleSetup, handedOff = body.players.length) {
      if (historyAvailable) {
        addSetup({
          ...body,
          parameters: body.parameters ?? {},
          players: body.players.map((player) => ({
            ...player,
            name: player.account_id === 123 ? "Commander" : "Wingmate",
          })),
          bots: body.bots.map(({ team, behavior, loadout }) => ({
            team,
            behavior,
            connector_name: behavior === "connector" ? quickyBabyConnector.name : undefined,
            loadout,
          })),
        });
      }
      return HttpResponse.json({
        battle_id: 7,
        players_handed_off: handedOff,
        history_saved: historyAvailable,
      });
    },
  };
}

import { getResponse, http, HttpResponse } from "msw";
import { httpServer } from "../../../../../server-runtime/src/infrastructure/web/test/setup";
import { adminHandlers } from "../../../../../server-runtime/src/infrastructure/web/mocks/admin";
import type { Grant } from "../../../application/admin-contracts";
import { origin, garage, players } from "./dashboard";

export function withLostReply() {
  const demo = adminHandlers();
  const requests: { key: string | null; trace: string | null }[] = [];
  httpServer.use(
    http.get(`${origin}/improved-equipment`, () => HttpResponse.json([])),
    http.post(`${origin}/players/2/grants`, async ({ request }) => {
      requests.push({
        key: request.headers.get("Idempotency-Key"),
        trace: request.headers.get("traceparent"),
      });
      if (requests.length === 3)
        return HttpResponse.json({ message: "The account is busy." }, { status: 409 });
      if (requests.length === 6)
        return HttpResponse.json({ message: "Grant exceeds the limit." }, { status: 422 });
      const response = await getResponse(demo, request);
      if (requests.length === 1) return HttpResponse.error();
      return response;
    }),
    ...demo,
  );
  return requests;
}
export function withPendingGrant() {
  const demo = adminHandlers();
  let committed = false;
  let release!: () => void;
  const reply = new Promise<void>((resolve) => {
    release = resolve;
  });
  const keys: (string | null)[] = [];
  httpServer.use(
    http.get(`${origin}/improved-equipment`, () => HttpResponse.json([])),
    http.post(`${origin}/players/2/grants`, async ({ request }) => {
      keys.push(request.headers.get("Idempotency-Key"));
      const response = await getResponse(demo, request);
      if (keys.length === 1) {
        committed = true;
        await reply;
      }
      if (keys.length === 2) return HttpResponse.json({ garage: {}, delivery: "already_applied" });
      return response;
    }),
    ...demo,
  );
  return { keys, committed: () => committed, release };
}
export function withGarageCatalog() {
  const grants: Array<{ body: Grant; trace: string | null }> = [];
  let snapshot = structuredClone(garage);
  const tank = { id: 813, key: "germany:G01_Pz_IV", name: "Panzer IV", tier: 5 };
  httpServer.use(
    players(),
    http.get(`${origin}/players/123/garage`, () => HttpResponse.json(snapshot)),
    http.get(`${origin}/vehicles`, () =>
      HttpResponse.json([{ id: 101, ...garage.vehicles[0] }, tank]),
    ),
    http.get(`${origin}/attachments`, () =>
      HttpResponse.json([
        { id: 12, name: "Field crate", max_owned: 1 },
        { id: 13, name: "Tool box", max_owned: 3 },
      ]),
    ),
    http.get(`${origin}/crew-books`, () => HttpResponse.json([])),
    http.get(`${origin}/experimental-equipment`, () => HttpResponse.json([])),
    http.get(`${origin}/bounty-equipment`, () => HttpResponse.json([])),
    http.get(`${origin}/improved-equipment`, () => HttpResponse.json([])),
    http.get(`${origin}/stat-trackers`, () =>
      HttpResponse.json([
        { id: 37, name: "Victories", max_owned: 1 },
        { id: 38, name: "Unrelated counter", max_owned: 1 },
      ]),
    ),
    http.post(`${origin}/players/123/grants`, async ({ request }) => {
      const body = (await request.json()) as Grant;
      grants.push({ body, trace: request.headers.get("traceparent") });
      if (grants.length === 1)
        return HttpResponse.json({ message: "Grant temporarily unavailable." }, { status: 503 });
      if (body.kind === "currency") snapshot = { ...snapshot, credits: "150" };
      if (body.kind === "vehicle")
        snapshot.vehicles.push({ ...tank, inventory_id: 210, stat_trackers: {} });
      if (body.kind === "attachment") snapshot.attachments[body.id] = body.count;
      if (body.kind === "stat_tracker") snapshot.vehicles[0].stat_trackers[body.id] = body.count;
      return HttpResponse.json({ garage: snapshot, delivery: "queued_for_garage" });
    }),
  );
  return grants;
}
export function withRecruitCatalog() {
  const grants: Array<{ body: Grant; trace: string | null }> = [];
  const snapshot = structuredClone(garage);
  snapshot.special_recruits[190] = 1;
  const paths = [
    ["styles-2d", { id: 36, name: "Black Widow (France)", max_owned: 1 }],
    ["styles-3d", { id: 506, name: "Proserpina (Carro da Combattimento 45 t)", max_owned: 1 }],
    ["crew-skins", { id: 197, name: "Birthday Skill4ltu", max_owned: null }],
    [
      "special-recruits",
      { id: 74, name: "Miho Nishizumi", countries: [{ id: 74, name: "Germany" }] },
    ],
  ] as const;
  httpServer.use(
    players(),
    http.get(`${origin}/players/123/garage`, () => HttpResponse.json(snapshot)),
    ...[
      "vehicles",
      "attachments",
      "stat-trackers",
      "crew-books",
      "experimental-equipment",
      "bounty-equipment",
      "improved-equipment",
    ].map((path) => http.get(`${origin}/${path}`, () => HttpResponse.json([]))),
    ...paths.map(([path, entry]) =>
      http.get(`${origin}/${path}`, () =>
        HttpResponse.json(
          path === "special-recruits"
            ? [
                ...Array.from({ length: 101 }, (_, index) => ({
                  id: 200 + index,
                  name: `Recruit ${index}`,
                  countries: [{ id: 200 + index, name: "France" }],
                })),
                entry,
                {
                  id: 190,
                  name: "Birthday14 cat",
                  countries: [
                    { id: 190, name: "France" },
                    { id: 191, name: "Germany" },
                  ],
                },
              ]
            : path === "styles-2d"
              ? [{ id: 37, name: "Black Widow (Germany)", max_owned: 1 }, entry]
              : [entry],
        ),
      ),
    ),
    http.post(`${origin}/players/123/grants`, async ({ request }) => {
      const body = (await request.json()) as Grant;
      grants.push({ body, trace: request.headers.get("traceparent") });
      if (body.kind === "special_recruit" && grants.length === 4)
        return HttpResponse.json({ message: "The player's barracks are full." }, { status: 409 });
      if (body.kind === "style2d") snapshot.styles_2d[body.id] = body.count;
      if (body.kind === "style3d") snapshot.styles_3d[body.id] = body.count;
      if (body.kind === "crew_skin") snapshot.crew_skins[body.id] = body.count;
      if (body.kind === "special_recruit") snapshot.special_recruits[body.id] = 1;
      return HttpResponse.json({ garage: snapshot, delivery: "on_next_sync" });
    }),
  );
  return grants;
}
export function withDepotCatalog() {
  let snapshot = structuredClone(garage);
  const grants: Array<{ body: Grant; trace: string | null }> = [];
  const book = { id: 286, name: "Training Booklet (U.S.S.R.)" };
  const equipment = { id: 39161, name: "Fire-Control System T3" };
  const improved = { id: 28921, name: "Improved Compressor" };
  const basic = { id: 13049, name: "Bounty Gun Laying Drive · Basic" };
  const upgraded = { id: 13305, name: "Bounty Gun Laying Drive · Upgraded" };
  httpServer.use(
    players(),
    http.get(`${origin}/players/123/garage`, () => HttpResponse.json(snapshot)),
    http.get(`${origin}/vehicles`, () => HttpResponse.json([])),
    http.get(`${origin}/attachments`, () => HttpResponse.json([])),
    http.get(`${origin}/stat-trackers`, () => HttpResponse.json([])),
    http.get(`${origin}/crew-books`, () => HttpResponse.json([book])),
    http.get(`${origin}/experimental-equipment`, () => HttpResponse.json([equipment])),
    http.get(`${origin}/bounty-equipment`, () => HttpResponse.json([basic, upgraded])),
    http.get(`${origin}/improved-equipment`, () => HttpResponse.json([improved])),
    http.post(`${origin}/players/123/grants`, async ({ request }) => {
      const body = (await request.json()) as Grant;
      grants.push({ body, trace: request.headers.get("traceparent") });
      if (grants.length === 1) {
        return HttpResponse.json(
          { message: "The grant would exceed the supported balance limit." },
          { status: 422 },
        );
      }
      if (body.kind === "currency") snapshot = { ...snapshot, equipment_components: "165" };
      if (
        body.kind === "crew_book" ||
        body.kind === "experimental_equipment" ||
        body.kind === "bounty_equipment" ||
        body.kind === "improved_equipment"
      ) {
        snapshot = {
          ...snapshot,
          depot: { ...snapshot.depot, [body.id]: (snapshot.depot[body.id] ?? 0) + body.count },
        };
      }
      return HttpResponse.json({ garage: snapshot, delivery: "queued_for_garage" });
    }),
  );
  return { grants, book, equipment, improved, upgraded };
}

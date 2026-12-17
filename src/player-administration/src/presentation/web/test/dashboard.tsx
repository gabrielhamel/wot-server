import { http, HttpResponse } from "msw";
import {
  browse,
  click,
  control,
  enter,
  message,
  openTab,
  press,
} from "../../../../../server-runtime/src/infrastructure/web/test/browser";
import type { Browser } from "../../../../../server-runtime/src/infrastructure/web/test/browser";
import { sequence } from "../../../../../server-runtime/src/infrastructure/web/test/screenplay";
import { httpServer } from "../../../../../server-runtime/src/infrastructure/web/test/setup";
import type { AdminSession, Garage, PlayerRecord } from "../../../application/admin-contracts";
import Admin from "../admin-page";

export const origin = "http://localhost:8080/api/admin";
export const quickyBabyConnector = { id: "0123456789abcdef0123456789abcdef", name: "QuickyBaby" };
export const password = "private-admin-password";
export const admin: PlayerRecord = {
  id: "1",
  username: "admin@example.test",
  display_name: "Administrator One",
  role: "admin",
};
export const player: PlayerRecord = {
  id: "123",
  username: "private-login@example.test",
  display_name: "Commander",
  role: "player",
};
export const authenticated: AdminSession = {
  status: "authenticated",
  player: admin,
  store_enabled: false,
};
export const garage: Garage = {
  display_name: player.display_name,
  credits: "100",
  gold: "0",
  bonds: "5",
  free_xp: "0",
  equipment_components: "40",
  slots: 3,
  attachments: { 12: 1 },
  styles_2d: {},
  styles_3d: {},
  crew_skins: {},
  special_recruits: {},
  depot: { 286: 2 },
  vehicles: [
    {
      key: "usa:A01_T1_Cunningham",
      name: "T1 Cunningham",
      inventory_id: 209,
      tier: 1,
      stat_trackers: { 37: 0 },
    },
  ],
};

export function visitDashboard() {
  return browse("/dashboard/", <Admin />);
}

export function signedInAdministrator() {
  httpServer.use(
    http.get(`${origin}/session`, () => HttpResponse.json(authenticated)),
    http.get(`${origin}/me/garage`, () => HttpResponse.json(garage)),
  );
  return visitDashboard();
}

export function players(records = [player]) {
  return http.get(`${origin}/players`, () =>
    HttpResponse.json({ data: records, total: records.length }),
  );
}

export const openGarage = (name: string) => sequence(openTab("Admin"), click(message(name)));

export const passwordInput = ({ page }: Browser) =>
  page.getByLabelText("Password", { selector: "input", exact: false });

export const signIn = (email: string, password: string) =>
  sequence(
    enter(control("textbox", "Email"), email),
    enter(passwordInput, password),
    press("Sign in"),
  );

export const signOut = press("Sign out");

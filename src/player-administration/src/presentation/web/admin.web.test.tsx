import { SpanStatusCode } from "@opentelemetry/api";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { getResponse, http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vite-plus/test";
import registrationEmails from "../../../../../tests/fixtures/registration-emails.json";
import { httpServer } from "../../../../server-runtime/src/infrastructure/web/test/setup";
import { adminHandlers } from "../../../../server-runtime/src/infrastructure/web/mocks/admin";
import { captureTraces } from "../../../../server-runtime/src/infrastructure/web/test/traces";
import type { AdminSession, Garage, Grant, PlayerRecord } from "../../application/admin-contracts";
import type { StoreOffer } from "../../../../store/src/web";
import {
  battleEntries,
  lastBattleKey,
  storeEntry,
} from "../../battle_setup/infrastructure/last-battle";
import Admin from "./admin-page";

const origin = "http://localhost:8080/api/admin";
const quickyBabyConnector = { id: "0123456789abcdef0123456789abcdef", name: "QuickyBaby" };
const password = "private-admin-password";
const admin: PlayerRecord = {
  id: "1",
  username: "admin@example.test",
  display_name: "Administrator One",
  role: "admin",
};
const player: PlayerRecord = {
  id: "123",
  username: "private-login@example.test",
  display_name: "Commander",
  role: "player",
};
const authenticated: AdminSession = {
  status: "authenticated",
  player: admin,
  store_enabled: false,
};
const garage: Garage = {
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

function openAdmin(signedIn = false) {
  window.history.replaceState(null, "", "/dashboard/");
  if (signedIn)
    httpServer.use(
      http.get(`${origin}/session`, () => HttpResponse.json(authenticated)),
      http.get(`${origin}/me/garage`, () => HttpResponse.json(garage)),
    );
  return { user: userEvent.setup(), ...render(<Admin />) };
}

function players(records = [player]) {
  return http.get(`${origin}/players`, () =>
    HttpResponse.json({ data: records, total: records.length }),
  );
}

const passwordInput = () => screen.getByLabelText("Password", { selector: "input", exact: false });

describe("Server Administration", () => {
  it("gives the demo administrator player tabs and keeps sign-out across a reload", async () => {
    localStorage.clear();
    httpServer.use(...adminHandlers());
    try {
      const first = openAdmin();
      const tabs = await screen.findByRole("tablist", { name: "Player dashboard" });
      expect(within(tabs).getByRole("tab", { name: "My garage" })).toHaveAttribute(
        "aria-selected",
        "true",
      );
      await first.user.click(within(tabs).getByRole("tab", { name: "Store" }));
      expect(await screen.findByRole("heading", { name: "WoT Premium Account" })).toBeVisible();
      expect(screen.getByRole("tablist", { name: "Store sections" })).toBeVisible();
      await first.user.click(within(tabs).getByRole("tab", { name: "Admin" }));
      expect(await screen.findByRole("heading", { name: "Player accounts" })).toBeVisible();
      expect(within(tabs).getByRole("tab", { name: "Store" })).toBeVisible();
      await first.user.click(screen.getByRole("button", { name: "Sign out" }));
      expect(await screen.findByRole("button", { name: "Sign in" })).toBeVisible();

      first.unmount();
      httpServer.resetHandlers();
      httpServer.use(...adminHandlers());
      openAdmin();
      expect(await screen.findByRole("button", { name: "Sign in" })).toBeVisible();
      expect(screen.queryByRole("tablist", { name: "Player dashboard" })).not.toBeInTheDocument();
    } finally {
      localStorage.clear();
    }
  });

  it("buys from the dashboard Store and refreshes the player's garage balances", async () => {
    const telemetry = captureTraces();
    const offer: StoreOffer = {
      item: -1,
      name: "1 day",
      category: "premium_account",
      price: { currency: "gold", amount: 250 },
      in_depot: 0,
      availability: "available",
    };
    let revision = "9";
    let gold = "500";
    let catalogTrace: string | null = null;
    let orderTrace: string | null = null;
    let order: unknown;
    httpServer.use(
      http.get(`${origin}/session`, () =>
        HttpResponse.json({ status: "authenticated", player, store_enabled: true }),
      ),
      http.get(`${origin}/me/garage`, () => HttpResponse.json({ ...garage, gold })),
      http.get(`${origin}/me/shop/catalog`, ({ request }) => {
        expect(request.headers.get("authorization")).toBeNull();
        catalogTrace = request.headers.get("traceparent");
        return HttpResponse.json({ revision, premium_expires_at: null, offers: [offer] });
      }),
      http.post(`${origin}/me/shop/orders`, async ({ request }) => {
        expect(request.headers.get("authorization")).toBeNull();
        expect(request.headers.get("x-wot-admin")).toBe("1");
        orderTrace = request.headers.get("traceparent");
        order = await request.json();
        revision = "10";
        gold = "250";
        return HttpResponse.json({
          revision,
          premium_expires_at: Math.floor(Date.now() / 1000) + 86400,
          offers: [offer],
        });
      }),
    );
    try {
      const { user } = openAdmin();
      expect(await screen.findByText("500")).toBeVisible();
      await user.click(screen.getByRole("tab", { name: "Store" }));
      await user.click(await screen.findByRole("button", { name: "Buy 1 day for 250 gold" }));
      expect(await screen.findByText("Purchased 1 day.")).toBeVisible();
      expect(screen.getByText(/active until/i)).toBeVisible();
      expect(order).toEqual({ item: offer.item, revision: "9", price: offer.price });
      await user.click(screen.getByRole("tab", { name: "My garage" }));
      expect(await screen.findByText("250")).toBeVisible();
      const { http: httpCatalog, parent: catalogOperation } = telemetry.expectRequest(
        catalogTrace,
        "web.store.load_catalog",
        "/api/admin/me/shop/catalog",
        200,
      );
      const { http: httpOrder, parent } = telemetry.expectRequest(
        orderTrace,
        "web.store.purchase",
        "/api/admin/me/shop/orders",
        200,
      );
      expect(httpCatalog?.attributes["ddd.bounded_context.name"]).toBe("player_administration");
      expect(httpOrder?.attributes["ddd.bounded_context.name"]).toBe("player_administration");
      expect(catalogOperation?.attributes["ddd.bounded_context.name"]).toBe("store");
      expect(parent?.attributes).toMatchObject({
        "ddd.bounded_context.name": "store",
        "input.item": -1,
        "input.revision": "9",
        "input.price.currency": "gold",
        "input.price.amount": 250,
        "output.offer_count": 1,
      });
    } finally {
      await telemetry.stop();
    }
  });

  it("returns to sign-in when the dashboard session expires while opening the Store", async () => {
    const telemetry = captureTraces();
    let session: AdminSession = { status: "authenticated", player, store_enabled: true };
    let catalogTrace: string | null = null;
    httpServer.use(
      http.get(`${origin}/session`, () => HttpResponse.json(session)),
      http.get(`${origin}/me/garage`, () => HttpResponse.json(garage)),
      http.get(`${origin}/me/shop/catalog`, ({ request }) => {
        catalogTrace = request.headers.get("traceparent");
        session = { status: "signed_out", registration_open: true };
        return HttpResponse.text("Sign in to open the Store.", { status: 401 });
      }),
    );
    try {
      const { user } = openAdmin();
      await user.click(await screen.findByRole("tab", { name: "Store" }));
      expect(await screen.findByRole("button", { name: "Sign in" })).toBeVisible();
      const denied = telemetry.expectRequest(
        catalogTrace,
        "web.store.load_catalog",
        "/api/admin/me/shop/catalog",
        401,
      );
      expect(denied.http?.attributes["output.outcome"]).toBe("rejected");
      expect(denied.http?.attributes["ddd.bounded_context.name"]).toBe("player_administration");
      expect(denied.parent?.attributes["ddd.bounded_context.name"]).toBe("store");
    } finally {
      await telemetry.stop();
    }
  });

  it("rejects incorrect credentials, then signs in and signs out", async () => {
    const telemetry = captureTraces();
    const attempts: Array<{ body: unknown; trace: string | null }> = [];
    let session: AdminSession = { status: "signed_out", registration_open: true };
    let signOutTrace: string | null = null;
    httpServer.use(
      http.get(`${origin}/me/garage`, () => HttpResponse.json(garage)),
      http.get(`${origin}/session`, () => HttpResponse.json(session)),
      http.post(`${origin}/logout`, ({ request }) => {
        signOutTrace = request.headers.get("traceparent");
        expect(request.headers.get("x-wot-admin")).toBe("1");
        session = { status: "signed_out", registration_open: true };
        return new HttpResponse(null, { status: 204 });
      }),
      http.post(`${origin}/session`, async ({ request }) => {
        const body = (await request.json()) as { email: string; password: string };
        attempts.push({ body, trace: request.headers.get("traceparent") });
        expect(request.headers.get("x-wot-admin")).toBe("1");
        if (body.email === admin.username && body.password === password) {
          session = authenticated;
          return new HttpResponse(null, { status: 204 });
        }
        return HttpResponse.json({ message: "Invalid email or password." }, { status: 401 });
      }),
    );
    try {
      const { user } = openAdmin();
      await user.type(await screen.findByRole("textbox", { name: "Email" }), admin.username);
      await user.type(passwordInput(), "bad-password");
      await user.click(screen.getByRole("button", { name: "Sign in" }));
      expect(await screen.findByText("Invalid email or password.")).toBeVisible();
      await user.clear(passwordInput());
      await user.type(passwordInput(), password);
      await user.click(screen.getByRole("button", { name: "Sign in" }));
      expect(await screen.findByText(admin.display_name)).toBeVisible();
      expect(attempts.map((item) => item.body)).toEqual([
        { email: admin.username, password: "bad-password" },
        { email: admin.username, password },
      ]);
      const denied = telemetry.expectRequest(
        attempts[0].trace,
        "web.admin.sign_in",
        "/api/admin/session",
        401,
      );
      expect(denied.http?.attributes["output.outcome"]).toBe("rejected");
      telemetry.expectRequest(attempts[1].trace, "web.admin.sign_in", "/api/admin/session", 204);
      await user.click(screen.getByRole("button", { name: "Sign out" }));
      expect(await screen.findByRole("button", { name: "Sign in" })).toBeVisible();
      telemetry.expectRequest(signOutTrace, "web.admin.sign_out", "/api/admin/logout", 204);
      expect(telemetry.serializedSpanData()).not.toContain(password);
      expect(telemetry.serializedSpanData()).not.toContain(admin.username);
    } finally {
      await telemetry.stop();
    }
  });

  it("validates first administrator credentials and requires a separate sign-in", async () => {
    const telemetry = captureTraces();
    let session: AdminSession = { status: "setup_required" };
    const setupPassword = "Private-admin-password1!";
    const attempts: Array<{ body: unknown; trace: string | null }> = [];
    httpServer.use(
      http.get(`${origin}/session`, () => HttpResponse.json(session)),
      http.post(`${origin}/setup`, async ({ request }) => {
        attempts.push({ body: await request.json(), trace: request.headers.get("traceparent") });
        if (attempts.length === 1) {
          const message = "Enter a valid email address of up to 128 characters.";
          return HttpResponse.json({ message, errors: { username: message } }, { status: 422 });
        }
        session = { status: "signed_out", registration_open: true };
        return HttpResponse.json(admin, { status: 201 });
      }),
    );
    try {
      const { user } = openAdmin();
      expect(
        await screen.findByRole("heading", { name: "Create the first administrator" }),
      ).toBeVisible();
      expect(
        screen.queryByRole("button", { name: "Create a player account" }),
      ).not.toBeInTheDocument();
      const email = screen.getByRole("textbox", { name: "Email" });
      const passwordField = passwordInput();
      const create = screen.getByRole("button", { name: "Create administrator" });
      expect(passwordField).toHaveAccessibleDescription(/Use 8 to 128 characters/);
      await user.type(email, "admin@localhost");
      await user.tab();
      expect(email).toBeInvalid();
      expect(email).toHaveAccessibleDescription(
        "Enter a valid email address of up to 128 characters.",
      );
      await user.clear(email);
      await user.type(email, admin.username);
      expect(email).toBeValid();
      await user.type(screen.getByRole("textbox", { name: "Display name" }), admin.display_name);
      await user.type(passwordField, password);
      await user.click(create);
      expect(passwordField).toBeInvalid();
      expect(attempts).toHaveLength(0);
      await user.clear(passwordField);
      await user.type(passwordField, setupPassword);
      await user.click(create);
      expect(
        await screen.findByText("Enter a valid email address of up to 128 characters."),
      ).toBeVisible();
      expect(email).toBeInvalid();
      await user.clear(email);
      await user.type(email, admin.username);
      await user.click(create);
      expect(await screen.findByText("Administrator created. Sign in to continue.")).toBeVisible();
      expect(screen.getByRole("button", { name: "Sign in" })).toBeVisible();
      expect(passwordInput()).toHaveValue("");
      expect(screen.getByRole("button", { name: "Create a player account" })).toBeVisible();
      const expected = {
        username: admin.username,
        display_name: admin.display_name,
        password: setupPassword,
      };
      expect(attempts.map(({ body }) => body)).toEqual([expected, expected]);
      for (const [index, status] of [422, 201].entries()) {
        const { parent } = telemetry.expectRequest(
          attempts[index].trace,
          "web.admin.bootstrap",
          "/api/admin/setup",
          status,
        );
        expect(parent?.attributes).toMatchObject({
          "input.role": "admin",
          "input.email.bytes": admin.username.length,
          "input.display_name.bytes": admin.display_name.length,
          "output.outcome": status === 201 ? "success" : "rejected",
        });
      }
      expect(telemetry.serializedSpanData()).not.toContain(setupPassword);
      expect(telemetry.serializedSpanData()).not.toContain(admin.username);
    } finally {
      await telemetry.stop();
    }
  });

  it("registers a player and opens their read-only garage after sign-in", async () => {
    const telemetry = captureTraces();
    let session: AdminSession = { status: "signed_out", registration_open: true };
    const traces = new Map<string, string | null>();
    const passphrase = "Tank123!";
    const takenEmail = "taken@example.test";
    const emailConflict = "That email is already in use.";
    const registered = {
      ...player,
      username: "first_last@example.test",
      display_name: "New_Commander9",
    };
    httpServer.use(
      http.get(`${origin}/session`, () => HttpResponse.json(session)),
      http.post(`${origin}/registration/username`, async ({ request }) => {
        const { username } = (await request.json()) as { username: string };
        expect(request.headers.get("x-wot-admin")).toBe("1");
        traces.set(username, request.headers.get("traceparent"));
        return HttpResponse.json({ available: username !== "TakenName" });
      }),
      http.post(`${origin}/registration`, async ({ request }) => {
        expect(request.headers.get("x-wot-admin")).toBe("1");
        const body = (await request.json()) as { email?: unknown } | null;
        if (body?.email === takenEmail) {
          traces.set("duplicate", request.headers.get("traceparent"));
          return HttpResponse.json(
            { message: emailConflict, errors: { email: emailConflict } },
            { status: 409 },
          );
        }
        expect(body).toEqual({
          email: registered.username,
          username: registered.display_name,
          password: passphrase,
          confirm_password: passphrase,
        });
        traces.set("register", request.headers.get("traceparent"));
        return HttpResponse.json(registered, { status: 201 });
      }),
      http.post(`${origin}/session`, async ({ request }) => {
        expect(await request.json()).toEqual({ email: registered.username, password: passphrase });
        session = { status: "authenticated", player: registered, store_enabled: false };
        return new HttpResponse(null, { status: 204 });
      }),
      http.get(`${origin}/me/garage`, ({ request }) => {
        traces.set("garage", request.headers.get("traceparent"));
        return HttpResponse.json({ ...garage, display_name: registered.display_name });
      }),
      http.post(`${origin}/logout`, () => {
        session = { status: "signed_out", registration_open: true };
        return new HttpResponse(null, { status: 204 });
      }),
    );

    try {
      const { user } = openAdmin();
      await user.click(await screen.findByRole("button", { name: "Create a player account" }));
      const username = screen.getByRole("textbox", { name: "Username" });
      for (const invalidName of ["New Cadet", "New-Cadet", "Éclair"]) {
        await user.type(username, invalidName);
        expect(username).toBeInvalid();
        expect(username).toHaveAccessibleDescription(
          "Use only English letters (A–Z), digits, and underscores.",
        );
        await user.clear(username);
      }
      await user.type(username, "ab");
      await user.tab();
      expect(username).toHaveAccessibleDescription("Use 3 to 24 characters.");
      await user.clear(username);
      await user.paste("a".repeat(25));
      expect(username).toHaveValue("a".repeat(25));
      expect(username).toBeInvalid();
      expect(username).toHaveAccessibleDescription("Use 3 to 24 characters.");
      await user.clear(username);
      await user.type(username, "TakenName");
      expect(await screen.findByText("That username is already taken.")).toBeVisible();
      expect(screen.getByRole("button", { name: "Create account" })).toBeDisabled();
      await user.clear(username);
      await user.type(username, registered.display_name);
      expect(await screen.findByText("Username available.")).toBeVisible();
      const email = screen.getByRole("textbox", { name: "Email" });
      const password = screen.getByLabelText(/^Password/);
      const confirmation = screen.getByLabelText(/^Confirm password/);
      const submit = screen.getByRole("button", { name: "Create account" });
      await user.type(email, "new");
      await user.click(submit);
      expect(email).toHaveFocus();
      expect(email).toHaveAccessibleDescription(
        "Enter a valid email address of up to 128 characters.",
      );
      for (const example of registrationEmails) {
        await user.clear(email);
        await user.click(email);
        await user.paste(example.email);
        await user.tab();
        if (example.accepted) {
          expect(email).toBeValid();
        } else {
          expect(email).toBeInvalid();
          expect(email).toHaveAccessibleDescription(
            "Enter a valid email address of up to 128 characters.",
          );
        }
      }
      await user.clear(email);
      await user.type(email, takenEmail);
      expect(email).toBeValid();

      for (const weakPassword of ["Tank1!", "TankTest!", "tank123!", "TANK123!", "Tank123 "]) {
        await user.clear(password);
        await user.type(password, weakPassword);
        await user.clear(confirmation);
        await user.type(confirmation, weakPassword);
        await user.click(submit);
        expect(password).toBeInvalid();
        expect(password).toHaveAccessibleDescription(/at least one digit/);
      }
      expect(traces.has("duplicate")).toBe(false);
      await user.clear(password);
      await user.type(password, passphrase);
      await user.clear(confirmation);
      await user.type(confirmation, "different passphrase");
      await user.click(submit);
      expect(await screen.findByText("The passwords do not match.")).toBeVisible();
      await user.clear(confirmation);
      await user.type(confirmation, passphrase);
      await user.click(submit);
      expect(await screen.findByText(emailConflict)).toBeVisible();
      expect(email).toBeInvalid();
      expect(email).toHaveAccessibleDescription(emailConflict);
      await user.clear(email);
      await user.type(email, registered.username);
      expect(email).toBeValid();
      await user.click(submit);
      expect(await screen.findByRole("heading", { name: "Account created" })).toBeVisible();
      expect(screen.getByText("How to sign in to World of Tanks")).toBeVisible();
      expect(screen.getByText(registered.username)).toBeVisible();

      await user.click(screen.getByRole("button", { name: "Sign in to the panel" }));
      await user.type(screen.getByRole("textbox", { name: "Email" }), registered.username);
      await user.type(passwordInput(), passphrase);
      await user.click(screen.getByRole("button", { name: "Sign in" }));
      expect(await screen.findByRole("heading", { name: "My garage" })).toBeVisible();
      expect(await screen.findByRole("heading", { name: "Current balances" })).toBeVisible();
      expect(screen.getByText("Bonds")).toBeVisible();
      expect(screen.getByRole("rowheader", { name: "T1 Cunningham" })).toBeVisible();
      expect(screen.queryByText("Player accounts")).not.toBeInTheDocument();
      expect(screen.queryByRole("tab", { name: "Store" })).not.toBeInTheDocument();
      expect(screen.queryByRole("tab", { name: "Admin" })).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /Grant/ })).not.toBeInTheDocument();

      const unavailable = telemetry.expectRequest(
        traces.get("TakenName") ?? null,
        "web.panel.check_username",
        "/api/admin/registration/username",
        200,
      );
      expect(unavailable.parent?.attributes["output.username.available"]).toBe(false);
      const duplicate = telemetry.expectRequest(
        traces.get("duplicate") ?? null,
        "web.panel.register",
        "/api/admin/registration",
        409,
      );
      expect(duplicate.parent?.attributes["output.outcome"]).toBe("conflict");
      expect(duplicate.parent?.attributes["input.email.bytes"]).toBe(takenEmail.length);
      telemetry.expectRequest(
        traces.get("register") ?? null,
        "web.panel.register",
        "/api/admin/registration",
        201,
      );
      telemetry.expectRequest(
        traces.get("garage") ?? null,
        "web.panel.load_own_garage",
        "/api/admin/me/garage",
        200,
      );
      for (const input of [
        registered.username,
        registered.display_name,
        "TakenName",
        takenEmail,
        passphrase,
      ]) {
        expect(telemetry.serializedSpanData()).not.toContain(input);
      }
      await user.click(screen.getByRole("button", { name: "Sign out" }));
      expect(await screen.findByRole("button", { name: "Sign in" })).toBeVisible();
    } finally {
      await telemetry.stop();
    }
  });

  it("promotes and demotes another player without exposing a self-role control", async () => {
    const telemetry = captureTraces();
    const records = [admin, { ...player }];
    const changes: Array<{ body: unknown; trace: string | null }> = [];
    httpServer.use(
      players(records),
      http.post(`${origin}/players/${player.id}/role`, async ({ request }) => {
        const body = (await request.json()) as { role: PlayerRecord["role"] };
        changes.push({ body, trace: request.headers.get("traceparent") });
        records[1].role = body.role;
        return new HttpResponse(null, { status: 204 });
      }),
    );
    try {
      const { user } = openAdmin(true);
      await user.click(await screen.findByRole("tab", { name: "Admin" }));
      await user.click(
        await screen.findByRole("button", { name: "Promote to administrator · Commander" }),
      );
      expect(
        screen.queryByRole("button", { name: /demote.*administrator one/i }),
      ).not.toBeInTheDocument();
      await user.click(
        within(screen.getByRole("dialog")).getByRole("button", {
          name: "Promote to administrator",
        }),
      );
      await user.click(await screen.findByRole("button", { name: "Demote to player · Commander" }));
      await user.click(
        within(screen.getByRole("dialog")).getByRole("button", { name: "Demote to player" }),
      );
      expect(
        await screen.findByRole("button", { name: "Promote to administrator · Commander" }),
      ).toBeVisible();
      expect(changes.map(({ body }) => body)).toEqual([{ role: "admin" }, { role: "player" }]);
      for (const { trace } of changes) {
        telemetry.expectRequest(
          trace,
          "web.admin.change_role",
          "/api/admin/players/{id}/role",
          204,
        );
      }
    } finally {
      await telemetry.stop();
    }
  });

  it("creates a player with registration rules and a generated password", async () => {
    const telemetry = captureTraces();
    const records = [player];
    const email = "recruit@example.test";
    const username = "Recruit_7";
    const duplicateEmail = "taken@example.test";
    const conflict = "That login is already in use.";
    const requests: Array<{
      body: { username: string; display_name: string; password: string };
      trace: string | null;
    }> = [];
    httpServer.use(
      players(records),
      http.post(`${origin}/registration/username`, async ({ request }) => {
        const body = (await request.json()) as { username: string };
        return HttpResponse.json({ available: body.username !== "TakenName" });
      }),
      http.post(`${origin}/players`, async ({ request }) => {
        const body = (await request.json()) as (typeof requests)[number]["body"];
        expect(request.headers.get("x-wot-admin")).toBe("1");
        requests.push({ body, trace: request.headers.get("traceparent") });
        if (body.username === duplicateEmail) {
          return HttpResponse.json(
            { message: conflict, errors: { username: conflict } },
            { status: 409 },
          );
        }
        const record = {
          id: "124",
          display_name: username,
          username: email,
          role: "player" as const,
        };
        records.push(record);
        return HttpResponse.json(record, { status: 201 });
      }),
    );
    try {
      const { user } = openAdmin(true);
      await user.click(await screen.findByRole("tab", { name: "Admin" }));
      await user.click(await screen.findByRole("link", { name: "Create" }));
      const emailInput = await screen.findByRole("textbox", { name: "Email" });
      const usernameInput = screen.getByRole("textbox", { name: "Username" });
      const submit = screen.getByRole("button", { name: "Create player" });
      expect(screen.queryByLabelText(/password/i, { selector: "input" })).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /generate password/i })).not.toBeInTheDocument();
      expect(submit).toBeEnabled();

      await user.type(emailInput, "recruit@example");
      await user.type(usernameInput, "TakenName");
      expect(await screen.findByText("That username is already taken.")).toBeVisible();
      expect(submit).toBeDisabled();
      await user.clear(usernameInput);
      await user.type(usernameInput, "no spaces");
      expect(usernameInput).toBeInvalid();
      expect(usernameInput).toHaveAccessibleDescription(
        "Use only English letters (A–Z), digits, and underscores.",
      );
      await user.clear(usernameInput);
      await user.type(usernameInput, username);
      expect(await screen.findByText("Username available.")).toBeVisible();
      await user.click(submit);
      expect(emailInput).toBeInvalid();
      expect(requests).toHaveLength(0);

      await user.clear(emailInput);
      await user.type(emailInput, duplicateEmail);
      await user.click(submit);
      expect(await screen.findByText(conflict)).toBeVisible();
      expect(emailInput).toHaveAccessibleDescription(conflict);
      expect(screen.queryByRole("button", { name: "Copy password" })).not.toBeInTheDocument();

      await user.clear(emailInput);
      await user.type(emailInput, email);
      await user.click(submit);
      expect(await screen.findByText("Player account created.")).toBeVisible();
      const [rejected, created] = requests;
      expect(requests).toHaveLength(2);
      const password = created.body.password;
      expect(created.body).toEqual({ username: email, display_name: username, password });
      expect(password).toHaveLength(24);
      for (const requirement of [/[A-Z]/, /[a-z]/, /[0-9]/, /[!@]/])
        expect(password).toMatch(requirement);
      expect(password).not.toBe(rejected.body.password);
      const signInEmail = screen.getByRole("textbox", { name: "Sign-in email" });
      const generatedPassword = screen.getByRole("textbox", { name: "Generated password" });
      expect(signInEmail).toHaveValue(email);
      expect(generatedPassword).toHaveValue(password);
      expect(signInEmail).toHaveAttribute("readonly");
      expect(generatedPassword).toHaveAttribute("readonly");
      await user.click(screen.getByRole("button", { name: "Copy email" }));
      expect(await screen.findByText("Email copied.")).toBeVisible();
      expect(await navigator.clipboard.readText()).toBe(email);
      await user.click(screen.getByRole("button", { name: "Copy password" }));
      expect(await screen.findByText("Password copied.")).toBeVisible();
      expect(await navigator.clipboard.readText()).toBe(password);
      await user.click(screen.getByRole("button", { name: "Done" }));
      expect(await screen.findByText(username)).toBeVisible();
      for (const [submission, status] of [
        [rejected, 409],
        [created, 201],
      ] as const) {
        const request = telemetry.expectRequest(
          submission.trace,
          "web.admin.create_player",
          "/api/admin/players",
          status,
        );
        expect(request.parent?.attributes["input.email.bytes"]).toBe(
          submission.body.username.length,
        );
        expect(request.parent?.attributes["input.username.bytes"]).toBe(username.length);
      }
      for (const secret of [email, duplicateEmail, password, rejected.body.password]) {
        expect(telemetry.serializedSpanData()).not.toContain(secret);
      }
    } finally {
      await telemetry.stop();
    }
  });

  it("retries a committed grant after a lost reply and starts a fresh intentional grant", async () => {
    const telemetry = captureTraces();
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
    try {
      const { user } = openAdmin();
      await user.click(await screen.findByRole("tab", { name: "Admin" }));
      await user.click(await screen.findByText("Demo Commander"));
      const amount = await screen.findByRole("textbox", { name: "Amount to add" });
      const submit = screen.getByRole("button", { name: "Grant resource" });
      await user.type(amount, "25");
      await user.click(submit);
      expect(await screen.findByText("Could not reach the server.")).toBeVisible();
      await user.clear(amount);
      await user.type(amount, "7");
      await user.click(submit);
      expect(await screen.findByText((900032).toLocaleString())).toBeVisible();

      await user.type(amount, "25");
      await user.click(submit);
      expect(await screen.findByText("The account is busy.")).toBeVisible();
      await user.click(submit);
      expect(
        await screen.findByText("This grant was already applied. Balances have been refreshed."),
      ).toBeVisible();
      expect(screen.getByText((900032).toLocaleString())).toBeVisible();
      await user.type(amount, "25");
      await user.click(submit);
      expect(await screen.findByText((900057).toLocaleString())).toBeVisible();
      await user.type(amount, "1");
      await user.click(submit);
      expect(await screen.findByText("Grant exceeds the limit.")).toBeVisible();
      await user.click(submit);
      expect(await screen.findByText((900058).toLocaleString())).toBeVisible();
      expect(requests).toHaveLength(7);
      expect(requests[2].key).toBe(requests[0].key);
      expect(requests[3].key).toBe(requests[0].key);
      expect(new Set(requests.map(({ key }) => key)).size).toBe(5);
      const replay = telemetry.expectRequest(
        requests[3].trace,
        "web.admin.grant",
        "/api/admin/players/{id}/grants",
        200,
      );
      expect(replay.parent?.attributes["output.delivery"]).toBe("already_applied");
      for (const { key } of requests) {
        expect(key).toMatch(/^[a-f0-9]{32}$/);
        expect(telemetry.serializedSpanData()).not.toContain(key);
      }
    } finally {
      await telemetry.stop();
    }
  }, 15_000);

  it("keeps a grant pending after navigating away or receiving an unusable reply", async () => {
    const telemetry = captureTraces();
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
        if (keys.length === 2)
          return HttpResponse.json({ garage: {}, delivery: "already_applied" });
        return response;
      }),
      ...demo,
    );
    try {
      const { user } = openAdmin();
      await user.click(await screen.findByRole("tab", { name: "Admin" }));
      await user.click(await screen.findByText("Demo Commander"));
      await user.type(await screen.findByRole("textbox", { name: "Amount to add" }), "25");
      await user.click(screen.getByRole("button", { name: "Grant resource" }));
      await waitFor(() => expect(committed).toBe(true));
      const navigation = screen.getByRole("navigation", { name: "Administration" });
      await user.click(within(navigation).getByRole("link", { name: "Player accounts" }));
      await screen.findByRole("heading", { name: "Player accounts" });
      release();
      await waitFor(() =>
        expect(telemetry.spans().some((span) => span.name === "web.admin.grant")).toBe(true),
      );

      await user.click(await screen.findByText("Demo Commander"));
      expect(await screen.findByText((900025).toLocaleString())).toBeVisible();
      await user.type(screen.getByRole("textbox", { name: "Amount to add" }), "25");
      const submit = screen.getByRole("button", { name: "Grant resource" });
      await user.click(submit);
      expect(
        await screen.findByText("The server returned an unexpected grant response."),
      ).toBeVisible();
      await user.click(submit);
      expect(
        await screen.findByText("This grant was already applied. Balances have been refreshed."),
      ).toBeVisible();
      expect(screen.getByText((900025).toLocaleString())).toBeVisible();
      expect(keys[0]).toMatch(/^[a-f0-9]{32}$/);
      expect(keys).toEqual([keys[0], keys[0], keys[0]]);
    } finally {
      release();
      await telemetry.stop();
    }
  }, 15_000);

  it("uses named garage pickers and submits resource, vehicle and cosmetic grants", async () => {
    const telemetry = captureTraces();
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
    try {
      const { user } = openAdmin(true);
      await user.click(await screen.findByRole("tab", { name: "Admin" }));
      await user.click(await screen.findByText(player.display_name));
      expect(await screen.findByRole("heading", { name: "Current balances" })).toBeVisible();
      await user.type(screen.getByRole("textbox", { name: /amount to add/i }), "50");
      await user.click(screen.getByRole("button", { name: "Grant resource" }));
      expect(await screen.findByText("Grant temporarily unavailable.")).toBeVisible();
      await user.click(screen.getByRole("button", { name: "Grant resource" }));
      expect(await screen.findByText("150")).toBeVisible();

      await user.click(screen.getByRole("combobox", { name: "Tank" }));
      expect(await screen.findByRole("option", { name: /T1 Cunningham.*Owned/i })).toHaveAttribute(
        "aria-disabled",
        "true",
      );
      await user.click(screen.getByRole("option", { name: /Panzer IV/i }));
      await user.click(screen.getByRole("button", { name: "Grant tank" }));
      expect(await screen.findByRole("rowheader", { name: "Panzer IV" })).toBeVisible();

      await user.click(screen.getByRole("combobox", { name: "3D attachment" }));
      expect(await screen.findByRole("option", { name: /Field crate/i })).toHaveAttribute(
        "aria-disabled",
        "true",
      );
      await user.click(screen.getByRole("option", { name: /Tool box/i }));
      await user.click(screen.getByRole("button", { name: "Grant attachment" }));

      const compatible = screen.getByRole("combobox", { name: "Tank for stat tracker" });
      await user.click(compatible);
      await user.click(await screen.findByRole("option", { name: "T1 Cunningham" }));
      await user.click(screen.getByRole("combobox", { name: "Stat tracker" }));
      expect(await screen.findByRole("option", { name: /Victories/i })).toBeVisible();
      expect(screen.queryByRole("option", { name: /Unrelated counter/i })).toBeNull();
      await user.click(screen.getByRole("option", { name: /Victories/i }));
      await user.click(screen.getByRole("button", { name: "Grant stat tracker" }));
      expect(
        await screen.findByText("Grant applied. A live garage update was queued."),
      ).toBeVisible();

      expect(grants.map((item) => item.body)).toEqual([
        { kind: "currency", currency: "credits", amount: 50 },
        { kind: "currency", currency: "credits", amount: 50 },
        { kind: "vehicle", vehicle: 813 },
        { kind: "attachment", id: 13, count: 1 },
        { kind: "stat_tracker", vehicle: 209, id: 37, count: 1 },
      ]);
      const failure = telemetry.expectRequest(
        grants[0].trace,
        "web.admin.grant",
        "/api/admin/players/{id}/grants",
        503,
      );
      expect(failure.http?.events).toEqual(
        expect.arrayContaining([expect.objectContaining({ name: "exception" })]),
      );
      const success = telemetry.expectRequest(
        grants[4].trace,
        "web.admin.grant",
        "/api/admin/players/{id}/grants",
        200,
      );
      expect(success.parent?.attributes).toMatchObject({
        "input.grant.kind": "stat_tracker",
        "output.delivery": "queued_for_garage",
      });
    } finally {
      await telemetry.stop();
    }
  });

  it("grants 2D and 3D styles, crew skins and special recruits with traced requests", async () => {
    const telemetry = captureTraces();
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
    try {
      const { user } = openAdmin(true);
      await user.click(await screen.findByRole("tab", { name: "Admin" }));
      await user.click(await screen.findByText(player.display_name));
      for (const [label, name] of [
        ["2D style", /Black Widow \(France\)/],
        ["3D style", /Proserpina \(Carro da Combattimento 45 t\)/],
        ["Crew skin", /Birthday Skill4ltu/],
        ["Special recruit", /Miho Nishizumi/],
      ] as const) {
        const picker = await screen.findByRole("combobox", { name: label });
        await user.click(picker);
        if (label === "Special recruit") await user.type(picker, "Miho");
        if (label === "2D style") await user.type(picker, "France");
        if (label === "3D style") await user.type(picker, "Carro");

        await user.click(await screen.findByRole("option", { name }));
        await user.click(screen.getByRole("button", { name: new RegExp(`^Grant ${label}$`, "i") }));
        if (label !== "Special recruit")
          expect(await screen.findByText(/Grant applied/)).toBeVisible();
      }
      expect(await screen.findByText("The player's barracks are full.")).toBeVisible();
      expect(screen.getByRole("combobox", { name: "Country" })).toHaveTextContent("Germany");
      await user.click(screen.getByRole("button", { name: "Grant special recruit" }));
      expect(await screen.findByText(/Grant applied/)).toBeVisible();
      await user.type(screen.getByRole("combobox", { name: "Special recruit" }), "Miho");
      expect(await screen.findByRole("option", { name: /Miho Nishizumi/ })).toHaveAttribute(
        "aria-disabled",
        "true",
      );
      const recruitPicker = screen.getByRole("combobox", { name: "Special recruit" });
      await user.clear(recruitPicker);
      await user.type(recruitPicker, "Birthday14");
      await user.click(await screen.findByRole("option", { name: "Birthday14 cat" }));
      const grantRecruit = screen.getByRole("button", { name: "Grant special recruit" });
      expect(grantRecruit).toBeDisabled();
      await user.click(screen.getByRole("combobox", { name: "Country" }));
      expect(screen.getByRole("option", { name: "France · Owned" })).toHaveAttribute(
        "aria-disabled",
        "true",
      );
      await user.click(screen.getByRole("option", { name: "Germany" }));
      await user.click(grantRecruit);
      expect(await screen.findByText(/Grant applied/)).toBeVisible();
      expect(grants.map(({ body }) => body)).toEqual([
        { kind: "style2d", id: 36, count: 1 },
        { kind: "style3d", id: 506, count: 1 },
        { kind: "crew_skin", id: 197, count: 1 },
        { kind: "special_recruit", id: 74 },
        { kind: "special_recruit", id: 74 },
        { kind: "special_recruit", id: 191 },
      ]);
      for (const [index, { body, trace }] of grants.entries()) {
        const grant = telemetry.expectRequest(
          trace,
          "web.admin.grant",
          "/api/admin/players/{id}/grants",
          index === 3 ? 409 : 200,
        );
        expect(grant.parent?.attributes["input.grant.kind"]).toBe(body.kind);
      }
    } finally {
      await telemetry.stop();
    }
  });

  it("grants Components, crew books, and equipment from the player garage", async () => {
    const telemetry = captureTraces();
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

    try {
      const { user } = openAdmin(true);
      await user.click(await screen.findByRole("tab", { name: "Admin" }));
      await user.click(await screen.findByText(player.display_name));
      const components = await screen.findByText("Experimental Equipment components", {
        selector: "dt",
      });
      expect(components.nextElementSibling).toHaveTextContent("40");
      expect(
        screen.queryByRole("heading", { name: "Grant Experimental Equipment Components" }),
      ).not.toBeInTheDocument();
      await user.click(screen.getByRole("combobox", { name: "Resource" }));
      await user.click(
        await screen.findByRole("option", { name: "Experimental Equipment components" }),
      );
      const amount = screen.getByRole("textbox", { name: "Amount to add" });
      await user.type(amount, "2147483647");
      await user.click(screen.getByRole("button", { name: "Grant resource" }));
      expect(
        await screen.findByText("The grant would exceed the supported balance limit."),
      ).toBeVisible();
      await user.clear(amount);
      await user.type(amount, "125");
      await user.click(screen.getByRole("button", { name: "Grant resource" }));
      expect(await screen.findByText("165", { selector: "dd" })).toBe(
        components.nextElementSibling,
      );

      for (const { picker, button, name, initial, count } of [
        { picker: "Crew book", button: "Grant crew book", name: book.name, initial: 2, count: 3 },
        {
          picker: "Experimental Equipment",
          button: "Grant equipment",
          name: equipment.name,
          initial: 0,
          count: 2,
        },
      ]) {
        const select = screen.getByRole("combobox", { name: picker });
        await user.type(select, name.slice(0, 8));
        await user.click(
          await screen.findByRole("option", { name: (label) => label.startsWith(name) }),
        );
        expect(select).toHaveValue(name);
        const copies = screen.getByRole("textbox", {
          name: "Copies to add",
          description: new RegExp(`^${initial} in depot`),
        });
        await user.clear(copies);
        await user.type(copies, "101");
        const submit = screen.getByRole("button", { name: button });
        expect(submit).toBeDisabled();
        await user.clear(copies);
        await user.type(copies, String(count));
        await user.click(submit);
        expect(
          await screen.findByText(`${initial + count} in depot · Up to 100 per grant`),
        ).toBeVisible();
      }

      const bounty = within(screen.getByRole("form", { name: "Grant Bounty Equipment" }));
      const bountyPicker = bounty.getByRole("combobox", { name: "Bounty Equipment" });
      await user.click(bountyPicker);
      expect(await screen.findByRole("option", { name: /Drive · Basic/ })).toBeVisible();
      await user.click(screen.getByRole("option", { name: /Drive · Upgraded/ }));
      expect(bountyPicker).toHaveValue(upgraded.name);
      await user.click(bounty.getByRole("button", { name: "Grant Bounty Equipment" }));
      expect(await bounty.findByText("1 in depot · Up to 100 per grant")).toBeVisible();

      const improvedForm = within(screen.getByRole("form", { name: "Grant Improved Equipment" }));
      const improvedPicker = improvedForm.getByRole("combobox", { name: "Improved Equipment" });
      await user.type(improvedPicker, "Compressor");
      await user.click(await screen.findByRole("option", { name: /^Improved Compressor/ }));
      await user.click(improvedForm.getByRole("button", { name: "Grant Improved Equipment" }));
      expect(await improvedForm.findByText("1 in depot · Up to 100 per grant")).toBeVisible();

      expect(grants.map(({ body }) => body)).toEqual([
        { kind: "currency", currency: "equipment_components", amount: 2147483647 },
        { kind: "currency", currency: "equipment_components", amount: 125 },
        { kind: "crew_book", id: book.id, count: 3 },
        { kind: "experimental_equipment", id: equipment.id, count: 2 },
        { kind: "bounty_equipment", id: upgraded.id, count: 1 },
        { kind: "improved_equipment", id: improved.id, count: 1 },
      ]);
      for (const [grant, status, expected] of [
        [
          grants[0],
          422,
          { "input.grant.currency": "equipment_components", "input.amount": 2147483647 },
        ],
        [
          grants[1],
          200,
          {
            "input.grant.currency": "equipment_components",
            "output.delivery": "queued_for_garage",
          },
        ],
        [grants[2], 200, { "input.item": book.id, "input.count": 3 }],
        [grants[3], 200, { "input.item": equipment.id, "input.count": 2 }],
        [grants[4], 200, { "input.item": upgraded.id, "input.count": 1 }],
        [grants[5], 200, { "input.item": improved.id, "input.count": 1 }],
      ] as const) {
        const trace = telemetry.expectRequest(
          grant.trace,
          "web.admin.grant",
          "/api/admin/players/{id}/grants",
          status,
        );
        expect(trace.parent?.attributes).toMatchObject({
          "input.grant.kind": grant.body.kind,
          ...expected,
        });
      }
    } finally {
      await telemetry.stop();
    }
  });
});

it("starts Training with players and a customized bot", { timeout: 15_000 }, async () => {
  localStorage.setItem(lastBattleKey, "{invalid");
  const telemetry = captureTraces();
  const posts: { trace: string | null; body: unknown }[] = [];
  let connectorTrace: string | null = null;
  let connected = false;
  let optionsTrace: string | null = null;
  const loadoutTraces: (string | null)[] = [];
  let wingmateBusy = false;
  let ownedTrace: string | null = null;
  const stockAmmo = [
    { id: 401, name: "UBR-354A", default_count: 77 },
    { id: 402, name: "UOF-354M", default_count: 0 },
  ];
  const module = (id: number, name: string, weight: number, max_weight: number | null = null) => ({
    id,
    name,
    weight,
    max_weight,
  });
  const loadoutOptions = {
    equipment_slots: 3,
    consumable_slots: 3,
    equipment: [{ id: 120, name: "Improved Hardening" }],
    consumables: [{ id: 121, name: "Small Repair Kit" }],
    crew: [
      { name: "Commander", perks: [{ id: 9, name: "Brothers in Arms" }] },
      { name: "Driver", perks: [] },
    ],
    stock_hit_points: 450,
    ammunition_capacity: 77,
    ammunition: stockAmmo,
    hull_weight: 0,
    equipment_health_factors: { 120: [1.12, 1.1, 1.1] },
    consumable_health_factors: {},
    stock_modules: {
      Chassis: 601,
      Turret: 701,
      Gun: 801,
      Engine: 901,
      FuelTank: 1001,
      Radio: 1101,
    },
    modules: {
      Chassis: [
        module(601, "Stock suspension", 0, 500),
        module(602, "Upgraded suspension", 0, 600),
      ],
      Turret: [module(701, "Stock turret", 200), module(702, "Upgraded turret", 250)],
      Gun: [module(801, "Stock gun", 120), module(802, "Upgraded gun", 120)],
      Engine: [module(901, "Stock engine", 180), module(902, "Upgraded engine", 180)],
      FuelTank: [module(1001, "Stock fuel tank", 0)],
      Radio: [module(1101, "Stock radio", 0)],
    },
    weapons: [
      { turret: 701, gun: 801, hit_points: 450, ammunition_capacity: 77, ammunition: stockAmmo },
      {
        turret: 702,
        gun: 802,
        hit_points: 500,
        ammunition_capacity: 45,
        ammunition: [{ id: 403, name: "UBR-350A", default_count: 45 }],
      },
    ],
  };
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, ({ request }) => {
      optionsTrace = request.headers.get("traceparent");
      return HttpResponse.json({
        maps: [{ id: 5, name: "Prokhorovka · Standard Battle" }],
        limits: {
          max_entrants: 3,
          min_duration_seconds: 480,
          max_duration_seconds: 1200,
          duration_step_seconds: 120,
          default_duration_seconds: 960,
        },
        players: [
          {
            id: 123,
            name: "Commander",
            vehicles: [
              { id: 208, name: "FT", unavailable_reason: "Crew incomplete" },
              { id: 209, name: "T1 Cunningham" },
              { id: 211, name: "T-100" },
              { id: 212, name: "T-2" },
            ],
          },
          {
            id: 124,
            name: "Wingmate",
            unavailable_reason: wingmateBusy ? "In battle" : null,
            vehicles: [{ id: 210, name: "T-34" }],
          },
          { id: 125, name: "Scout", unavailable_reason: "In battle", vehicles: [] },
        ],
        observer_available: true,
        bot_connectors: connected ? [quickyBabyConnector] : [],
        custom_vehicles: [
          { id: 82, key: "ussr:T-100", name: "T-100", tier: 10 },
          { id: 81, key: "ussr:R04_T-34", name: "T-34", tier: 5 },
          { id: 83, key: "ussr:T-2", name: "T-2", tier: 2 },
        ],
        parameters: [
          {
            key: "spotting_retention_ticks",
            label: "Spotted retention (100 ms ticks)",
            group: "Spotting",
            default: 100,
            min: 0,
            max: 4_294_967_295,
            integer: true,
          },
          {
            key: "track_step_height_scale",
            label: "Maximum obstacle height (multiple of track or wheel height)",
            group: "Hull physics",
            default: 1,
            min: 0,
            max: 3.4028234663852886e38,
            integer: false,
          },
          {
            key: "suspension_frequency_hz",
            label: "Suspension frequency (Hz)",
            group: "Hull physics",
            default: 3,
            min: 0,
            max: 3.4028234663852886e38,
            integer: false,
          },
          {
            key: "countdown_seconds",
            label: "Countdown (seconds)",
            group: "Round timing",
            default: 10,
            min: 0,
            max: 429_496_729,
            integer: true,
          },
          {
            key: "gravity_mps2",
            label: "Gravity (m/s²)",
            group: "Vehicle movement",
            default: 9.81,
            min: -30_198_988,
            max: 30_198_988,
            integer: false,
          },
        ],
      });
    }),
    http.get(`${origin}/battles/bot-connectors`, ({ request }) => {
      connectorTrace = request.headers.get("traceparent");
      return HttpResponse.json(connected ? [quickyBabyConnector] : []);
    }),
    http.get(`${origin}/battles/vehicles/81`, ({ request }) => {
      loadoutTraces.push(request.headers.get("traceparent"));
      return HttpResponse.json(loadoutOptions);
    }),
    http.get(`${origin}/battles/players/124/vehicles/210`, ({ request }) => {
      ownedTrace = request.headers.get("traceparent");
      return HttpResponse.json({
        ...loadoutOptions,
        equipped_hit_points: 510,
        current: {
          vehicle: 81,
          modules: loadoutOptions.stock_modules,
          equipment: [120],
          consumables: [121],
          crew_perks: [[9], []],
          crew_perk_efficiency: [62, 100],
          ammunition: [
            [401, 8],
            [402, 6],
          ],
        },
      });
    }),
    http.post(`${origin}/battles`, async ({ request }) => {
      expect(request.headers.get("x-wot-admin")).toBe("1");
      posts.push({ trace: request.headers.get("traceparent"), body: await request.json() });
      if (posts.length === 1) {
        wingmateBusy = true;
        return HttpResponse.json(
          { message: "A selected player is no longer available." },
          { status: 409 },
        );
      }
      return HttpResponse.json({ battle_id: 7, players_handed_off: 2 });
    }),
  );
  try {
    const { user } = openAdmin(true);
    await user.click(await screen.findByRole("tab", { name: "Admin" }));
    await user.click(await screen.findByRole("link", { name: "Battles" }));
    await user.selectOptions(
      await screen.findByLabelText("Map and battle type"),
      "Prokhorovka · Standard Battle",
    );
    const duration = screen.getByRole("spinbutton", { name: "Battle duration (minutes)" });
    expect(duration).toHaveValue(16);
    const parameters = screen.getByRole("button", { name: "Battle parameters" });
    expect(parameters).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("spinbutton", { name: "Countdown (seconds)" })).toBeNull();
    expect(duration).toHaveAttribute("min", "8");
    expect(duration).toHaveAttribute("max", "20");
    expect(duration).toHaveAttribute("step", "2");
    const playerPicker = screen.getByRole("combobox", { name: "Add connected player" });
    await user.type(playerPicker, "Scout");
    await user.click(await screen.findByRole("option", { name: "Scout · In battle" }));
    expect(screen.getByText(/Cannot start while Scout/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "Remove Scout" }));
    for (const name of ["Commander", "Wingmate"]) {
      const picker = screen.getByRole("combobox", { name: "Add connected player" });
      await user.clear(picker);
      await user.type(picker, name);
      await user.click(await screen.findByRole("option", { name }));
    }
    const commanderVehicle = screen.getByLabelText("Vehicle for Commander");
    await user.click(commanderVehicle);
    const garageOptions = within(await screen.findByRole("listbox"));
    expect(garageOptions.getAllByRole("option").map((option) => option.textContent)).toEqual([
      "FT · Crew incomplete",
      "Observer",
      "T1 Cunningham",
      "T-2",
      "T-100",
    ]);
    const unreadyTank = garageOptions.getByRole("option", { name: "FT · Crew incomplete" });
    expect(unreadyTank).toHaveAttribute("aria-disabled", "true");
    expect(commanderVehicle).toHaveValue("T1 Cunningham");
    await user.keyboard("{Escape}");
    expect(screen.getByRole("button", { name: "Start battle" })).toBeDisabled();
    const chooseCustom = () =>
      user.click(screen.getByRole("button", { name: "Choose custom tank for Commander" }));
    await chooseCustom();
    expect(screen.queryByLabelText("Vehicle for Commander", { exact: true })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Show owned tanks for Commander" }));
    expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T1 Cunningham");
    await chooseCustom();
    const customize = screen.getByRole("button", { name: "Customize tank for Commander" });
    expect(customize).toBeDisabled();
    await user.type(screen.getByRole("combobox", { name: "Custom vehicle for Commander" }), "34");
    expect(within(await screen.findByRole("listbox")).getAllByRole("option")).toHaveLength(1);
    await user.click(
      within(await screen.findByRole("listbox")).getByRole("option", { name: "T-34" }),
    );
    await user.click(customize);
    const playerDialog = within(await screen.findByRole("dialog", { name: "Customize Commander" }));
    expect(await playerDialog.findByLabelText("Gun", { exact: true })).toHaveValue("801");
    expect(playerDialog.getByRole("spinbutton", { name: "Hit points" })).toHaveAttribute(
      "placeholder",
      "450",
    );
    expect(playerDialog.getByText("77 / 77 rounds")).toBeVisible();
    expect(playerDialog.getByText("Module weight 500 / 500 kg")).toBeVisible();
    const applyPlayer = playerDialog.getByRole("button", { name: "Apply loadout" });
    await user.selectOptions(
      playerDialog.getByLabelText("Turret", { exact: true }),
      "Upgraded turret",
    );
    expect(playerDialog.getByLabelText("Gun", { exact: true })).toHaveValue("802");
    const upgradedAmmo = playerDialog.getByRole("spinbutton", { name: "UBR-350A rounds" });
    expect(upgradedAmmo).toHaveValue(45);
    expect(upgradedAmmo).toHaveAttribute("max", "45");
    expect(playerDialog.getByText("45 / 45 rounds")).toBeVisible();
    expect(playerDialog.getByRole("spinbutton", { name: "Hit points" })).toHaveAttribute(
      "placeholder",
      "500",
    );
    expect(playerDialog.getByRole("alert")).toHaveTextContent("Module weight 550 / 500 kg");
    expect(applyPlayer).toBeDisabled();
    await user.selectOptions(
      playerDialog.getByLabelText("Suspension", { exact: true }),
      "Upgraded suspension",
    );
    expect(playerDialog.getByText("Module weight 550 / 600 kg")).toBeVisible();
    expect(applyPlayer).toBeEnabled();
    await user.type(playerDialog.getByRole("spinbutton", { name: "Hit points" }), "700");
    const rammingDealt = playerDialog.getByRole("spinbutton", {
      name: "Ramming damage dealt multiplier",
    });
    await user.type(rammingDealt, "-1");
    expect(applyPlayer).toBeDisabled();
    await user.clear(rammingDealt);
    await user.type(rammingDealt, "1.5");
    await user.type(
      playerDialog.getByRole("spinbutton", { name: "Ramming damage received multiplier" }),
      "0",
    );

    await user.click(applyPlayer);
    await user.click(screen.getByRole("button", { name: "Show owned tanks for Commander" }));
    expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T1 Cunningham");
    await chooseCustom();
    expect(screen.getByRole("combobox", { name: "Custom vehicle for Commander" })).toHaveValue(
      "T-34",
    );
    await user.click(screen.getByRole("button", { name: "Customize tank for Wingmate" }));
    const ownedDialog = within(await screen.findByRole("dialog", { name: "Customize Wingmate" }));
    expect(await ownedDialog.findByLabelText("Gun", { exact: true })).toHaveValue("801");
    expect(ownedDialog.getByRole("spinbutton", { name: "Hit points" })).toHaveValue(510);
    expect(ownedDialog.getByRole("spinbutton", { name: "UBR-354A rounds" })).toHaveValue(8);
    expect(ownedDialog.getByLabelText("Equipment slot 1")).toHaveValue("120");
    expect(ownedDialog.getByLabelText("Consumable slot 1")).toHaveValue("121");
    expect(
      ownedDialog.getByRole("slider", { name: "Commander perk efficiency (seat 1)" }),
    ).toHaveAttribute("aria-valuetext", "62%");
    expect(ownedDialog.getByText("Brothers in Arms")).toBeVisible();
    await user.selectOptions(
      ownedDialog.getByLabelText("Suspension", { exact: true }),
      "Upgraded suspension",
    );
    await user.selectOptions(
      ownedDialog.getByLabelText("Turret", { exact: true }),
      "Upgraded turret",
    );
    expect(ownedDialog.getByRole("spinbutton", { name: "Hit points" })).toHaveValue(560);
    expect(ownedDialog.getByRole("spinbutton", { name: "UBR-350A rounds" })).toHaveValue(45);
    await user.selectOptions(
      ownedDialog.getByLabelText("Engine", { exact: true }),
      "Upgraded engine",
    );
    await user.click(ownedDialog.getByRole("button", { name: "Apply loadout" }));
    await user.click(screen.getByRole("button", { name: "Add bot" }));
    expect(screen.getByRole("button", { name: "Add bot" })).toBeDisabled();
    expect(screen.getByText(/Up to 3 entrants/)).toBeVisible();
    const behavior = screen.getByRole("combobox", { name: "Behavior for Bot 1" });
    expect(behavior).toHaveDisplayValue("Stationary");
    expect(
      within(behavior)
        .getAllByRole("option")
        .map((option) => option.textContent),
    ).toEqual(["Stationary"]);
    connected = true;
    await within(behavior).findByRole("option", { name: "QuickyBaby" }, { timeout: 4500 });
    await user.selectOptions(behavior, "QuickyBaby");
    await user.click(screen.getByRole("combobox", { name: "Vehicle for Bot 1" }));
    expect(
      within(await screen.findByRole("listbox"))
        .getAllByRole("option")
        .map((option) => option.textContent),
    ).toEqual(["T-2", "T-34", "T-100"]);
    await user.click(
      within(await screen.findByRole("listbox")).getByRole("option", { name: "T-34" }),
    );
    await user.click(screen.getByRole("button", { name: "Customize Bot 1" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Customize Bot 1" }));
    await user.selectOptions(
      await dialog.findByLabelText("Equipment slot 1"),
      "Improved Hardening",
    );
    await user.selectOptions(dialog.getByLabelText("Consumable slot 1"), "Small Repair Kit");
    const hp = dialog.getByRole("spinbutton", { name: "Hit points" });
    const commander = dialog.getByRole("slider", { name: "Commander perk efficiency (seat 1)" });
    const driver = dialog.getByRole("slider", { name: "Driver perk efficiency (seat 2)" });
    const ap = dialog.getByRole("spinbutton", { name: "UBR-354A rounds" });
    const he = dialog.getByRole("spinbutton", { name: "UOF-354M rounds" });
    const apply = dialog.getByRole("button", { name: "Apply loadout" });
    expect(hp).toHaveAttribute("placeholder", "510");
    expect(dialog.getByLabelText("Engine", { exact: true })).toHaveValue("901");
    await user.selectOptions(dialog.getByLabelText("Engine", { exact: true }), "Upgraded engine");
    expect(commander).toHaveAttribute("aria-valuetext", "100%");
    expect(driver).toHaveAttribute("aria-valuetext", "100%");
    expect(ap).toHaveValue(77);
    expect(he).toHaveValue(0);
    await user.type(hp, "650");
    commander.focus();
    await user.keyboard("{Home}{ArrowRight}");
    expect(commander).toHaveAttribute("aria-valuetext", "1%");
    await user.keyboard("{Home}");
    expect(commander).toHaveAttribute("aria-valuetext", "0%");
    expect(driver).toHaveAttribute("aria-valuetext", "100%");
    await user.clear(he);
    await user.type(he, "1");
    expect(dialog.getByText("78 / 77 rounds · over capacity")).toBeVisible();
    expect(apply).toBeDisabled();
    await user.clear(ap);
    await user.type(ap, "25");
    await user.clear(he);
    await user.type(he, "0");
    await user.click(dialog.getByRole("combobox", { name: "Commander perks (seat 1)" }));
    await user.click(await screen.findByRole("option", { name: "Brothers in Arms" }));
    await user.click(apply);
    await user.click(screen.getByRole("button", { name: "Customize Bot 1" }));
    const saved = within(await screen.findByRole("dialog", { name: "Customize Bot 1" }));
    expect(await saved.findByRole("spinbutton", { name: "Hit points" })).toHaveValue(650);
    expect(
      saved.getByRole("slider", { name: "Commander perk efficiency (seat 1)" }),
    ).toHaveAttribute("aria-valuetext", "0%");
    expect(saved.getByRole("spinbutton", { name: "UBR-354A rounds" })).toHaveValue(25);
    await user.click(saved.getByRole("button", { name: "Cancel" }));
    const start = screen.getByRole("button", { name: "Start battle" });
    for (const value of ["6", "22", "11", "15.5"]) {
      await user.clear(duration);
      await user.type(duration, value);
      expect(start).toBeDisabled();
    }
    await user.clear(duration);
    await user.type(duration, "10");
    await user.click(parameters);
    const countdown = screen.getByRole("spinbutton", { name: "Countdown (seconds)" });
    expect(countdown).toHaveValue(10);
    const retention = screen.getByRole("spinbutton", { name: "Spotted retention (100 ms ticks)" });
    expect(retention).toHaveValue(100);
    await user.clear(retention);
    await user.type(retention, "4294967296");
    expect(start).toBeDisabled();
    await user.clear(retention);
    await user.type(retention, "4294967295");
    await user.clear(countdown);
    await user.type(countdown, "61");
    expect(start).toBeEnabled();
    expect(screen.queryByRole("combobox", { name: "Hull physics model" })).not.toBeInTheDocument();
    const suspension = screen.getByRole("spinbutton", { name: "Suspension frequency (Hz)" });
    expect(suspension).toHaveValue(3);
    await user.clear(suspension);
    await user.type(suspension, "24");
    const obstacleHeight = screen.getByRole("spinbutton", { name: /Maximum obstacle height/ });
    expect(obstacleHeight).toHaveValue(1);
    await user.clear(obstacleHeight);
    await user.type(obstacleHeight, "0.75");
    const gravity = screen.getByRole("spinbutton", { name: "Gravity (m/s²)" });
    await user.clear(gravity);
    await user.type(gravity, "-42.125");
    await user.click(parameters);
    expect(parameters).toHaveAttribute("aria-expanded", "false");
    await user.click(screen.getByRole("button", { name: "Show owned tanks for Commander" }));
    const garageVehicle = screen.getByRole("combobox", { name: "Vehicle for Commander" });
    await user.clear(garageVehicle);
    await user.type(garageVehicle, "obser");
    await user.click(await screen.findByRole("option", { name: "Observer" }));
    for (const name of ["Commander", "Wingmate"]) {
      await user.selectOptions(
        screen.getByRole("combobox", { name: `Tactical unit for ${name}` }),
        "1",
      );
    }
    await user.click(start);
    expect(await screen.findByText("A selected player is no longer available.")).toBeVisible();
    expect(posts[0]?.body).toHaveProperty("players.0", {
      account_id: 123,
      team: 1,
      tactical_unit: 1,
      inventory_id: null,
    });
    await user.click(screen.getByRole("button", { name: "Choose custom tank for Commander" }));
    await user.click(screen.getByRole("button", { name: "Refresh players" }));
    expect(await screen.findByText("In battle", { exact: true })).toBeVisible();
    expect(screen.getByLabelText("Vehicle for Wingmate")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Start battle" })).toBeDisabled();
    wingmateBusy = false;
    await user.click(screen.getByRole("button", { name: "Refresh players" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Start battle" })).toBeEnabled());
    await user.click(screen.getByRole("button", { name: "Start battle" }));
    expect(await screen.findByText("Battle started.")).toBeVisible();
    expect(posts).toHaveLength(2);
    expect(posts[1]?.body).toEqual({
      arena_type: 5,
      duration_seconds: 600,
      parameters: {
        countdown_seconds: 61,
        spotting_retention_ticks: 4_294_967_295,
        suspension_frequency_hz: 24,
        track_step_height_scale: 0.75,
        gravity_mps2: -42.125,
      },
      players: [
        {
          account_id: 123,
          team: 1,
          tactical_unit: 1,
          inventory_id: null,
          loadout: {
            vehicle: 81,
            equipment: [],
            consumables: [],
            crew_perks: [],
            modules: { Chassis: 602, Turret: 702, Gun: 802 },
            hit_points: 700,
            ramming_dealt_multiplier: 1.5,
            ramming_received_multiplier: 0,
          },
        },
        {
          account_id: 124,
          team: 1,
          tactical_unit: 1,
          inventory_id: 210,
          owned_overrides: {
            vehicle: 81,
            modules: {
              ...loadoutOptions.stock_modules,
              Chassis: 602,
              Turret: 702,
              Gun: 802,
              Engine: 902,
            },
            equipment: [120],
            consumables: [121],
            crew_perks: [[9], []],
            crew_perk_efficiency: [62, 100],
            ammunition: [[403, 45]],
          },
        },
      ],
      bots: [
        {
          team: 2,
          behavior: "connector",
          connector_id: quickyBabyConnector.id,
          loadout: {
            vehicle: 81,
            equipment: [120],
            consumables: [121],
            crew_perks: [[9], null],
            crew_perk_efficiency: [0, null],
            modules: { Engine: 902 },
            hit_points: 650,
            ammunition: [
              [401, 25],
              [402, 0],
            ],
          },
        },
      ],
    });
    const accepted = posts[1]?.body as Record<string, unknown> & {
      bots: { loadout: unknown }[];
    };
    expect(battleEntries("history")[0]?.setup).toMatchObject({
      players: accepted.players,
      arena_type: accepted.arena_type,
      duration_seconds: accepted.duration_seconds,
      parameters: accepted.parameters,
      bots: [
        {
          loadout: accepted.bots[0]?.loadout,
          team: 2,
          behavior: "connector",
          connector_name: "QuickyBaby",
        },
      ],
    });
    const connectorRequest = telemetry.expectRequest(
      connectorTrace,
      "web.admin.bot_connectors",
      "/api/admin/battles/bot-connectors",
      200,
    );
    expect(connectorRequest.parent?.attributes["output.bots.connector_count"]).toBe(1);
    telemetry.expectRequest(optionsTrace, "web.admin.battle_options", "/api/admin/battles", 200);
    expect(loadoutTraces).toHaveLength(5);
    telemetry.expectRequest(
      ownedTrace,
      "web.admin.owned_battle_loadout",
      "/api/admin/battles/players/{account}/vehicles/{inventory}",
      200,
    );
    for (const trace of loadoutTraces) {
      telemetry.expectRequest(
        trace,
        "web.admin.battle_loadout",
        "/api/admin/battles/vehicles/{vehicle}",
        200,
      );
    }
    telemetry.expectRequest(
      posts[0]?.trace ?? null,
      "web.admin.start_battle",
      "/api/admin/battles",
      409,
    );
    const { http, parent } = telemetry.expectRequest(
      posts[1]?.trace ?? null,
      "web.admin.start_battle",
      "/api/admin/battles",
      200,
    );
    const workflow = telemetry
      .spans()
      .find((span) => span.spanContext().spanId === parent?.parentSpanContext?.spanId);
    expect(workflow?.name).toBe("web.admin.launch_battle_setup");
    expect(
      telemetry.spans().find((span) => span.name === "web.admin.record_battle_start")
        ?.parentSpanContext?.spanId,
    ).toBe(workflow?.spanContext().spanId);
    expect(http?.attributes["ddd.bounded_context.name"]).toBe("player_administration");
    expect(parent?.attributes).toMatchObject({
      "ddd.bounded_context.name": "player_administration",
      "input.arena_type_id": 5,
      "input.round_length.seconds": 600,
      "input.battle.parameters.count": 5,
      "input.players.count": 2,
      "input.players.custom_loadout_count": 1,
      "input.players.tactical_unit_member_count": 2,
      "input.players.owned_override_count": 1,
      "input.bots.count": 1,
      "input.bots.connector_count": 1,
      "output.battle.id": 7,
    });
  } finally {
    localStorage.clear();
    await telemetry.stop();
  }
});

it("highlights both rejected spotting ranges and launches after either one is corrected", async () => {
  const telemetry = captureTraces();
  const proximity = "spotting_proximity_metres";
  const near = "spotting_near_metres";
  const message = "Proximity spotting range must be less than near spotting range.";
  const parameter = (key: string, label: string, value: number) => ({
    key,
    label,
    default: value,
    group: "Spotting",
    min: 0,
    max: 1000,
    integer: false,
  });
  const traces: (string | null)[] = [];
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, () =>
      HttpResponse.json({
        maps: [{ id: 5, name: "Prokhorovka" }],
        limits: {
          max_entrants: 30,
          min_duration_seconds: 300,
          max_duration_seconds: 1800,
          duration_step_seconds: 60,
          default_duration_seconds: 900,
        },
        players: [{ id: 123, name: "Commander", vehicles: [] }],
        custom_vehicles: [{ id: 81, name: "T-34" }],
        bot_connectors: [],
        parameters: [
          parameter(proximity, "Proximity range", 50),
          parameter(near, "Near range", 150),
        ],
        observer_available: false,
      }),
    ),
    http.get(`${origin}/battles/bot-connectors`, () => HttpResponse.json([])),
    http.post(`${origin}/battles`, async ({ request }) => {
      traces.push(request.headers.get("traceparent"));
      const body = (await request.json()) as { parameters: Record<string, number> };
      if (body.parameters[proximity] === 200) {
        return HttpResponse.json(
          { message, errors: { [proximity]: message, [near]: message } },
          { status: 400 },
        );
      }
      return HttpResponse.json({ battle_id: 7, players_handed_off: 1 });
    }),
  );
  try {
    await storeEntry("history", {
      name: "Saved battle",
      mapName: "Prokhorovka",
      setup: {
        arena_type: 5,
        duration_seconds: 600,
        parameters: { [proximity]: 200 },
        bots: [{ team: 2, behavior: "stationary", loadout: { vehicle: 81 } }],
        players: [
          {
            account_id: 123,
            name: "Commander",
            team: 1,
            inventory_id: null,
            loadout: { vehicle: 81 },
          },
        ],
      },
    });
    const { user } = openAdmin(true);
    await user.click(await screen.findByRole("tab", { name: "Admin" }));
    await user.click(await screen.findByRole("link", { name: "Battles" }));
    const launch = await screen.findByRole("button", { name: "Start battle" });
    await waitFor(() => expect(launch).toBeEnabled());
    await user.click(launch);
    const changed = await screen.findByRole("spinbutton", { name: "Proximity range" });
    const other = screen.getByRole("spinbutton", { name: "Near range" });
    for (const field of [changed, other]) {
      expect(field).toBeInvalid();
      expect(field).toHaveAccessibleDescription(message);
    }
    expect(launch).toBeDisabled();
    await user.clear(changed);
    await user.type(changed, "50");
    expect(other).toBeValid();
    await user.click(launch);
    expect(await screen.findByText("Battle started.")).toBeVisible();
    for (const [index, status] of [400, 200].entries()) {
      const { parent } = telemetry.expectRequest(
        traces[index] ?? null,
        "web.admin.start_battle",
        "/api/admin/battles",
        status,
      );
      const workflow = telemetry
        .spans()
        .find((span) => span.spanContext().spanId === parent?.parentSpanContext?.spanId);
      expect(workflow?.name).toBe("web.admin.launch_battle_setup");
    }
  } finally {
    localStorage.clear();
    await telemetry.stop();
  }
});

it("saves and launches restored owned, custom and bot ammunition without opening the editor", async () => {
  const telemetry = captureTraces();
  const ammunition = [{ id: 403, name: "UBR-350A", default_count: 45 }];
  const expectedRounds = [[403, 45]];
  const catalog = {
    stock_modules: { Turret: 702, Gun: 801 },
    modules: {},
    weapons: [{ turret: 702, gun: 802, ammunition_capacity: 45, ammunition, hit_points: 500 }],
    crew: [],
  };
  const customTraces: (string | null)[] = [];
  let catalogAvailable = true;
  let launch: unknown;
  let launchTrace: string | null = null;
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, () =>
      HttpResponse.json({
        maps: [{ id: 5, name: "Prokhorovka" }],
        limits: {
          max_entrants: 30,
          min_duration_seconds: 300,
          max_duration_seconds: 1800,
          duration_step_seconds: 60,
          default_duration_seconds: 900,
        },
        players: [
          { id: 123, name: "Commander", vehicles: [{ id: 209, name: "T-34" }] },
          { id: 124, name: "Wingmate", vehicles: [] },
        ],
        custom_vehicles: [{ id: 81, name: "T-34" }],
        bot_connectors: [quickyBabyConnector],
        parameters: [],
        observer_available: false,
      }),
    ),
    http.get(`${origin}/battles/bot-connectors`, () => HttpResponse.json([quickyBabyConnector])),
    http.get(`${origin}/battles/players/123/vehicles/209`, () =>
      HttpResponse.json({ ...catalog, current: { vehicle: 81, ammunition: [[403, 3]] } }),
    ),
    http.get(`${origin}/battles/vehicles/81`, ({ request }) => {
      customTraces.push(request.headers.get("traceparent"));
      return catalogAvailable
        ? HttpResponse.json(catalog)
        : HttpResponse.json({ message: "Loadout catalog unavailable." }, { status: 503 });
    }),
    http.post(`${origin}/battles`, async ({ request }) => {
      launch = await request.json();
      launchTrace = request.headers.get("traceparent");
      return HttpResponse.json({ battle_id: 7, players_handed_off: 2 });
    }),
  );
  try {
    await storeEntry("history", {
      name: "Previous launch",
      mapName: "Prokhorovka",
      setup: {
        arena_type: 5,
        duration_seconds: 600,
        parameters: {},
        bots: [
          {
            team: 2,
            behavior: "connector",
            connector_name: quickyBabyConnector.name,
            loadout: { vehicle: 81, modules: { Gun: 802 }, ammunition: [[404, 2]] },
          },
          { team: 2, behavior: "stationary", loadout: { vehicle: 81 } },
        ],
        players: [
          {
            account_id: 123,
            name: "Commander",
            team: 1,
            inventory_id: 209,
            owned_overrides: {
              vehicle: 81,
              modules: { Turret: 702, Gun: 802 },
              ammunition: [[401, 12]],
            },
          },
          {
            account_id: 124,
            name: "Wingmate",
            team: 2,
            inventory_id: null,
            loadout: { vehicle: 81, modules: { Gun: 802 }, ammunition: [[403, 50]] },
          },
        ],
      },
    });
    const { user } = openAdmin(true);
    await user.click(await screen.findByRole("tab", { name: "Admin" }));
    await user.click(await screen.findByRole("link", { name: "Battles" }));
    await user.type(await screen.findByLabelText("Setup name"), "Updated loadout");
    await user.click(screen.getByRole("button", { name: "Save setup" }));
    expect(await screen.findByText("Saved Updated loadout.")).toBeVisible();
    const saved = battleEntries("saved")[0]?.setup;
    const expectedCustom = { vehicle: 81, modules: { Gun: 802 }, ammunition: expectedRounds };
    expect(saved?.players?.[0].owned_overrides?.ammunition).toEqual(expectedRounds);
    expect(saved?.players?.[1].loadout).toEqual(expectedCustom);
    expect(saved?.bots).toEqual([
      {
        team: 2,
        behavior: "connector",
        connector_name: quickyBabyConnector.name,
        loadout: expectedCustom,
      },
      { team: 2, behavior: "stationary", loadout: { vehicle: 81 } },
    ]);

    catalogAvailable = false;
    await user.click(screen.getByRole("button", { name: "Start battle" }));
    expect(await screen.findByText("Loadout catalog unavailable.")).toBeVisible();
    expect(launch).toBeUndefined();
    expect(battleEntries("history")).toHaveLength(1);
    catalogAvailable = true;
    await user.click(screen.getByRole("button", { name: "Start battle" }));
    expect(await screen.findByText("Battle started.")).toBeVisible();
    expect(launch).toHaveProperty("players.0.owned_overrides.ammunition", expectedRounds);
    expect(launch).toHaveProperty("players.1.loadout", expectedCustom);
    expect(launch).toHaveProperty("bots", [
      {
        team: 2,
        behavior: "connector",
        connector_id: quickyBabyConnector.id,
        loadout: expectedCustom,
      },
      { team: 2, behavior: "stationary", loadout: { vehicle: 81 } },
    ]);
    expect(battleEntries("history")[0]?.setup).toEqual(saved);
    expect(customTraces).toHaveLength(3);
    const workflows = [
      ["web.admin.capture_battle_setup", 200],
      ["web.admin.launch_battle_setup", 503],
      ["web.admin.launch_battle_setup", 200],
    ] as const;
    for (const [index, [workflow, status]] of workflows.entries()) {
      const { parent } = telemetry.expectRequest(
        customTraces[index],
        "web.admin.battle_loadout",
        "/api/admin/battles/vehicles/{vehicle}",
        status,
      );
      expect(parent?.attributes["input.vehicle_type"]).toBe(81);
      const root = telemetry
        .spans()
        .find((span) => span.spanContext().spanId === parent?.parentSpanContext?.spanId);
      expect(root?.name).toBe(workflow);
      if (status === 503) expect(root?.status.code).toBe(SpanStatusCode.ERROR);
    }
    const { parent } = telemetry.expectRequest(
      launchTrace,
      "web.admin.start_battle",
      "/api/admin/battles",
      200,
    );
    expect(parent?.parentSpanContext?.spanId).toBe(
      telemetry
        .spans()
        .find(
          (span) =>
            span.name === "web.admin.record_battle_start" &&
            span.spanContext().traceId === parent?.spanContext().traceId,
        )?.parentSpanContext?.spanId,
    );
    await user.click(screen.getByRole("button", { name: "Customize tank for Commander" }));
    const editor = within(await screen.findByRole("dialog", { name: "Customize Commander" }));
    expect(await editor.findByRole("spinbutton", { name: "UBR-350A rounds" })).toHaveValue(45);
  } finally {
    localStorage.clear();
    await telemetry.stop();
  }
}, 15_000);

it("lists and restores legacy bot rosters in the battle library", async () => {
  const legacySetup = {
    arena_type: 5,
    duration_seconds: 600,
    parameters: {},
    dummies: [{ team: 2, loadout: { vehicle: 81 } }],
  };
  localStorage.setItem(
    "wot.admin.battles.saved.v1",
    JSON.stringify([
      { name: "Old practice", mapName: "Prokhorovka", setup: legacySetup },
      { name: "Damaged", mapName: "Prokhorovka", setup: { ...legacySetup, dummies: null } },
    ]),
  );
  localStorage.setItem(
    "wot.admin.battles.history.v1",
    JSON.stringify([
      {
        name: "Previous launch",
        mapName: "Prokhorovka",
        setup: {
          ...legacySetup,
          dummies: [{ team: 2, behavior: "quickybaby", loadout: { vehicle: 81 } }],
        },
      },
    ]),
  );
  const telemetry = captureTraces();
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, () =>
      HttpResponse.json({
        maps: [{ id: 5, name: "Prokhorovka" }],
        limits: {
          max_entrants: 30,
          min_duration_seconds: 300,
          max_duration_seconds: 1800,
          duration_step_seconds: 60,
          default_duration_seconds: 900,
        },
        parameters: [],
        players: [],
        bot_connectors: [],
        custom_vehicles: [{ id: 81, name: "T-34" }],
        observer_available: false,
      }),
    ),
    http.get(`${origin}/battles/bot-connectors`, () => HttpResponse.json([])),
  );
  try {
    const { user } = openAdmin(true);
    await user.click(await screen.findByRole("tab", { name: "Admin" }));
    await user.click(await screen.findByRole("link", { name: "Battles" }));
    const behavior = await screen.findByRole("combobox", { name: "Behavior for Bot 1" });
    expect(behavior).toHaveDisplayValue("Connector unavailable");
    expect(screen.getByText("Loaded from your last launched battle")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "Saved battles (1)" }));
    expect(screen.getByRole("row", { name: /Old practice Prokhorovka 0 1/ })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "Load Old practice" }));
    await user.click(screen.getByRole("button", { name: "Load battle" }));
    expect(await screen.findByText("Loaded Old practice.")).toBeVisible();
    expect(await screen.findByRole("combobox", { name: "Behavior for Bot 1" })).toHaveDisplayValue(
      "Stationary",
    );
    expect(screen.getByLabelText("Vehicle for Bot 1")).toHaveValue("T-34");
    const load = telemetry.spans().find((span) => span.name === "web.admin.load_battle_setup");
    expect(load?.attributes).toMatchObject({ "input.bots.count": 1, "output.outcome": "success" });
  } finally {
    localStorage.clear();
    await telemetry.stop();
  }
});

it("restores and resets saved battle setups", { timeout: 20_000 }, async () => {
  let commanderOnline = true;
  const reconnected = { id: "abcdef0123456789abcdef0123456789", name: "QuickyBaby" };
  let connectorOptions = [quickyBabyConnector];
  let pendingReconnect: Promise<void> | undefined;
  let finishReconnect: (() => void) | undefined;
  const previous = {
    arena_type: 5,
    duration_seconds: 600,
    parameters: { countdown: 2 },
    bots: [{ team: 2, loadout: { vehicle: 81, equipment: [120, 999], hit_points: 650 } }],
  };
  const stored = JSON.stringify({
    arena_type: previous.arena_type,
    duration_seconds: previous.duration_seconds,
    dummies: previous.bots,
    parameters: {
      ...previous.parameters,
      parked_vehicle_pose_interval_ticks: 5,
      bot_waypoint_metres: 8,
      unlimited_life: 1,
    },
  });
  localStorage.setItem(lastBattleKey, stored);
  let reject = true;
  const posts: unknown[] = [];
  const launchTraces: (string | null)[] = [];
  const telemetry = captureTraces();
  const gameplay = (key: string, label: string, defaultValue: number, control = "switch") => ({
    key,
    label,
    group: "Gameplay",
    default: defaultValue,
    control,
    min: 0,
    max: 1,
    integer: control !== "number",
  });
  httpServer.use(
    players(),
    http.get(`${origin}/battles`, () =>
      HttpResponse.json({
        maps: [{ id: 5, name: "Prokhorovka" }],
        limits: {
          max_entrants: 30,
          min_duration_seconds: 300,
          max_duration_seconds: 1800,
          duration_step_seconds: 60,
          default_duration_seconds: 900,
        },
        parameters: [
          {
            ...gameplay("spotting_system", "Spotting system", 0, "select"),
            options: [
              { value: 0, label: "Arcade", disabled: false },
              { value: 1, label: "Everyone visible", disabled: false },
              { value: 2, label: "Fog of war (not implemented)", disabled: true },
            ],
          },
          { ...gameplay("horsepower_multiplier", "Horsepower multiplier", 1, "number"), max: 100 },
          {
            ...gameplay(
              "hull_rotation_speed_multiplier",
              "Hull rotation speed multiplier",
              1,
              "number",
            ),
            max: 3.4028234663852886e38,
          },
          {
            ...gameplay(
              "turret_rotation_speed_multiplier",
              "Turret rotation speed multiplier",
              1,
              "number",
            ),
            max: 3.4028234663852886e38,
          },
          {
            ...gameplay("reload_time_multiplier", "Reload time multiplier", 1, "number"),
            max: 3.4028234663852886e38,
          },
          {
            ...gameplay("shell_velocity_multiplier", "Shell velocity multiplier", 1, "number"),
            max: 3.4028234663852886e38,
          },
          gameplay("speed_limit_enabled", "Vehicle speed limit", 1),
          gameplay("unlimited_ammo", "Unlimited ammo", 0),
          gameplay("max_hp", "Max HP", 0),
          gameplay("regeneration", "Regeneration", 0),
          {
            ...gameplay("regeneration_delay_seconds", "Regeneration delay (seconds)", 10, "number"),
            max: 429496729,
            integer: true,
          },
          {
            ...gameplay("weight_multiplier", "Weight multiplier", 1, "number"),
            min: 0.01,
            max: 100,
          },
          gameplay("global_chat_enabled", "Allow chat with the enemy team", 1),
          gameplay("friendly_fire", "Friendly fire", 0),
          {
            ...gameplay("auto_flip_enabled", "Automatically right immobilized vehicles", 1),
            group: "Hull physics",
          },
          gameplay("combat_rng", "Combat RNG", 1),
          gameplay("disable_module_damage", "Disable module damage", 0),
          {
            key: "ramming_damage_per_kilojoule",
            label: "Ramming damage (HP per kJ)",
            group: "Ramming",
            min: 0,
            max: 3.4028234663852886e38,
            default: 0.1,
            control: "number",
            integer: false,
          },
          {
            key: "countdown",
            label: "Countdown",
            group: "Timing",
            min: 0,
            max: 60,
            default: 10,
            integer: true,
          },
        ],
        players: commanderOnline
          ? [{ id: 123, name: "Commander", vehicles: [{ id: 209, name: "T-34" }] }]
          : [],
        bot_connectors: connectorOptions,
        custom_vehicles: [{ id: 81, name: "T-34" }],
        observer_available: false,
      }),
    ),
    http.get(`${origin}/battles/bot-connectors`, async () => {
      await pendingReconnect;
      return HttpResponse.json(connectorOptions);
    }),
    http.get(`${origin}/battles/vehicles/81`, () =>
      HttpResponse.json({
        equipment_slots: 3,
        equipment: [{ id: 120, name: "Hardening" }],
      }),
    ),
    http.get(`${origin}/battles/players/123/vehicles/209`, () =>
      HttpResponse.json({ stock_modules: {}, weapons: [], current: { vehicle: 81 } }),
    ),
    http.post(`${origin}/battles`, async ({ request }) => {
      launchTraces.push(request.headers.get("traceparent"));
      posts.push(await request.json());
      return reject
        ? HttpResponse.json({ message: "Launch refused" }, { status: 409 })
        : HttpResponse.json({ battle_id: 8, players_handed_off: 1 });
    }),
  );
  async function open() {
    const page = openAdmin(true);
    await page.user.click(await screen.findByRole("tab", { name: "Admin" }));
    await page.user.click(await screen.findByRole("link", { name: "Battles" }));
    await screen.findByLabelText("Map and battle type");
    return page;
  }
  async function addPlayer(user: ReturnType<typeof userEvent.setup>) {
    await user.type(screen.getByLabelText("Add connected player"), "Commander");
    await user.click(await screen.findByRole("option", { name: "Commander" }));
  }
  try {
    const first = await open();
    const toggle = screen.getByRole("button", { name: "Battle parameters" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("heading", { name: "Gameplay" })).toBeNull();
    expect(screen.getByText("Loaded from your last launched battle")).toBeVisible();
    await first.user.click(toggle);
    expect(screen.getByLabelText("Countdown")).toHaveValue(2);
    expect(
      screen.getAllByRole("heading", { level: 3 }).map(({ textContent }) => textContent),
    ).toEqual(expect.arrayContaining(["Gameplay", "Timing"]));
    const gameplayHeading = screen.getByRole("heading", { name: "Gameplay" });
    expect(
      gameplayHeading.compareDocumentPosition(screen.getByRole("heading", { name: "Timing" })) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(screen.getByRole("combobox", { name: "Spotting system" })).toHaveTextContent("Arcade");
    expect(screen.getByRole("spinbutton", { name: "Horsepower multiplier" })).toHaveValue(1);
    expect(screen.getByRole("spinbutton", { name: "Hull rotation speed multiplier" })).toHaveValue(
      1,
    );
    expect(
      screen.getByRole("spinbutton", { name: "Turret rotation speed multiplier" }),
    ).toHaveValue(1);
    expect(screen.getByRole("switch", { name: "Friendly fire" })).not.toBeChecked();
    expect(screen.getByRole("spinbutton", { name: "Reload time multiplier" })).toHaveValue(1);
    expect(screen.getByRole("spinbutton", { name: "Shell velocity multiplier" })).toHaveValue(1);
    expect(screen.getByRole("switch", { name: "Disable module damage" })).not.toBeChecked();
    expect(screen.getByRole("heading", { name: "Ramming" })).toBeVisible();
    expect(screen.getByRole("spinbutton", { name: "Ramming damage (HP per kJ)" })).toHaveValue(0.1);
    expect(screen.getByRole("spinbutton", { name: "Weight multiplier" })).toHaveValue(1);
    expect(screen.getByRole("switch", { name: "Vehicle speed limit" })).toBeChecked();
    expect(screen.getByRole("switch", { name: "Unlimited ammo" })).not.toBeChecked();
    expect(screen.getByRole("switch", { name: "Max HP" })).not.toBeChecked();
    expect(screen.getByRole("switch", { name: "Regeneration" })).not.toBeChecked();
    expect(screen.getByRole("spinbutton", { name: "Regeneration delay (seconds)" })).toHaveValue(
      10,
    );
    expect(screen.getByText(/They replace Unlimited life in your saved setup/)).toBeVisible();
    expect(screen.getByRole("switch", { name: "Combat RNG" })).toBeChecked();
    await first.user.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText("Loaded from your last launched battle")).toBeVisible();
    expect(screen.getByText(/Bot 1: review equipment/)).toBeVisible();
    expect(screen.getByLabelText("Vehicle for Bot 1")).toHaveValue("T-34");
    expect(screen.queryByLabelText("Vehicle for Commander")).toBeNull();
    await addPlayer(first.user);
    await first.user.click(screen.getByRole("button", { name: "Reset battle setup" }));
    expect(screen.getByLabelText("Map and battle type")).toHaveValue("");
    expect(screen.getByText("Battle setup reset to defaults.")).toBeVisible();
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    await first.user.click(toggle);
    expect(screen.getByLabelText("Countdown")).toHaveValue(10);
    expect(screen.getByRole("switch", { name: "Allow chat with the enemy team" })).toBeChecked();
    expect(screen.getByLabelText("Battle duration (minutes)")).toHaveValue(15);
    expect(screen.queryByLabelText("Vehicle for Bot 1")).toBeNull();
    expect(screen.queryByLabelText("Vehicle for Commander")).toBeNull();
    expect(localStorage.getItem(lastBattleKey)).toBe(stored);
    await first.user.click(await screen.findByRole("button", { name: "Refresh players" }));
    await waitFor(() => expect(screen.queryByLabelText("Loading battle options")).toBeNull());
    expect(screen.getByLabelText("Map and battle type")).toHaveValue("");
    await first.user.selectOptions(screen.getByLabelText("Map and battle type"), "5");
    await addPlayer(first.user);
    await first.user.type(screen.getByLabelText("Setup name"), "Training night");
    await first.user.click(screen.getByRole("button", { name: "Save setup" }));
    expect(await screen.findByText("Saved Training night.")).toBeVisible();
    expect(battleEntries("history")).toHaveLength(0);
    expect(
      telemetry.spans().find((span) => span.name === "web.admin.save_battle_setup")?.attributes,
    ).toMatchObject({ "input.players.count": 1, "output.outcome": "success" });
    await first.user.type(screen.getByLabelText("Setup name"), "training NIGHT");
    expect(screen.getByRole("button", { name: "Save setup" })).toBeDisabled();
    await first.user.click(screen.getByRole("button", { name: "Saved battles (1)" }));
    await first.user.click(screen.getByRole("button", { name: "Reset battle setup" }));
    await first.user.click(await screen.findByRole("button", { name: "Load Training night" }));
    expect(screen.getByText(/Any unsaved changes will be lost/)).toBeVisible();
    await first.user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByLabelText("Map and battle type")).toHaveValue("");
    commanderOnline = false;
    await first.user.click(await screen.findByRole("button", { name: "Load Training night" }));
    await first.user.click(screen.getByRole("button", { name: "Load battle" }));
    expect(await screen.findByText(/Cannot start while Commander.*Offline/)).toBeVisible();
    const loaded = telemetry.spans().find((span) => span.name === "web.admin.load_battle_setup");
    expect(loaded?.attributes).toMatchObject({
      "input.players.count": 1,
      "output.outcome": "success",
    });
    expect(
      telemetry
        .spans()
        .some(
          (span) =>
            span.name === "web.admin.battle_options" &&
            span.parentSpanContext?.spanId === loaded?.spanContext().spanId,
        ),
    ).toBe(true);
    commanderOnline = true;
    await first.user.click(await screen.findByRole("button", { name: "Refresh players" }));
    await waitFor(() => expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T-34"));
    first.unmount();
    const second = await open();
    await second.user.click(screen.getByRole("button", { name: "Battle parameters" }));
    const duration = screen.getByLabelText("Battle duration (minutes)");
    expect(duration).toHaveValue(10);
    await second.user.clear(duration);
    await second.user.type(duration, "12");
    expect(screen.getByText(/Changes will be saved/)).toBeVisible();
    await addPlayer(second.user);
    const start = screen.getByRole("button", { name: "Start battle" });
    const spotting = screen.getByRole("combobox", { name: "Spotting system" });
    await second.user.click(spotting);
    expect(
      await screen.findByRole("option", { name: /Fog of war.*not implemented/ }),
    ).toHaveAttribute("aria-disabled", "true");
    await second.user.click(screen.getByRole("option", { name: "Everyone visible" }));
    for (const name of [
      "Vehicle speed limit",
      "Unlimited ammo",
      "Max HP",
      "Regeneration",
      "Combat RNG",
      "Disable module damage",
      "Automatically right immobilized vehicles",
      "Friendly fire",
      "Allow chat with the enemy team",
    ]) {
      await second.user.click(screen.getByRole("switch", { name }));
    }
    const regenerationDelay = screen.getByRole("spinbutton", {
      name: "Regeneration delay (seconds)",
    });
    await second.user.clear(regenerationDelay);
    await second.user.type(regenerationDelay, "7.5");
    expect(start).toBeDisabled();
    await second.user.clear(regenerationDelay);
    await second.user.type(regenerationDelay, "7");
    const horsepower = screen.getByRole("spinbutton", { name: "Horsepower multiplier" });
    const weight = screen.getByRole("spinbutton", { name: "Weight multiplier" });
    await second.user.clear(horsepower);
    await second.user.type(horsepower, "2.5");
    const rotation = screen.getByRole("spinbutton", { name: "Hull rotation speed multiplier" });
    const reload = screen.getByRole("spinbutton", { name: "Reload time multiplier" });
    await second.user.clear(rotation);
    await second.user.type(rotation, "1.5");
    const turretRotation = screen.getByRole("spinbutton", {
      name: "Turret rotation speed multiplier",
    });
    await second.user.clear(turretRotation);
    await second.user.type(turretRotation, "2.5");
    await second.user.clear(reload);
    await second.user.type(reload, "-1");
    expect(start).toBeDisabled();
    await second.user.clear(reload);
    await second.user.type(reload, "0.5");
    const shellVelocity = screen.getByRole("spinbutton", { name: "Shell velocity multiplier" });
    await second.user.clear(shellVelocity);
    await second.user.type(shellVelocity, "2");
    await second.user.clear(weight);
    await second.user.type(weight, "0");
    expect(start).toBeDisabled();
    await second.user.clear(weight);
    await second.user.type(weight, "0.5");
    const ramming = screen.getByRole("spinbutton", { name: "Ramming damage (HP per kJ)" });
    await second.user.clear(ramming);
    await second.user.type(ramming, "-1");
    expect(start).toBeDisabled();
    await second.user.clear(ramming);
    await second.user.type(ramming, "0");
    const behavior = screen.getByRole("combobox", { name: "Behavior for Bot 1" });
    expect(behavior).toHaveDisplayValue("Stationary");
    await second.user.selectOptions(behavior, "QuickyBaby");
    await second.user.click(start);
    expect(await screen.findByText("Launch refused")).toBeVisible();
    expect(localStorage.getItem(lastBattleKey)).toBe(stored);
    reject = false;
    await second.user.click(start);
    expect(await screen.findByText("Battle started.")).toBeVisible();
    const updated = {
      ...previous,
      duration_seconds: 720,
      parameters: {
        ...previous.parameters,
        spotting_system: 1,
        horsepower_multiplier: 2.5,
        hull_rotation_speed_multiplier: 1.5,
        turret_rotation_speed_multiplier: 2.5,
        friendly_fire: 1,
        global_chat_enabled: 0,
        auto_flip_enabled: 0,
        reload_time_multiplier: 0.5,
        shell_velocity_multiplier: 2,
        disable_module_damage: 1,
        speed_limit_enabled: 0,
        unlimited_ammo: 1,
        max_hp: 1,
        regeneration: 1,
        regeneration_delay_seconds: 7,
        weight_multiplier: 0.5,
        ramming_damage_per_kilojoule: 0,
        combat_rng: 0,
      },
      bots: [
        {
          team: 2,
          behavior: "connector",
          connector_name: "QuickyBaby",
          loadout: { vehicle: 81, equipment: [120, 0], hit_points: 650 },
        },
      ],
    };
    expect(battleEntries("history")[0]?.setup).toMatchObject(updated);
    expect(posts[1]).toMatchObject({ parameters: updated.parameters });
    expect(posts[1]).not.toHaveProperty("parameters.parked_vehicle_pose_interval_ticks");
    expect(posts[1]).not.toHaveProperty("parameters.bot_waypoint_metres");
    expect(posts[1]).not.toHaveProperty("parameters.unlimited_life");
    telemetry.expectRequest(launchTraces[0], "web.admin.start_battle", "/api/admin/battles", 409);
    telemetry.expectRequest(launchTraces[1], "web.admin.start_battle", "/api/admin/battles", 200);
    second.unmount();
    pendingReconnect = new Promise<void>((resolve) => {
      finishReconnect = resolve;
    });
    connectorOptions = [{ id: "11111111111111111111111111111111", name: "Other connector" }];
    const restored = await open();
    const restoredBehavior = await screen.findByRole("combobox", { name: "Behavior for Bot 1" });
    expect(restoredBehavior).toHaveDisplayValue("QuickyBaby (unavailable)");
    expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T-34");
    const restoredStart = screen.getByRole("button", { name: "Start battle" });
    expect(restoredStart).toBeDisabled();
    connectorOptions = [...connectorOptions, reconnected];
    finishReconnect?.();
    await waitFor(() => expect(restoredBehavior).toHaveDisplayValue("QuickyBaby"));
    expect(restoredStart).toBeEnabled();
    const restoredToggle = screen.getByRole("button", { name: "Battle parameters" });
    expect(restoredToggle).toHaveAttribute("aria-expanded", "false");
    await restored.user.click(restoredToggle);
    expect(screen.getByRole("combobox", { name: "Spotting system" })).toHaveTextContent(
      "Everyone visible",
    );
    expect(screen.getByRole("switch", { name: "Unlimited ammo" })).toBeChecked();
    expect(screen.getByRole("switch", { name: "Disable module damage" })).toBeChecked();
    expect(screen.getByRole("spinbutton", { name: "Hull rotation speed multiplier" })).toHaveValue(
      1.5,
    );
    expect(screen.getByRole("switch", { name: "Friendly fire" })).toBeChecked();
    expect(
      screen.getByRole("switch", { name: "Allow chat with the enemy team" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("spinbutton", { name: "Turret rotation speed multiplier" }),
    ).toHaveValue(2.5);
    expect(screen.getByRole("spinbutton", { name: "Reload time multiplier" })).toHaveValue(0.5);
    expect(screen.getByRole("spinbutton", { name: "Shell velocity multiplier" })).toHaveValue(2);
    expect(screen.getByRole("switch", { name: "Max HP" })).toBeChecked();
    expect(screen.getByRole("switch", { name: "Regeneration" })).toBeChecked();
    expect(screen.getByRole("spinbutton", { name: "Regeneration delay (seconds)" })).toHaveValue(7);
    expect(screen.getByRole("switch", { name: "Combat RNG" })).not.toBeChecked();
    expect(screen.getByRole("spinbutton", { name: "Weight multiplier" })).toHaveValue(0.5);
    expect(screen.getByRole("spinbutton", { name: "Ramming damage (HP per kJ)" })).toHaveValue(0);
    await restored.user.click(restoredToggle);
    const restoredDuration = screen.getByLabelText("Battle duration (minutes)");
    await restored.user.clear(restoredDuration);
    await restored.user.type(restoredDuration, "14");
    await restored.user.click(restoredStart);
    await waitFor(() =>
      expect(battleEntries("history")[0]?.setup).toMatchObject({
        ...updated,
        duration_seconds: 840,
      }),
    );
    expect(posts[2]).toMatchObject({
      bots: [{ team: 2, behavior: "connector", connector_id: reconnected.id }],
    });
    expect(posts[2]).not.toHaveProperty("bots.0.connector_name");
    telemetry.expectRequest(launchTraces[2], "web.admin.start_battle", "/api/admin/battles", 200);
    const write = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("Storage unavailable");
    });
    try {
      expect(screen.getByLabelText("Vehicle for Commander")).toHaveValue("T-34");
      await restored.user.click(restoredStart);
      expect(await screen.findByText(/could not save its settings/)).toBeVisible();
    } finally {
      write.mockRestore();
    }
  } finally {
    finishReconnect?.();
    localStorage.clear();
    await telemetry.stop();
  }
});

it("retains the newest 30 starts independently of named setups", async () => {
  const entry = {
    name: "Practice",
    mapName: "Map",
    setup: { arena_type: 1, duration_seconds: 900, players: [], bots: [], parameters: {} },
  };
  try {
    await storeEntry("saved", entry);
    for (let i = 1; i <= 31; i++) await storeEntry("history", { ...entry, name: String(i) });
    const history = battleEntries("history");
    expect(history).toHaveLength(30);
    expect(history[0]?.name).toBe("31");
    expect(history.at(-1)?.name).toBe("2");
    expect(battleEntries("saved")).toEqual([entry]);
  } finally {
    localStorage.clear();
  }
});

import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vite-plus/test";
import {
  clear,
  click,
  control,
  enter,
  follow,
  message,
  openTab,
  paste,
  press,
  replace,
  tab,
} from "../../../../server-runtime/src/infrastructure/web/test/browser";
import { sequence } from "../../../../server-runtime/src/infrastructure/web/test/screenplay";
import { httpServer } from "../../../../server-runtime/src/infrastructure/web/test/setup";
import { adminHandlers } from "../../../../server-runtime/src/infrastructure/web/mocks/admin";
import { captureTraces } from "../../../../server-runtime/src/infrastructure/web/test/traces";
import type { AdminSession, PlayerRecord } from "../../application/admin-contracts";
import type { StoreOffer } from "../../../../store/src/web";
import {
  origin,
  password,
  admin,
  player,
  authenticated,
  garage,
  visitDashboard,
  signedInAdministrator,
  players,
  passwordInput,
  signIn,
  signOut,
} from "./test/dashboard";
import registrationEmails from "../../../../../tests/fixtures/registration-emails.json";

const checkEmail = (email: HTMLElement, value: string) =>
  sequence(clear(email), click(email), paste(value), tab);

const confirmRoleChange = (name: string) =>
  click(({ page }) => within(page.getByRole("dialog")).getByRole("button", { name }));

describe("Server Administration", () => {
  it("gives the demo administrator player tabs and keeps sign-out across a reload", async () => {
    localStorage.clear();
    httpServer.use(...adminHandlers());
    const first = visitDashboard();
    const tabs = await first.asks(control("tablist", "Player dashboard"));
    expect(within(tabs).getByRole("tab", { name: "My garage" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await first.attemptsTo(click(within(tabs).getByRole("tab", { name: "Store" })));
    expect(await first.asks(control("heading", "WoT Premium Account"))).toBeVisible();
    expect(screen.getByRole("tablist", { name: "Store sections" })).toBeVisible();
    await first.attemptsTo(click(within(tabs).getByRole("tab", { name: "Admin" })));
    expect(await first.asks(control("heading", "Player accounts"))).toBeVisible();
    expect(within(tabs).getByRole("tab", { name: "Store" })).toBeVisible();
    await first.attemptsTo(signOut);
    expect(await first.asks(control("button", "Sign in"))).toBeVisible();

    first.unmount();
    httpServer.resetHandlers();
    httpServer.use(...adminHandlers());
    const reloaded = visitDashboard();
    expect(await reloaded.asks(control("button", "Sign in"))).toBeVisible();
    expect(screen.queryByRole("tablist", { name: "Player dashboard" })).not.toBeInTheDocument();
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
    const commander = visitDashboard();
    expect(await commander.asks(message("500"))).toBeVisible();
    await commander.attemptsTo(openTab("Store"), press("Buy 1 day for 250 gold"));
    expect(await commander.asks(message("Purchased 1 day."))).toBeVisible();
    expect(screen.getByText(/active until/i)).toBeVisible();
    expect(order).toEqual({ item: offer.item, revision: "9", price: offer.price });
    await commander.attemptsTo(openTab("My garage"));
    expect(await commander.asks(message("250"))).toBeVisible();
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
    const commander = visitDashboard();
    await commander.attemptsTo(openTab("Store"));
    expect(await commander.asks(control("button", "Sign in"))).toBeVisible();
    const denied = telemetry.expectRequest(
      catalogTrace,
      "web.store.load_catalog",
      "/api/admin/me/shop/catalog",
      401,
    );
    expect(denied.http?.attributes["output.outcome"]).toBe("rejected");
    expect(denied.http?.attributes["ddd.bounded_context.name"]).toBe("player_administration");
    expect(denied.parent?.attributes["ddd.bounded_context.name"]).toBe("store");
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
    const operator = visitDashboard();
    await operator.attemptsTo(signIn(admin.username, "bad-password"));
    expect(await operator.asks(message("Invalid email or password."))).toBeVisible();
    await operator.attemptsTo(replace(passwordInput, password), press("Sign in"));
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
    await operator.attemptsTo(signOut);
    expect(await operator.asks(control("button", "Sign in"))).toBeVisible();
    telemetry.expectRequest(signOutTrace, "web.admin.sign_out", "/api/admin/logout", 204);
    expect(telemetry.serializedSpanData()).not.toContain(password);
    expect(telemetry.serializedSpanData()).not.toContain(admin.username);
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
    const operator = visitDashboard();
    expect(await operator.asks(control("heading", "Create the first administrator"))).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Create a player account" }),
    ).not.toBeInTheDocument();
    const email = screen.getByRole("textbox", { name: "Email" });
    const passwordField = operator.asks(passwordInput);
    const create = screen.getByRole("button", { name: "Create administrator" });
    expect(passwordField).toHaveAccessibleDescription(/Use 8 to 128 characters/);
    await operator.attemptsTo(enter(email, "admin@localhost"), tab);
    expect(email).toBeInvalid();
    expect(email).toHaveAccessibleDescription(
      "Enter a valid email address of up to 128 characters.",
    );
    await operator.attemptsTo(replace(email, admin.username));
    expect(email).toBeValid();
    await operator.attemptsTo(
      enter(screen.getByRole("textbox", { name: "Display name" }), admin.display_name),
      enter(passwordField, password),
      click(create),
    );
    expect(passwordField).toBeInvalid();
    expect(attempts).toHaveLength(0);
    await operator.attemptsTo(replace(passwordField, setupPassword), click(create));
    expect(
      await operator.asks(message("Enter a valid email address of up to 128 characters.")),
    ).toBeVisible();
    expect(email).toBeInvalid();
    await operator.attemptsTo(replace(email, admin.username), click(create));
    expect(
      await operator.asks(message("Administrator created. Sign in to continue.")),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "Sign in" })).toBeVisible();
    expect(operator.asks(passwordInput)).toHaveValue("");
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

    const applicant = visitDashboard();
    await applicant.attemptsTo(press("Create a player account"));
    const username = screen.getByRole("textbox", { name: "Username" });
    for (const invalidName of ["New Cadet", "New-Cadet", "Éclair"]) {
      await applicant.attemptsTo(enter(username, invalidName));
      expect(username).toBeInvalid();
      expect(username).toHaveAccessibleDescription(
        "Use only English letters (A–Z), digits, and underscores.",
      );
      await applicant.attemptsTo(clear(username));
    }
    await applicant.attemptsTo(enter(username, "ab"), tab);
    expect(username).toHaveAccessibleDescription("Use 3 to 24 characters.");
    await applicant.attemptsTo(clear(username), paste("a".repeat(25)));
    expect(username).toHaveValue("a".repeat(25));
    expect(username).toBeInvalid();
    expect(username).toHaveAccessibleDescription("Use 3 to 24 characters.");
    await applicant.attemptsTo(replace(username, "TakenName"));
    expect(await applicant.asks(message("That username is already taken."))).toBeVisible();
    expect(screen.getByRole("button", { name: "Create account" })).toBeDisabled();
    await applicant.attemptsTo(replace(username, registered.display_name));
    expect(await applicant.asks(message("Username available."))).toBeVisible();
    const email = screen.getByRole("textbox", { name: "Email" });
    const password = screen.getByLabelText(/^Password/);
    const confirmation = screen.getByLabelText(/^Confirm password/);
    const submit = screen.getByRole("button", { name: "Create account" });
    await applicant.attemptsTo(enter(email, "new"), click(submit));
    expect(email).toHaveFocus();
    expect(email).toHaveAccessibleDescription(
      "Enter a valid email address of up to 128 characters.",
    );
    for (const example of registrationEmails) {
      await applicant.attemptsTo(checkEmail(email, example.email));
      if (example.accepted) {
        expect(email).toBeValid();
      } else {
        expect(email).toBeInvalid();
        expect(email).toHaveAccessibleDescription(
          "Enter a valid email address of up to 128 characters.",
        );
      }
    }
    await applicant.attemptsTo(replace(email, takenEmail));
    expect(email).toBeValid();

    const submitPasswords = (value: string, repeated = value) =>
      sequence(replace(password, value), replace(confirmation, repeated), click(submit));

    for (const weakPassword of ["Tank1!", "TankTest!", "tank123!", "TANK123!", "Tank123 "]) {
      await applicant.attemptsTo(submitPasswords(weakPassword));
      expect(password).toBeInvalid();
      expect(password).toHaveAccessibleDescription(/at least one digit/);
    }
    expect(traces.has("duplicate")).toBe(false);
    await applicant.attemptsTo(submitPasswords(passphrase, "different passphrase"));
    expect(await applicant.asks(message("The passwords do not match."))).toBeVisible();
    await applicant.attemptsTo(replace(confirmation, passphrase), click(submit));
    expect(await screen.findByText(emailConflict)).toBeVisible();
    expect(email).toBeInvalid();
    expect(email).toHaveAccessibleDescription(emailConflict);
    await applicant.attemptsTo(replace(email, registered.username));
    expect(email).toBeValid();
    await applicant.attemptsTo(click(submit));
    expect(await applicant.asks(control("heading", "Account created"))).toBeVisible();
    expect(screen.getByText("How to sign in to World of Tanks")).toBeVisible();
    expect(screen.getByText(registered.username)).toBeVisible();

    await applicant.attemptsTo(
      press("Sign in to the panel"),
      signIn(registered.username, passphrase),
    );
    expect(await applicant.asks(control("heading", "My garage"))).toBeVisible();
    expect(await applicant.asks(control("heading", "Current balances"))).toBeVisible();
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
    await applicant.attemptsTo(signOut);
    expect(await applicant.asks(control("button", "Sign in"))).toBeVisible();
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
    const operator = signedInAdministrator();
    await operator.attemptsTo(openTab("Admin"), press("Promote to administrator · Commander"));
    expect(
      screen.queryByRole("button", { name: /demote.*administrator one/i }),
    ).not.toBeInTheDocument();
    await operator.attemptsTo(
      confirmRoleChange("Promote to administrator"),
      press("Demote to player · Commander"),
      confirmRoleChange("Demote to player"),
    );
    expect(
      await operator.asks(control("button", "Promote to administrator · Commander")),
    ).toBeVisible();
    expect(changes.map(({ body }) => body)).toEqual([{ role: "admin" }, { role: "player" }]);
    for (const { trace } of changes) {
      telemetry.expectRequest(trace, "web.admin.change_role", "/api/admin/players/{id}/role", 204);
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
    const operator = signedInAdministrator();
    await operator.attemptsTo(openTab("Admin"), follow("Create"));
    const emailInput = await operator.asks(control("textbox", "Email"));
    const usernameInput = screen.getByRole("textbox", { name: "Username" });
    const submit = screen.getByRole("button", { name: "Create player" });
    expect(screen.queryByLabelText(/password/i, { selector: "input" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /generate password/i })).not.toBeInTheDocument();
    expect(submit).toBeEnabled();

    await operator.attemptsTo(
      enter(emailInput, "recruit@example"),
      enter(usernameInput, "TakenName"),
    );
    expect(await operator.asks(message("That username is already taken."))).toBeVisible();
    expect(submit).toBeDisabled();
    await operator.attemptsTo(replace(usernameInput, "no spaces"));
    expect(usernameInput).toBeInvalid();
    expect(usernameInput).toHaveAccessibleDescription(
      "Use only English letters (A–Z), digits, and underscores.",
    );
    await operator.attemptsTo(replace(usernameInput, username));
    expect(await operator.asks(message("Username available."))).toBeVisible();
    await operator.attemptsTo(click(submit));
    expect(emailInput).toBeInvalid();
    expect(requests).toHaveLength(0);

    await operator.attemptsTo(replace(emailInput, duplicateEmail), click(submit));
    expect(await screen.findByText(conflict)).toBeVisible();
    expect(emailInput).toHaveAccessibleDescription(conflict);
    expect(screen.queryByRole("button", { name: "Copy password" })).not.toBeInTheDocument();

    await operator.attemptsTo(replace(emailInput, email), click(submit));
    expect(await operator.asks(message("Player account created."))).toBeVisible();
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
    await operator.attemptsTo(press("Copy email"));
    expect(await operator.asks(message("Email copied."))).toBeVisible();
    expect(await navigator.clipboard.readText()).toBe(email);
    await operator.attemptsTo(press("Copy password"));
    expect(await operator.asks(message("Password copied."))).toBeVisible();
    expect(await navigator.clipboard.readText()).toBe(password);
    await operator.attemptsTo(press("Done"));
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
      expect(request.parent?.attributes["input.email.bytes"]).toBe(submission.body.username.length);
      expect(request.parent?.attributes["input.username.bytes"]).toBe(username.length);
    }
    for (const secret of [email, duplicateEmail, password, rejected.body.password]) {
      expect(telemetry.serializedSpanData()).not.toContain(secret);
    }
  });
});

import { within } from "@testing-library/react";
import {
  choose,
  control,
  enter,
  field,
  follow,
  openTab,
  press,
  replace,
  select,
} from "../../../../../server-runtime/src/infrastructure/web/test/browser";
import type { Browser } from "../../../../../server-runtime/src/infrastructure/web/test/browser";
import { sequence } from "../../../../../server-runtime/src/infrastructure/web/test/screenplay";
import { signedInAdministrator } from "./dashboard";

export async function visitBattles() {
  const host = signedInAdministrator();
  await host.attemptsTo(openTab("Admin"), follow("Battles"));
  await host.asks(field("Map and battle type"));
  return host;
}

export const addPlayer = (name: string, option = name) =>
  sequence(replace(control("combobox", "Add connected player"), name), choose(option));

export const loadoutFor = (name: string) => async (browser: Browser) =>
  within(await control("dialog", `Customize ${name}`)(browser));

export const changeModule = (dialog: ReturnType<typeof within>, label: string, upgrade: string) =>
  select(() => dialog.getByLabelText(label, { exact: true }), upgrade);

export const setParameter = (name: string, value: string) =>
  replace(control("spinbutton", name), value);

export const saveBattle = (name: string) =>
  sequence(enter(field("Setup name"), name), press("Save setup"));

export const loadBattle = (name: string) => sequence(press(`Load ${name}`), press("Load battle"));

export const startBattle = press("Start battle");

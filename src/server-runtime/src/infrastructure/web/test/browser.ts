import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactElement } from "react";
import { actor, sequence } from "./screenplay";
import type { Task, Question } from "./screenplay";

export type Browser = { user: ReturnType<typeof userEvent.setup>; page: typeof screen };
export type Interaction = Task<Browser>;
type Target = HTMLElement | Question<Browser, HTMLElement | Promise<HTMLElement>>;
type Name = string | RegExp | ((name: string) => boolean);

export function browse(path: string, component: ReactElement) {
  window.history.replaceState(null, "", path);
  const visitor = actor({ user: userEvent.setup(), page: screen });
  const { unmount } = render(component);
  return { ...visitor, unmount };
}

export const control =
  (role: string, name: Name) =>
  ({ page }: Browser) =>
    page.findByRole(role, { name });
export const message =
  (text: string | RegExp) =>
  ({ page }: Browser) =>
    page.findByText(text);
export const field =
  (label: string | RegExp) =>
  ({ page }: Browser) =>
    page.findByLabelText(label);

function locate(target: Target, browser: Browser) {
  return typeof target === "function" ? target(browser) : target;
}

export const click =
  (target: Target): Interaction =>
  async (browser) =>
    browser.user.click(await locate(target, browser));
export const press = (name: Name) => click(control("button", name));
export const openTab = (name: Name) => click(control("tab", name));
export const follow = (name: Name) => click(control("link", name));
export const choose = (name: Name) => click(control("option", name));
export const openPicker = (name: Name) => click(control("combobox", name));
export const pick = (label: Name, name: Name) => sequence(openPicker(label), choose(name));

export const enter =
  (target: Target, text: string): Interaction =>
  async (browser) =>
    browser.user.type(await locate(target, browser), text);
export const clear =
  (target: Target): Interaction =>
  async (browser) =>
    browser.user.clear(await locate(target, browser));
export const replace =
  (target: Target, text: string): Interaction =>
  async (browser) => {
    const input = await locate(target, browser);
    await browser.user.clear(input);
    await browser.user.type(input, text);
  };
export const select =
  (target: Target, option: string): Interaction =>
  async (browser) =>
    browser.user.selectOptions(await locate(target, browser), option);
export const paste =
  (text: string): Interaction =>
  ({ user }) =>
    user.paste(text);
export const tab: Interaction = ({ user }) => user.tab();
export const keys =
  (value: string): Interaction =>
  ({ user }) =>
    user.keyboard(value);

import type { Context } from "@opentelemetry/api";
import { request } from "../../../shared-infrastructure/src/infrastructure/web/http";

export const owner = "player_administration";

export function adminRequest<T>(
  parent: Context,
  endpoint: string,
  options: {
    path?: string;
    body?: object;
    signal?: AbortSignal;
    errorFormat?: "json" | "text";
  } = {},
) {
  return request<T>({
    owner,
    parent,
    route: `/api/admin${endpoint}`,
    path: `/api/admin${options.path ?? endpoint}`,
    method: options.body ? "POST" : "GET",
    headers: options.body ? { "X-Wot-Admin": "1" } : undefined,
    body: options.body,
    signal: options.signal,
    errorFormat: options.errorFormat ?? "json",
  });
}

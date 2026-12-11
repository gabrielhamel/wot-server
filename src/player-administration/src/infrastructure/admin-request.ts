import type { Context } from "@opentelemetry/api";
import { request } from "../../../shared-infrastructure/src/infrastructure/web/http";

export const owner = "player_administration";

export function adminRequest<T>(
  parent: Context,
  endpoint: string,
  options: {
    path?: string;
    body?: object;
    headers?: Record<string, string>;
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
    headers: options.body ? { ...options.headers, "X-Wot-Admin": "1" } : options.headers,
    body: options.body,
    signal: options.signal,
    errorFormat: options.errorFormat ?? "json",
  });
}

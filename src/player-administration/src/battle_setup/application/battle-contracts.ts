import type { CatalogVehicle } from "../../application/admin-contracts";

export type BattleChoice = { id: number; name: string; unavailable_reason?: string | null };

export type BattleParameterDefinition = {
  key: string;
  label: string;
  group: string;
  default: number;
  min: number;
  max: number;
  integer: boolean;
} & (
  | { control?: "number" | "switch" }
  | { control: "select"; options: { value: number; label: string; disabled: boolean }[] }
);

export type BotConnectorChoice = { id: string; name: string };

export type BattleOptions = {
  bot_connectors: BotConnectorChoice[];
  maps: BattleChoice[];
  players: (BattleChoice & { vehicles: BattleChoice[] })[];
  observer_available: boolean;
  custom_vehicles: CatalogVehicle[];
  parameters: BattleParameterDefinition[];
  limits: {
    max_entrants: number;
    min_duration_seconds: number;
    max_duration_seconds: number;
    duration_step_seconds: number;
    default_duration_seconds: number;
  };
};

export type BattleModuleKind = "Chassis" | "Turret" | "Gun" | "Engine" | "FuelTank" | "Radio";
export type BattleModules = Partial<Record<BattleModuleKind, number>>;
export type BattleShell = BattleChoice & { default_count: number };

export type CustomBattleLoadoutOptions = {
  equipment_slots: number;
  consumable_slots: number;
  equipment: BattleChoice[];
  consumables: BattleChoice[];
  equipment_health_factors: Record<number, number[]>;
  consumable_health_factors: Record<number, number>;
  crew: { name: string; perks: BattleChoice[] }[];
  stock_hit_points: number;
  ammunition_capacity: number;
  ammunition: BattleShell[];
  stock_modules: BattleModules;
  modules: Partial<
    Record<BattleModuleKind, (BattleChoice & { weight: number; max_weight: number | null })[]>
  >;
  hull_weight: number;
  weapons: {
    turret: number;
    gun: number;
    hit_points: number;
    ammunition_capacity: number;
    ammunition: BattleShell[];
  }[];
  current?: CustomBattleLoadout | null;
  equipped_hit_points?: number | null;
};

export const maxRammingMultiplier = 3.4028234663852886e38;

export function validRammingMultiplier(value: unknown): value is number {
  return typeof value === "number" && value >= 0 && value <= maxRammingMultiplier;
}

export type CustomBattleLoadout = {
  vehicle: number;
  equipment?: number[] | null;
  consumables?: number[] | null;
  crew_perks?: (number[] | null)[];
  crew_perk_efficiency?: (number | null)[];
  hit_points?: number | null;
  ramming_dealt_multiplier?: number | null;
  ramming_received_multiplier?: number | null;
  ammunition?: [shell: number, rounds: number][] | null;
  modules?: BattleModules;
};

export type BotBehavior = "stationary" | "connector";

export type AdminBattleSetup = {
  arena_type: number;
  duration_seconds: number;
  players: {
    account_id: number;
    team: number;
    tactical_unit?: number;
    inventory_id: number | null;
    loadout?: CustomBattleLoadout;
    owned_overrides?: CustomBattleLoadout;
  }[];
  bots: {
    team: number;
    behavior: BotBehavior;
    connector_id?: string;
    loadout: CustomBattleLoadout;
  }[];
  parameters?: Record<string, number>;
};

export type SavedPlayer = AdminBattleSetup["players"][number] & {
  name: string;
  unselected?: boolean;
};
export type BattleBotDraft = Omit<AdminBattleSetup["bots"][number], "connector_id"> & {
  connector_name?: string | null;
};

export type SavedBattleSetup = {
  arena_type: number;
  duration_seconds: number;
  players: SavedPlayer[];
  bots: BattleBotDraft[];
  parameters: Record<string, number>;
};

export const battlePageSize = 30;
export type BattleCollection = "saved" | "history";
export type BattleSummary = {
  id: string;
  name: string | null;
  map_name: string;
  player_count: number;
  bot_count: number;
  created_at: number;
};
export type BattlePage = { data: BattleSummary[]; total: number };

type Unselected = { kind: "unselected" };
export type GarageSeat = Unselected | { kind: "observer" } | { kind: "owned"; inventoryId: number };
type CatalogSeat = Unselected | { kind: "custom"; loadout: CustomBattleLoadout };

export type PlayerDraft = {
  name: string;
  account_id: number;
  team: number;
  tactical_unit?: number;
  picker: "garage" | "catalog";
  garageSeat: GarageSeat;
  catalogSeat: CatalogSeat;
  ownedEdits: Record<number, CustomBattleLoadout>;
};

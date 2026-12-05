export type PlayerRole = "player" | "admin";

export interface PlayerRecord {
  id: string;
  username: string;
  display_name: string;
  role: PlayerRole;
}

export type NewPlayer = Omit<PlayerRecord, "id" | "role"> & { password: string };

export const currencies = [
  ["credits", "Credits"],
  ["gold", "Gold"],
  ["bonds", "Bonds"],
  ["free_xp", "Free XP"],
  ["equipment_components", "Experimental Equipment components"],
] as const;

export type Currency = (typeof currencies)[number][0];
export type OwnedCosmetics = Record<number, number>;

export interface Vehicle {
  key: string;
  name: string;
  tier: number | null;
}

export interface CatalogVehicle extends Vehicle {
  id: number;
}

export interface GarageVehicle extends Vehicle {
  inventory_id: number;
  stat_trackers: OwnedCosmetics;
}

export type PlayerGarage = Record<Currency, string> & {
  display_name: string;
  slots: number;
  vehicles: Vehicle[];
};

export type Garage = Omit<PlayerGarage, "vehicles"> & {
  vehicles: GarageVehicle[];
  attachments: OwnedCosmetics;
  styles_2d: OwnedCosmetics;
  styles_3d: OwnedCosmetics;
  crew_skins: OwnedCosmetics;
  special_recruits: OwnedCosmetics;
  depot: Record<number, number>;
};

export interface DepotItem {
  id: number;
  name: string;
}

export interface SpecialRecruit {
  id: number;
  name: string;
  countries: DepotItem[];
}

export type DepotGrantKind =
  | "crew_book"
  | "experimental_equipment"
  | "bounty_equipment"
  | "improved_equipment";

export interface Cosmetic {
  id: number;
  name: string;
  max_owned: number | null;
}

export type Grant =
  | { kind: "currency"; currency: Currency; amount: number }
  | { kind: "vehicle"; vehicle: number }
  | { kind: DepotGrantKind; id: number; count: number }
  | { kind: "attachment" | "style2d" | "style3d" | "crew_skin"; id: number; count: number }
  | { kind: "special_recruit"; id: number }
  | { kind: "stat_tracker"; vehicle: number; id: number; count: number };

export interface GrantResult {
  garage: Garage;
  delivery: "queued_for_garage" | "on_next_sync";
}

export type PlayerCredentials = {
  email: string;
  username: string;
  password: string;
};

export type Registration = PlayerCredentials & { confirm_password: string };

export type AdminSession =
  | { status: "setup_required" }
  | { status: "signed_out"; registration_open: boolean }
  | { status: "authenticated"; player: PlayerRecord; store_enabled: boolean };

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

export type CustomBattleLoadout = {
  vehicle: number;
  equipment?: number[] | null;
  consumables?: number[] | null;
  crew_perks?: (number[] | null)[];
  crew_perk_efficiency?: (number | null)[];
  hit_points?: number;
  ramming_dealt_multiplier?: number;
  ramming_received_multiplier?: number;
  ammunition?: [shell: number, rounds: number][];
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

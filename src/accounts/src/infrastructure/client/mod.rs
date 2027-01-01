mod account;
mod battle_mobility;
mod battle_performance;
mod battle_readiness;
pub(super) mod custom_battle_loadout;
pub use custom_battle_loadout::{CustomBattleLoadout, CustomBattleLoadoutOptions};
mod cosmetic_catalog;
mod cosmetic_inventory;
mod outfit;
mod shell_effects;
pub use cosmetic_catalog::cosmetic_item;
pub use outfit::decode_outfits;
mod consumables;
mod crew;
mod crew_books;
mod crew_conversion;
mod crew_skins;
mod depot;
mod directives;
mod equipment;
mod grants;
mod item_defs;
mod item_prices;
mod items;
pub(crate) use items::IntCompactDescr;
mod localization;
mod module_defs;
mod progression;
mod shop;
mod special_recruits;
pub use special_recruits::{SpecialRecruitCountry, SpecialRecruitGrantEntry};
mod starter_garage;
mod store_catalog;
mod supply_slots;
mod vehicle_defs;
pub use grants::{CosmeticGrantEntry, VehicleCatalogEntry};
mod vehicle_sales;

use crate::{
    AccountSnapshot, AmmoError, AmmunitionChange, AmmunitionRules, ShellCurrency, ShellPrice,
    ShellSelection, StoreOffer,
    contract::{AccountView, PreparedAccount},
};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, RwLock},
};
use wot_platform::client_formats::pickle::Value;
use wot_resources::ResourceBundle;

pub struct GarageCatalog {
    templates: RwLock<HashMap<String, Arc<CatalogVehicle>>>,
    offers: BTreeMap<i32, vehicle_defs::VehicleOffer>,
    keys: HashMap<String, i32>,
    tech_tree: BTreeSet<i32>,
    filesystem: ResourceBundle,
    passports: Vec<crew::Passports>,
    crew_books: BTreeMap<i32, crew_books::CrewBook>,
    crew_skins: BTreeMap<u16, crew_skins::CrewSkin>,
    special_recruits: BTreeMap<i32, special_recruits::SpecialRecruit>,
    prices: item_prices::ItemPrices,
    cosmetics: cosmetic_catalog::CosmeticCatalog,
    shell_prices: BTreeMap<i32, ShellPrice>,
    shell_effects: shell_effects::ShellEffectCatalog,
    battle_armor: wot_resources::catalog::CombatModels,
    equipment: crate::EquipmentRules,
    equipment_grants: equipment::EquipmentGrantCatalog,
    battle_mobility: battle_mobility::BattleMobility,
    store_offers: Vec<StoreOffer>,
    directives: crate::DirectiveRules,
    consumables: crate::ConsumableRules,
    consumable_names: BTreeMap<i32, String>,
    perk_names: BTreeMap<u8, String>,
    supply_slots: supply_slots::SupplySlots,
    observer_descriptor: Option<Vec<u8>>,
    elite_progression_trees: BTreeSet<String>,
    pub(crate) shop: Arc<Vec<u8>>,
}

pub(crate) struct CatalogVehicle {
    template: account::Vehicle,
    crew_roles: Vec<Vec<u8>>,
    modules: module_defs::VehicleModules,
    equipment: crate::EquipmentVehicle,
    supply_slots: supply_slots::VehicleSupplySlots,
    elite_by_progression: bool,
    customization_nation: String,
    default_emblem: Option<u16>,
}

impl CatalogVehicle {
    pub(crate) fn module_rules(&self) -> &crate::ModuleRules {
        &self.modules.rules
    }

    pub(crate) fn equipment(&self) -> &crate::EquipmentVehicle {
        &self.equipment
    }

    pub(crate) fn consumable_slots(&self) -> usize {
        self.supply_slots.consumables
    }

    pub(crate) fn directive_slots(&self) -> usize {
        self.supply_slots.directives
    }

    pub(crate) fn exterior_slots(
        &self,
        loadout: &crate::ModuleLoadout,
    ) -> Option<crate::VehicleCosmeticSlots> {
        self.modules.exterior_slots(loadout)
    }

    fn is_elite(&self, defaults: &BTreeSet<i32>, unlocks: &BTreeSet<i32>) -> bool {
        self.modules
            .rules
            .is_elite(self.elite_by_progression, defaults, unlocks)
    }

    fn project(
        &self,
        owned: &crate::OwnedVehicle,
        snapshot: &AccountSnapshot,
    ) -> Result<account::Vehicle> {
        let mut vehicle = self.template.clone();
        let installed = self.modules.rules.loadout(snapshot, owned.inventory_id);
        self.modules.project(&mut vehicle.descr, &installed)?;
        vehicle.directive = snapshot
            .progression
            .directive_slot(owned.inventory_id)
            .installed;
        vehicle.consumables = snapshot
            .progression
            .vehicle_consumables(owned.inventory_id)
            .layout;
        vehicle.equipment = snapshot.progression.equipment_layout(owned.inventory_id);
        vehicle.descr.optional_devices = vehicle
            .equipment
            .get(..self.equipment.slots)
            .context("Invalid equipment slot count")?
            .iter()
            .rev()
            .map(|&item| (item != 0).then(|| items::IntCompactDescr::from_int(i64::from(item)).id))
            .collect();
        self.ammunition_rules(&installed)
            .context("Missing gun ammunition rules")?
            .validate_layout(owned.ammunition.loaded.iter().copied())?;
        vehicle.shells.clone_from(&owned.ammunition.loaded);
        Ok(vehicle)
    }

    pub(crate) fn ammunition_rules(
        &self,
        installed: &crate::ModuleLoadout,
    ) -> Option<&AmmunitionRules> {
        self.modules.ammunition.get(&(
            *installed.get(&crate::ModuleKind::Turret)?,
            *installed.get(&crate::ModuleKind::Gun)?,
        ))
    }
}

impl GarageCatalog {
    pub(crate) fn service_prices(&self) -> crate::ServicePrices<'_> {
        crate::ServicePrices {
            shells: &self.shell_prices,
            consumables: &self.consumables,
            directives: &self.directives,
        }
    }

    #[tracing::instrument(name = "accounts.training_observer_descriptor", skip_all, fields(ddd.bounded_context.name = "accounts", output.bytes = self.observer_descriptor.as_ref().map(Vec::len)))]
    pub fn training_observer_descriptor(&self) -> Option<&[u8]> {
        self.observer_descriptor.as_deref()
    }

    #[tracing::instrument(name = "accounts.training_vehicle_descriptor", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.inventory_id = inventory_id), err)]
    pub fn training_vehicle_descriptor(
        &self,
        snapshot: &AccountSnapshot,
        inventory_id: i64,
    ) -> Result<Option<Vec<u8>>> {
        let Some(owned) = snapshot
            .vehicles
            .iter()
            .find(|vehicle| vehicle.inventory_id == inventory_id)
        else {
            return Ok(None);
        };
        let vehicle = self.vehicle(&owned.catalog_key)?.project(owned, snapshot)?;
        Ok(Some(vehicle.descr.encode()))
    }

    fn locked_style(&self, key: &str) -> Option<u16> {
        self.cosmetics
            .locked_style(self.offers.get(self.keys.get(key)?)?)
    }

    #[tracing::instrument(name = "accounts.battle_vehicle", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = (snapshot.id > 0).then_some(snapshot.id), input.inventory_id = inventory_id, output.view_range_metres = tracing::field::Empty, output.moving_concealment = tracing::field::Empty, output.still_concealment = tracing::field::Empty, output.bytes = tracing::field::Empty, output.crew.count = tracing::field::Empty, output.outfit.bytes = tracing::field::Empty, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty), err)]
    pub(crate) fn battle_vehicle(
        &self,
        snapshot: &AccountSnapshot,
        inventory_id: i64,
    ) -> Result<Option<crate::contract::BattleVehicle>> {
        let span = tracing::Span::current();
        let Some(owned) = snapshot
            .vehicles
            .iter()
            .find(|vehicle| vehicle.inventory_id == inventory_id)
        else {
            span.record("output.outcome", "vehicle_unavailable");
            return Ok(None);
        };
        let catalog = self.vehicle(&owned.catalog_key)?;
        let loadout = catalog.modules.rules.loadout(snapshot, inventory_id);
        let Some(health) = loadout
            .get(&crate::ModuleKind::Turret)
            .and_then(|turret| catalog.modules.training_health.get(turret))
            .copied()
        else {
            span.record("output.outcome", "health_unavailable");
            span.record("otel.status_code", "ERROR");
            tracing::error!("Training vehicle has no health definition");
            return Ok(None);
        };
        let Some(mut performance) = catalog.modules.battle_performance(&loadout) else {
            span.record("output.outcome", "performance_unavailable");
            span.record("otel.status_code", "ERROR");
            tracing::error!("Missing equipped vehicle performance");
            return Ok(None);
        };
        let projected = catalog.project(owned, snapshot)?;
        let roster = &snapshot.crew;
        let crew_vehicle = self.crew_vehicle(catalog.modules.rules.vehicle)?;
        let mut trained = BTreeSet::new();
        for id in roster
            .seats(inventory_id, catalog.crew_roles.len())
            .into_iter()
            .flatten()
        {
            if let Some(member) = roster.members.get(&id)
                && crew_vehicle.perks_active_for(member, self)?
            {
                trained.insert(id);
            }
        }
        let crew = battle_mobility::BattleCrew { roster, trained };
        let health_factor = self.battle_mobility.apply(
            &mut performance,
            &projected,
            &catalog,
            &crew,
            inventory_id,
            &loadout,
        );
        let health = if health_factor == 1.0 {
            health
        } else {
            let scaled = f32::from(health) * health_factor;
            ((scaled.round() / 10.0).ceil() * 10.0) as i16
        };
        if let Some(spotting) = &mut performance.spotting {
            span.record("output.view_range_metres", spotting.view_range);
            span.record("output.moving_concealment", spotting.moving_concealment);
            span.record("output.still_concealment", spotting.still_concealment);
            spotting.modifiers.seasonal_camouflage = self.cosmetics.seasonal_camouflage(
                &snapshot.progression.cosmetics,
                inventory_id,
                projected.locked_style,
                catalog.modules.camouflage_bonus,
                catalog.modules.custom_default_camouflage,
            );
        }
        let outfits = outfit::battle_outfits(
            &snapshot.progression.cosmetics,
            inventory_id,
            projected.locked_style,
        );
        let descriptor = projected.descr.encode();
        let ammunition = projected
            .shells
            .into_iter()
            .map(|(shell, count)| Ok((shell, u16::try_from(count)?)))
            .collect::<Result<_>>()?;
        let crew_size = catalog.crew_roles.len();
        span.record("output.bytes", descriptor.len());
        span.record("output.crew.count", crew_size);
        span.record(
            "output.outfit.bytes",
            outfits.winter.len() + outfits.summer.len() + outfits.desert.len(),
        );
        span.record("output.outcome", "prepared");
        Ok(Some(crate::contract::BattleVehicle {
            vehicle_type_id: projected.descr.int_descr().to_int(),
            tier: self
                .offers
                .get(&catalog.modules.rules.vehicle)
                .and_then(|offer| offer.level)
                .and_then(|level| u8::try_from(level).ok())
                .context("Missing battle vehicle tier")?,
            economics: catalog.modules.economics(&loadout),
            descriptor,
            fittings: wot_shared_kernel::BattleFittings {
                chassis: loadout.get(&crate::ModuleKind::Chassis).copied(),
                turret: loadout.get(&crate::ModuleKind::Turret).copied(),
                gun: loadout.get(&crate::ModuleKind::Gun).copied(),
                engine: loadout.get(&crate::ModuleKind::Engine).copied(),
                fuel_tank: loadout.get(&crate::ModuleKind::FuelTank).copied(),
                radio: loadout.get(&crate::ModuleKind::Radio).copied(),
                equipment: projected.equipment.to_vec(),
                consumables: projected.consumables.to_vec(),
                directive: projected.directive,
            },
            outfits,
            health,
            crew_size,
            performance,
            ammunition,
        }))
    }

    #[cfg(any(test, feature = "integration-test-support"))]
    pub fn load(fs: ResourceBundle, keys: &[String]) -> Result<Self> {
        Self::load_with_store_terms(
            fs,
            keys,
            crate::contract::StoreCatalogTerms {
                bond_vehicles: &[],
                crew_skin_gold_price: |_| None,
                directive_category: |_, _| None,
            },
        )
    }

    pub fn load_with_store_terms(
        fs: ResourceBundle,
        keys: &[String],
        store_terms: crate::contract::StoreCatalogTerms,
    ) -> Result<Self> {
        let passports = (0..item_defs::NATIONS.len())
            .map(|nation| crew::Passports::load(&fs, nation as u8))
            .collect::<std::io::Result<Vec<_>>>()?;
        let mut prices = item_prices::ItemPrices::load(&fs)?;
        let cosmetics = cosmetic_catalog::CosmeticCatalog::load(&fs, &mut prices)?;
        cosmetic_catalog::index_exterior_shop(&fs, &mut prices)?;
        let crew_books = crew_books::load(&fs, &mut prices)?;
        let crew_skins = crew_skins::load(&fs, &mut prices)?;
        let special_recruits = special_recruits::load(&fs)?;
        let (equipment, equipment_grants) = equipment::load(&fs, &prices)?;
        let directives = directives::load(&fs, &prices)?;
        let (consumables, consumable_names) = consumables::load(&fs, &prices)?;
        let perk_names = custom_battle_loadout::perk_names(&fs);
        let battle_mobility = battle_mobility::BattleMobility::load(&fs)?;
        let supply_slots = supply_slots::SupplySlots::load(&fs)?;
        // The client reserves tree IDs starting at 10000 for vehicle skill trees.
        let elite_progression_trees = fs
            .post_progression_trees()?
            .into_iter()
            .filter_map(|(name, id)| (id >= 10_000).then_some(name))
            .collect();
        let shop = Arc::new(shop::Shop::new(&prices, &equipment)?.data);
        let shell_prices: BTreeMap<_, _> = prices
            .prices
            .iter()
            .filter_map(|(id, price)| {
                if id.item_type != items::item_type::SHELL || prices.not_in_shop.contains(id) {
                    return None;
                }
                let currency = match price.currency {
                    "credits" => ShellCurrency::Credits,
                    "gold" => ShellCurrency::Gold,
                    _ => return None,
                };
                Some((
                    id.to_int() as i32,
                    ShellPrice {
                        currency,
                        amount: price.amount,
                    },
                ))
            })
            .collect();
        let offers = vehicle_defs::offers(&fs, &prices)?;
        let catalog_keys = offers
            .iter()
            .map(|(&id, offer)| (offer.key.clone(), id))
            .collect();
        let observer_descriptor = offers
            .values()
            .find(|offer| offer.key == "ussr:Observer" && offer.tags.contains("observer"))
            .and_then(|offer| {
                match item_defs::VehicleDef::load(&fs, "ussr", "Observer", offer, &supply_slots) {
                    Ok(vehicle) => Some(vehicle.descr.encode()),
                    Err(error) => {
                        tracing::warn!(%error, "Training Room observer vehicle is unavailable");
                        None
                    }
                }
            });
        let shell_effects = shell_effects::ShellEffectCatalog::load(&fs)?;
        let battle_armor = wot_resources::catalog::CombatModels::load(&fs)?;
        let mut catalog = Self {
            templates: RwLock::new(HashMap::new()),
            offers,
            keys: catalog_keys,
            tech_tree: BTreeSet::new(),
            filesystem: fs,
            passports,
            crew_books,
            crew_skins,
            special_recruits,
            prices,
            cosmetics,
            shell_prices,
            shell_effects,
            battle_armor,
            equipment,
            equipment_grants,
            battle_mobility,
            store_offers: Vec::new(),
            directives,
            consumables,
            consumable_names,
            perk_names,
            supply_slots,
            observer_descriptor,
            elite_progression_trees,
            shop,
        };
        catalog.validate_vehicle_variants();
        catalog
            .cosmetics
            .label_style_grants(&catalog.offers, &catalog.filesystem);
        catalog.tech_tree =
            starter_garage::tech_tree(&catalog.filesystem, &catalog.keys, &catalog.offers)?;
        catalog.store_offers = store_catalog::load(&catalog, store_terms)?;
        catalog
            .store_offers
            .extend_from_slice(catalog.cosmetics.store_styles());
        for key in keys {
            catalog.vehicle(key)?;
        }
        Ok(catalog)
    }

    pub(crate) fn vehicle(&self, key: &str) -> Result<Arc<CatalogVehicle>> {
        let offer = self
            .keys
            .get(key)
            .and_then(|id| self.offers.get(id))
            .with_context(|| format!("Unknown garage vehicle {key}"))?;
        if let Some(vehicle) = self
            .templates
            .read()
            .map_err(|_| anyhow::anyhow!("Vehicle catalog lock poisoned"))?
            .get(key)
        {
            return Ok(vehicle.clone());
        }
        let (nation, name) = key
            .split_once(':')
            .context("Vehicle key must be nation:name")?;
        let def =
            item_defs::VehicleDef::load(&self.filesystem, nation, name, offer, &self.supply_slots)
                .with_context(|| format!("Load garage vehicle {key}"))?;
        let modules = module_defs::VehicleModules::load(
            &self.filesystem,
            nation,
            name,
            &def,
            &self.prices,
            &self.shell_prices,
            &self.shell_effects,
            &self.battle_armor,
        )
        .with_context(|| format!("Load modules for {key}"))?;
        let equipment = def.equipment.clone();
        let shells = def
            .default_ammo()
            .into_iter()
            .map(|(id, count)| (id.to_int() as i32, count))
            .collect();
        let vehicle = Arc::new(CatalogVehicle {
            template: account::Vehicle {
                descr: def.descr,
                locked_style: self.locked_style(key),
                crew_slots: def.crew_roles.len(),
                equipment: Default::default(),
                directive: None,
                consumables: Default::default(),
                shells,
            },
            crew_roles: def.crew_roles,
            customization_nation: def.customization_nation,
            default_emblem: def.default_emblem,
            supply_slots: def.supply_slots,
            elite_by_progression: def
                .post_progression_tree
                .as_ref()
                .is_some_and(|tree| self.elite_progression_trees.contains(tree)),
            modules,
            equipment,
        });
        let mut cache = self
            .templates
            .write()
            .map_err(|_| anyhow::anyhow!("Vehicle catalog lock poisoned"))?;
        Ok(cache.entry(key.to_owned()).or_insert(vehicle).clone())
    }

    pub fn equipment_upgrades_enabled(&self) -> bool {
        self.equipment
            .items
            .values()
            .any(|device| device.upgrade.is_some())
    }

    pub fn shop_revision(&self) -> i32 {
        shop::SHOP_REVISION
    }

    #[tracing::instrument(name = "accounts.plan_ammunition", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.revision = snapshot.revision, input.inventory_id = inventory_id), err)]
    pub fn plan_ammunition(
        &self,
        snapshot: AccountSnapshot,
        inventory_id: i64,
        requested: &[ShellSelection],
    ) -> Result<AmmunitionChange, AmmoError> {
        let owned = snapshot
            .vehicles
            .iter()
            .find(|vehicle| vehicle.inventory_id == inventory_id)
            .ok_or(AmmoError::VehicleNotFound)?;
        let template = self.vehicle(&owned.catalog_key).map_err(|error| {
            tracing::error!(%error,"Load ammunition catalog failed");
            AmmoError::VehicleNotFound
        })?;
        let installed = template.modules.rules.loadout(&snapshot, inventory_id);
        let rules = template
            .ammunition_rules(&installed)
            .ok_or(AmmoError::InvalidLayout)?;
        AmmunitionChange::plan(snapshot, inventory_id, rules, requested)
    }

    pub fn ammunition_response(&self, change: &AmmunitionChange) -> Value {
        wot_platform::pickle!({"shells": (account::shell_purchases_value(&change.purchases))})
    }

    #[tracing::instrument(name = "accounts.ammunition_diff", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = change.snapshot.id, input.previous_revision = change.previous_revision), err)]
    pub fn ammunition_diff(
        &self,
        previous: &AccountSnapshot,
        change: &AmmunitionChange,
    ) -> Result<Value> {
        let next = &change.snapshot;
        let owned = next
            .vehicles
            .iter()
            .find(|vehicle| vehicle.inventory_id == change.inventory_id)
            .context("Missing owned vehicle in ammunition diff")?;
        let vehicle = self.vehicle(&owned.catalog_key)?.project(owned, next)?;
        let depot = next
            .depot_shells
            .iter()
            .filter(|(id, count)| previous.depot_shells.get(id) != Some(*count))
            .map(|(&id, &count)| (Value::from(id), Value::from(count)))
            .chain(
                previous
                    .depot_shells
                    .keys()
                    .filter(|id| !next.depot_shells.contains_key(id))
                    .map(|&id| (Value::from(id), Value::None)),
            )
            .collect();
        let id = Value::from(owned.inventory_id);
        let replacement = Value::Tuple(vec![id.clone(), Value::from("_r")]);
        Ok(wot_platform::pickle!({
            "prevRev": (change.previous_revision),
            "rev": (next.revision),
            "inventory": {
                (i32::from(items::item_type::VEHICLE)): {
                    "shells": { (id): (vehicle.shells_value()) },
                    "shellsLayout": { (replacement): (vehicle.shells_layout_value()) },
                },
                (i32::from(items::item_type::SHELL)): (Value::Dict(depot)),
            },
            "stats": {"credits": (next.balances.credits), "gold": (next.balances.gold)},
        }))
    }

    #[tracing::instrument(name = "accounts.project_garage", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.revision = snapshot.revision, input.vehicle_count = snapshot.vehicles.len(), output.outfits.locked_count = tracing::field::Empty), err)]
    fn project_account(&self, snapshot: &AccountSnapshot) -> Result<account::AccountData> {
        let default_unlocks = self.default_unlocks(snapshot)?;
        let vehicles = snapshot
            .vehicles
            .iter()
            .map(|owned| self.vehicle(&owned.catalog_key)?.project(owned, snapshot))
            .collect::<Result<Vec<_>>>()?;
        tracing::Span::current().record(
            "output.outfits.locked_count",
            vehicles
                .iter()
                .filter(|vehicle| vehicle.locked_style.is_some())
                .count(),
        );
        Ok(account::AccountData {
            vehicles,
            ids: snapshot.vehicles.iter().map(|v| v.inventory_id).collect(),
            balances: snapshot.balances.clone(),
            crew: snapshot.crew.clone(),
            settings: snapshot.settings.clone(),
            depot_shells: snapshot.depot_shells.clone(),
            progression: snapshot.progression.clone(),
            elite_vehicles: self.elite_vehicles(snapshot, &default_unlocks)?,
            default_unlocks,
            premium_expires_at: snapshot.active_premium_until(),
            max_researched_tiers: self.max_researched_tiers(snapshot),
        })
    }

    #[tracing::instrument(name = "accounts.prepare", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.revision = snapshot.revision), err)]
    pub fn prepare(&self, snapshot: AccountSnapshot) -> Result<PreparedAccount> {
        let data = self.project_account(&snapshot)?;
        let cache = self.encode_garage(snapshot.revision, &data)?;
        Ok(PreparedAccount {
            snapshot: AccountView(snapshot),
            cache: Arc::new(cache),
        })
    }

    #[tracing::instrument(name = "accounts.encode_garage", skip_all, fields(ddd.bounded_context.name = "accounts", input.revision = revision, output.bytes = tracing::field::Empty), err)]
    fn encode_garage(&self, revision: i64, data: &account::AccountData) -> Result<Vec<u8>> {
        let cache = account::compress(&data.data(revision, self.tech_tree_economics()))?;
        tracing::Span::current().record("output.bytes", cache.len());
        Ok(cache)
    }
}

#[cfg(test)]
fn mechanic() -> &'static wot_screenplay::Actor<GarageCatalog> {
    use std::{path::Path, sync::LazyLock};
    use wot_screenplay::Actor;

    static MECHANIC: LazyLock<Actor<GarageCatalog>> = LazyLock::new(|| {
        let root = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(Path::new(&root)).unwrap();
        Actor::named("Garage mechanic").who_can(GarageCatalog::load(resources, &[]).unwrap())
    });
    &MECHANIC
}

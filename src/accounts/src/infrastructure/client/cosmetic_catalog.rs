mod styles;

use super::{
    GarageCatalog, item_defs,
    item_prices::{ItemPrices, Price},
    items::{IntCompactDescr, item_type},
    vehicle_defs::VehicleOffer,
};
use crate::{
    AccountSnapshot, Attachment, AttachmentRule, CosmeticChange, CosmeticItem, CosmeticKind,
    CosmeticPlacement, CosmeticRule, InscriptionSlot, OutfitSeason, PaintRegion, ProgressionError,
    VehicleCosmeticSlots, VehicleCost, VehicleSurface, change_cosmetics,
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use wot_resources::catalog::TranslationCatalog;
use wot_resources::pxml::Element;
use wot_resources::{ResourceBundle, catalog::CustomizationTable};

const STAT_TRACKER_TYPE: u8 = 13;
const ATTACHMENT_TYPE: u8 = 12;
const STYLE_TYPE: u8 = 4;
pub(super) const CAMOUFLAGE_TYPE: u8 = 2;

#[derive(Default)]
pub(super) struct CosmeticCatalog {
    definitions: BTreeMap<CosmeticItem, CosmeticDefinition>,
    prohibited_numbers: BTreeSet<String>,
    camouflage_factors: BTreeMap<u16, f32>,
    style_camouflages: BTreeMap<u16, [Option<u16>; 3]>,
    grant_names: BTreeMap<CosmeticItem, String>,
    store_styles: Vec<super::StoreOffer>,
    locked_styles: Vec<LockedStyle>,
    style_dimensions: BTreeMap<u16, StyleDimension>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StyleDimension {
    Two,
    Three,
}

struct LockedStyle {
    id: u16,
    include: Vec<VehicleFilter>,
    exclude: Vec<VehicleFilter>,
}

struct CosmeticDefinition {
    rule: CosmeticRule,
    available_for_custom_outfits: bool,
    include: Vec<VehicleFilter>,
    exclude: Vec<VehicleFilter>,
}

impl CosmeticDefinition {
    fn matches_vehicle(&self, key: &str, nation: &str, vehicle: &VehicleOffer) -> bool {
        let matches = |filter: &VehicleFilter| filter.matches(key, nation, vehicle);
        (self.include.is_empty() || self.include.iter().any(matches))
            && !self.exclude.iter().any(matches)
    }

    fn nation_and_tier_label(&self, nation_names: &BTreeMap<String, String>) -> Option<String> {
        if self.include.is_empty() {
            return None;
        }
        let mut labels = Vec::new();
        if self.include.iter().all(|filter| !filter.nations.is_empty()) {
            let names: BTreeSet<_> = self
                .include
                .iter()
                .flat_map(|filter| &filter.nations)
                .map(|nation| {
                    nation_names
                        .get(nation)
                        .cloned()
                        .unwrap_or_else(|| super::localization::humanize_item_name(nation))
                })
                .collect();
            labels.push(names.into_iter().collect::<Vec<_>>().join(", "));
        }
        if self.include.iter().all(|filter| !filter.levels.is_empty()) {
            let levels: BTreeSet<_> = self
                .include
                .iter()
                .flat_map(|filter| &filter.levels)
                .collect();
            let list = levels
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let unit = if levels.len() == 1 { "Tier" } else { "Tiers" };
            labels.push(format!("{unit} {list}"));
        }
        (!labels.is_empty()).then(|| labels.join(" · "))
    }
}

#[derive(Default)]
struct VehicleFilter {
    nations: BTreeSet<String>,
    levels: BTreeSet<i64>,
    vehicles: BTreeSet<String>,
    tags: BTreeSet<String>,
}

impl VehicleFilter {
    fn read(node: &Element) -> Result<Self> {
        let words = |key| {
            node.get_child_string(key)
                .unwrap_or_default()
                .split_whitespace()
        };
        Ok(Self {
            nations: words("nations").map(str::to_owned).collect(),
            levels: words("levels").map(str::parse).collect::<Result<_, _>>()?,
            vehicles: words("vehicles").map(str::to_owned).collect(),
            tags: words("tags").map(str::to_owned).collect(),
        })
    }

    fn matches(&self, key: &str, nation: &str, vehicle: &VehicleOffer) -> bool {
        (self.nations.is_empty() || self.nations.contains(nation))
            && (self.levels.is_empty()
                || vehicle
                    .level
                    .is_some_and(|level| self.levels.contains(&level)))
            && (self.vehicles.is_empty() || self.vehicles.contains(key))
            && (self.tags.is_empty() || self.tags.is_subset(&vehicle.tags))
    }
}

pub(super) fn index_exterior_shop(fs: &ResourceBundle, prices: &mut ItemPrices) -> Result<()> {
    let base_items: BTreeSet<_> = prices
        .prices
        .iter()
        .map(|(descriptor, _)| *descriptor)
        .filter(|descriptor| descriptor.item_type == item_type::CUSTOMIZATION)
        .map(|descriptor| (descriptor.nation, descriptor.id))
        .collect();
    let mut hidden = BTreeSet::new();
    let mut gate_styles = BTreeSet::new();
    if fs.customization().contains(CustomizationTable::Styles) {
        let styles = fs.customization().items(CustomizationTable::Styles)?;
        for (id, style, group) in styles.entries() {
            let id = id?;
            let tags = style
                .get_child_string("tags")
                .or_else(|| group.get_child_string("tags"))
                .unwrap_or_default();
            let tags: BTreeSet<_> = tags.split_whitespace().collect();
            hidden.insert((STYLE_TYPE, id));
            // These styles are intrinsically invisible to the carousel but satisfy the
            // hangar button's price-table membership check.
            if tags.contains("hiddenInUI") && !tags.contains("c11n3D") {
                gate_styles.insert(id);
            }
        }
    }
    for extension in fs.customization_extensions() {
        for (table, subtype) in [
            (CustomizationTable::Styles, STYLE_TYPE),
            (CustomizationTable::Camouflages, CAMOUFLAGE_TYPE),
            (CustomizationTable::Paints, 1),
            (CustomizationTable::Attachments, ATTACHMENT_TYPE),
            (CustomizationTable::StatTrackers, STAT_TRACKER_TYPE),
            (CustomizationTable::Decals, 3),
            (CustomizationTable::PersonalNumbers, 9),
            (CustomizationTable::Modifications, 5),
            (CustomizationTable::ProjectionDecals, 7),
        ] {
            if !extension.contains(table) {
                continue;
            }
            let definitions = extension.items(table)?;
            for (id, _, _) in definitions.entries() {
                let id = id.with_context(|| {
                    format!("{table:?} in extension {:?}", extension.extension())
                })?;
                if !base_items.contains(&(subtype, id)) {
                    hidden.insert((subtype, id));
                }
            }
        }
    }
    prices.catalog_only.extend(
        gate_styles
            .into_iter()
            .map(|id| cosmetic_descriptor(STYLE_TYPE, id)),
    );
    prices.not_in_shop.extend(
        hidden
            .into_iter()
            .map(|(subtype, id)| cosmetic_descriptor(subtype, id)),
    );
    Ok(())
}

fn style_display_name(style: &Element, names: &BTreeMap<String, String>) -> String {
    let key = style
        .get_child_string("userString")
        .and_then(|label| label.strip_prefix("#vehicle_customization:"))
        .unwrap_or_default();
    names
        .get(key)
        .map(|name| {
            name.strip_prefix('#')
                .and_then(|reference| reference.split_once(':').map(|(_, label)| label))
                .unwrap_or(name)
        })
        .filter(|name| !name.trim().is_empty() && *name != "?empty?")
        .map(str::to_owned)
        .or_else(|| {
            key.rsplit_once('/')
                .map(|(_, name)| super::localization::humanize_item_name(name))
        })
        .unwrap_or_else(|| "Unnamed style".to_owned())
}

impl CosmeticCatalog {
    pub(super) fn load(fs: &ResourceBundle, prices: &mut ItemPrices) -> Result<Self> {
        if !fs.customization().contains(CustomizationTable::Camouflages)
            && !fs.customization().contains(CustomizationTable::PriceGroups)
        {
            tracing::warn!("Resource bundle predates camouflage extraction");
            return Ok(Self::default());
        }
        let groups = fs.customization().price_groups()?;
        let mut catalog = Self::default();
        let names = fs
            .translations(TranslationCatalog::Customization)
            .unwrap_or_default();
        let progressive_decals = if fs
            .customization()
            .contains(CustomizationTable::ProjectionDecals)
        {
            fs.customization().progressive_decals()?
        } else {
            BTreeSet::new()
        };
        for (table, kind) in [
            (CustomizationTable::Camouflages, CosmeticKind::Camouflage),
            (CustomizationTable::Paints, CosmeticKind::Paint),
            (CustomizationTable::Attachments, CosmeticKind::Attachment),
            (CustomizationTable::StatTrackers, CosmeticKind::StatTracker),
            (CustomizationTable::Decals, CosmeticKind::Inscription),
            (
                CustomizationTable::PersonalNumbers,
                CosmeticKind::PersonalNumber,
            ),
            (CustomizationTable::Modifications, CosmeticKind::Effect),
            (
                CustomizationTable::ProjectionDecals,
                CosmeticKind::ProjectionDecal,
            ),
        ] {
            if table != CustomizationTable::Camouflages && !fs.customization().contains(table) {
                continue;
            }
            let list = fs.customization().items(table)?;
            for (id, item, group) in list.entries() {
                let id = id?;
                if kind == CosmeticKind::Camouflage {
                    let factor = item
                        .get_child_float("invisibilityFactor")
                        .or_else(|| group.get_child_float("invisibilityFactor"))
                        .unwrap_or(1.0);
                    if factor.is_finite() && factor >= 0.0 {
                        catalog.camouflage_factors.insert(id, factor);
                    }
                }
                let descriptor = cosmetic_descriptor(cosmetic_subtype(kind), id);
                let is_static_inscription = item
                    .get_child_string("type")
                    .or_else(|| group.get_child_string("type"))
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("inscription"));
                if (kind == CosmeticKind::Inscription && !is_static_inscription)
                    || (kind == CosmeticKind::Camouflage && id == 1)
                    || (kind == CosmeticKind::ProjectionDecal && progressive_decals.contains(&id))
                {
                    prices.not_in_shop.push(descriptor);
                    continue;
                }
                let (definition, display_price) = read_definition(item, group, &groups, kind)
                    .with_context(|| format!("Read cosmetic {kind:?} {id}"))?;
                if matches!(kind, CosmeticKind::Attachment | CosmeticKind::StatTracker)
                    && definition.available_for_custom_outfits
                {
                    let name = item
                        .get_child_string("userString")
                        .and_then(|label| label.strip_prefix("#vehicle_customization:"))
                        .and_then(|label| names.get(label))
                        .filter(|name| !name.trim().is_empty())
                        .cloned()
                        .or_else(|| {
                            item.get_child_string("name")
                                .filter(|name| !name.trim().is_empty())
                                .map(|name| name.replace('_', " "))
                        })
                        .unwrap_or_else(|| match kind {
                            CosmeticKind::StatTracker => "Unnamed stat tracker".to_owned(),
                            _ => "Unnamed attachment".to_owned(),
                        });
                    catalog.grant_names.insert((kind, id), name);
                }
                prices.prices.push((descriptor, display_price));
                if definition.rule.price.is_none() {
                    prices.not_in_shop.push(descriptor);
                }
                ensure!(
                    catalog.definitions.insert((kind, id), definition).is_none(),
                    "Duplicate cosmetic {kind:?} {id}"
                );
            }
        }
        if fs
            .customization()
            .contains(CustomizationTable::PersonalNumbers)
        {
            catalog.prohibited_numbers = fs.customization().prohibited_numbers()?;
        }
        if fs.customization().contains(CustomizationTable::Styles) {
            let styles = fs.customization().items(CustomizationTable::Styles)?;
            catalog.read_locked_styles(&styles)?;
            styles::load(&mut catalog, &styles, prices, &names)?;
        }
        Ok(catalog)
    }

    pub(super) fn seasonal_camouflage(
        &self,
        state: &crate::CosmeticState,
        inventory_id: i64,
        locked_style: Option<u16>,
        vehicle_bonus: f32,
        custom_default_camouflage: bool,
    ) -> [f32; 3] {
        let outfits = state.outfits.get(&inventory_id);
        let style = locked_style.or_else(|| outfits?.get(&OutfitSeason::Common)?.style);
        let styled = style.and_then(|id| self.style_camouflages.get(&id));
        let mut bonuses = [0.0; 3];
        for (index, season) in [
            OutfitSeason::Winter,
            OutfitSeason::Summer,
            OutfitSeason::Desert,
        ]
        .into_iter()
        .enumerate()
        {
            let layout = outfits.and_then(|seasons| seasons.get(&season));
            let custom = layout
                .and_then(|layout| layout.camouflage.get(&VehicleSurface::Hull))
                .map(|camo| camo.id);
            let default =
                (custom_default_camouflage && style.is_none() && layout.is_none()).then_some(1);
            let camo = custom
                .filter(|_| locked_style.is_none())
                .or_else(|| styled.and_then(|ids| ids[index]))
                .or(default);
            bonuses[index] = camo
                .and_then(|id| self.camouflage_factors.get(&id))
                .copied()
                .unwrap_or_default()
                * vehicle_bonus;
        }
        bonuses
    }

    pub(super) fn grantable_cosmetics(
        &self,
        kind: CosmeticKind,
    ) -> impl Iterator<Item = (u16, &str, Option<u32>)> {
        self.grant_names
            .range((kind, 0)..=(kind, u16::MAX))
            .filter_map(move |(&item, name)| {
                let rule = self.grantable_rule(item)?;
                Some((item.1, name.as_str(), rule.max_owned))
            })
    }

    pub(super) fn style_dimension(&self, id: u16) -> Option<StyleDimension> {
        self.style_dimensions.get(&id).copied()
    }

    pub(super) fn style_grant_limit(
        &self,
        id: u16,
        dimension: StyleDimension,
    ) -> Option<Option<u32>> {
        if self.style_dimension(id) != Some(dimension) {
            return None;
        }
        self.grantable_rule((CosmeticKind::Style, id))
            .map(|rule| rule.max_owned)
    }

    pub(super) fn label_style_grants(
        &mut self,
        vehicles: &BTreeMap<i32, VehicleOffer>,
        fs: &ResourceBundle,
    ) {
        let nations = fs
            .translations(TranslationCatalog::Nations)
            .unwrap_or_default();
        for (&id, &dimension) in &self.style_dimensions {
            let item = (CosmeticKind::Style, id);
            let Some(definition) = self.definitions.get(&item) else {
                continue;
            };
            let targets_specific_vehicles = !definition.include.is_empty()
                && definition
                    .include
                    .iter()
                    .all(|filter| !filter.vehicles.is_empty());
            if dimension == StyleDimension::Two && !targets_specific_vehicles {
                if let Some(name) = self.grant_names.get_mut(&item)
                    && let Some(compatibility) = definition.nation_and_tier_label(&nations)
                {
                    *name = format!("{name} ({compatibility})");
                }
                continue;
            }
            let mut compatible = BTreeSet::new();
            let mut locked = BTreeSet::new();
            for vehicle in vehicles.values() {
                let Some((nation, _)) = vehicle.key.split_once(':') else {
                    continue;
                };
                if !definition.matches_vehicle(&vehicle.key, nation, vehicle) {
                    continue;
                }
                if allows_custom_outfit(vehicle) {
                    compatible.insert(vehicle.name.as_str());
                } else {
                    locked.insert(vehicle.name.as_str());
                }
            }
            if let Some(name) = self.grant_names.get_mut(&item) {
                let description = if !compatible.is_empty() {
                    compatible.into_iter().collect::<Vec<_>>().join(", ")
                } else if !locked.is_empty() {
                    format!(
                        "{}, outfit locked",
                        locked.into_iter().collect::<Vec<_>>().join(", ")
                    )
                } else {
                    "No compatible tank in catalog".to_owned()
                };
                *name = format!("{name} ({description})");
            }
        }
        let mut counts = BTreeMap::new();
        for (&id, &dimension) in &self.style_dimensions {
            if let Some(name) = self.grant_names.get(&(CosmeticKind::Style, id)) {
                *counts.entry((dimension, name.clone())).or_insert(0) += 1;
            }
        }
        let mut variants = BTreeMap::new();
        for (&id, &dimension) in &self.style_dimensions {
            if let Some(name) = self.grant_names.get_mut(&(CosmeticKind::Style, id)) {
                let key = (dimension, name.clone());
                if counts.get(&key).is_some_and(|&count| count > 1) {
                    let variant = variants.entry(key).or_insert(0);
                    *variant += 1;
                    *name = format!("{name} · Variant {variant}");
                }
            }
        }
    }

    pub(super) fn grantable_rule(&self, item: CosmeticItem) -> Option<&CosmeticRule> {
        let definition = self.definitions.get(&item)?;
        definition
            .available_for_custom_outfits
            .then_some(&definition.rule)
    }

    pub(super) fn attachment_fits(
        &self,
        exterior: &VehicleCosmeticSlots,
        slot_id: u16,
        attachment: &Attachment,
    ) -> bool {
        let Some(slot) = exterior.attachment_slots.get(&slot_id) else {
            return false;
        };
        self.grantable_rule((CosmeticKind::Attachment, attachment.id)).is_some_and(|rule| {
            matches!(&rule.placement, CosmeticPlacement::Attachment(rule) if rule.fits(slot, attachment))
        })
    }

    fn read_locked_styles(
        &mut self,
        styles: &wot_resources::catalog::CustomizationItems,
    ) -> Result<()> {
        for (id, style, group) in styles.entries() {
            let tags = style
                .get_child_string("tags")
                .or_else(|| group.get_child_string("tags"))
                .unwrap_or_default();
            if !tags.split_whitespace().any(|tag| tag == "lockedOnVehicle") {
                continue;
            }
            let Some(filter) = style
                .get_child_element("vehicleFilter")
                .or_else(|| group.get_child_element("vehicleFilter"))
            else {
                continue;
            };
            let include = filter
                .iter_child_elements()
                .filter(|(kind, _)| *kind == "include")
                .map(|(_, node)| VehicleFilter::read(node))
                .collect::<Result<Vec<_>>>()?;
            let exclude = filter
                .iter_child_elements()
                .filter(|(kind, _)| *kind == "exclude")
                .map(|(_, node)| VehicleFilter::read(node))
                .collect::<Result<Vec<_>>>()?;
            self.locked_styles.push(LockedStyle {
                id: id?,
                include,
                exclude,
            });
        }
        Ok(())
    }

    pub(super) fn locked_style(&self, vehicle: &VehicleOffer) -> Option<u16> {
        let (nation, _) = vehicle.key.split_once(':')?;
        let mut matches = self.locked_styles.iter().filter(|style| {
            let matches_vehicle =
                |filter: &VehicleFilter| filter.matches(&vehicle.key, nation, vehicle);
            style
                .include
                .iter()
                .any(|filter| !filter.vehicles.is_empty() && matches_vehicle(filter))
                && !style.exclude.iter().any(matches_vehicle)
        });
        let style = matches.next()?;
        matches.next().is_none().then_some(style.id)
    }

    fn rules_for(
        &self,
        key: &str,
        nation: &str,
        vehicle: &VehicleOffer,
        exterior: &VehicleCosmeticSlots,
        kind: Option<CosmeticKind>,
    ) -> BTreeMap<CosmeticItem, CosmeticRule> {
        if !allows_custom_outfit(vehicle) {
            return BTreeMap::new();
        }
        self.definitions
            .iter()
            .filter(|(item, _)| kind.is_none_or(|kind| item.0 == kind))
            .filter_map(|(&id, definition)| {
                if !definition.available_for_custom_outfits
                    || !definition.matches_vehicle(key, nation, vehicle)
                {
                    return None;
                }
                let mut rule = definition.rule.clone();
                let can_fit = match &mut rule.placement {
                    CosmeticPlacement::Camouflage { surfaces, .. } => {
                        surfaces.retain(|surface| exterior.camouflage.contains(surface));
                        !surfaces.is_empty()
                    }
                    CosmeticPlacement::Inscription { slots, .. } => {
                        slots.retain(|slot| exterior.inscriptions.contains(slot));
                        !slots.is_empty()
                    }
                    CosmeticPlacement::Paint { units_by_region } => {
                        units_by_region.retain(|region, _| exterior.paints.contains(region));
                        !units_by_region.is_empty()
                    }
                    CosmeticPlacement::Style => true,
                    CosmeticPlacement::Effect => exterior.effect_slot,
                    CosmeticPlacement::StatTracker => !exterior.stat_tracker_slots.is_empty(),
                    CosmeticPlacement::Attachment(rule) => exterior
                        .attachment_slots
                        .values()
                        .any(|slot| slot.apply_type == rule.apply_type),

                    CosmeticPlacement::ProjectionDecal { form, .. } => exterior
                        .projection_slots
                        .values()
                        .any(|slot| slot.supports_form(form.as_deref())),
                };
                can_fit.then_some((id, rule))
            })
            .collect()
    }
}

fn allows_custom_outfit(vehicle: &VehicleOffer) -> bool {
    !["lockOutfit", "lockExceptProgression", "event_battles"]
        .iter()
        .any(|tag| vehicle.tags.contains(*tag))
}

pub(super) fn has_camouflage_area(part: &Element, area: &str) -> bool {
    part.get_child_value_at(&["customization", "customizableVehicleAreas", "camouflage"])
        .and_then(|value| value.as_string())
        .is_some_and(|areas| {
            areas
                .split_whitespace()
                .any(|name| name.eq_ignore_ascii_case(area))
        })
}

fn read_definition(
    item: &Element,
    group: &Element,
    groups: &BTreeMap<String, wot_resources::catalog::PriceDefinition>,
    kind: CosmeticKind,
) -> Result<(CosmeticDefinition, Price)> {
    let text = |key| {
        item.get_child_string(key)
            .or_else(|| group.get_child_string(key))
    };
    let section = |key| {
        item.get_child_element(key)
            .or_else(|| group.get_child_element(key))
    };

    let price_definition = if item.get_child("price").is_some() {
        wot_resources::catalog::PriceDefinition::from_definition(item)
    } else {
        let group_name = text("priceGroup").context("Missing price group")?;
        groups
            .get(group_name)
            .copied()
            .with_context(|| format!("Unknown price group {group_name}"))?
    };
    let display_price = price_definition.price;
    let excluded = |node: &Element| item_defs::xml_flag(node, "notInShop");
    let vehicle_bound =
        text("tags").is_some_and(|tags| tags.split_whitespace().any(|tag| tag == "vehicleBound"));
    let restricted = text("requiredToken").is_some_and(|token| !token.is_empty())
        || text("tags").is_some_and(|tags| {
            tags.split_whitespace()
                .any(|tag| matches!(tag, "styleOnly" | "hiddenInUI"))
        });
    let price = Some(display_price)
        .filter(|price| {
            price.amount > 0
                && !vehicle_bound
                && kind != CosmeticKind::StatTracker
                && !restricted
                && !excluded(item)
                && !price_definition.not_in_shop
        })
        .and_then(|price| match price.currency {
            "gold" => Some(VehicleCost {
                gold: price.amount,
                credits: 0,
            }),
            "credits" => Some(VehicleCost {
                gold: 0,
                credits: price.amount,
            }),
            _ => None,
        });
    let mut seasons = text("season")
        .unwrap_or("ALL")
        .split_whitespace()
        .try_fold(BTreeSet::new(), |mut seasons, flag| {
            use crate::OutfitSeason::*;
            match flag.to_ascii_uppercase().as_str() {
                "ALL" => seasons.extend([Winter, Summer, Desert]),
                "WINTER" => {
                    seasons.insert(Winter);
                }
                "SUMMER" => {
                    seasons.insert(Summer);
                }
                "DESERT" => {
                    seasons.insert(Desert);
                }
                "EVENT" | "UNDEFINED" => {}
                _ => bail!("Unknown season flag {flag}"),
            }
            Ok(seasons)
        })?;
    if matches!(kind, CosmeticKind::Attachment | CosmeticKind::StatTracker) {
        let all = seasons.len() == 3;
        seasons.clear();
        if all {
            seasons.insert(OutfitSeason::Common);
        }
    }
    let surfaces = text("compatibleParts")
        .unwrap_or("HULL TURRET GUN")
        .split_whitespace()
        .filter_map(|part| match part.to_ascii_uppercase().as_str() {
            "HULL" => Some(VehicleSurface::Hull),
            "TURRET" => Some(VehicleSurface::Turret),
            "GUN" => Some(VehicleSurface::Gun),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let palettes = section("palettes").map_or(0, |palettes| palettes.iter_child_elements().count());
    let pattern_sizes = text("scales").map_or(3, |scales| scales.split_whitespace().count());
    let max_owned = item
        .get_child_integer("maxNumber")
        .or_else(|| group.get_child_integer("maxNumber"))
        .map(u32::try_from)
        .transpose()?;
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    if let Some(filter) = section("vehicleFilter") {
        for (kind, node) in filter.iter_child_elements() {
            match kind {
                "include" => include.push(VehicleFilter::read(node)?),
                "exclude" => exclude.push(VehicleFilter::read(node)?),
                _ => bail!("Unknown vehicle filter rule {kind}"),
            }
        }
    }
    let (placement, usable) = match kind {
        CosmeticKind::Camouflage => {
            let usable = palettes > 0 && pattern_sizes > 0 && !surfaces.is_empty();
            (
                CosmeticPlacement::Camouflage {
                    surfaces,
                    palettes,
                    pattern_sizes,
                },
                usable,
            )
        }
        CosmeticKind::Style => bail!("Style definitions use the Store style catalog"),
        CosmeticKind::Effect => (CosmeticPlacement::Effect, true),
        CosmeticKind::StatTracker => (
            CosmeticPlacement::StatTracker,
            vehicle_bound && !seasons.is_empty(),
        ),
        CosmeticKind::Attachment => {
            let apply_type = text("applyType").unwrap_or_default();
            let tags = text("tags").unwrap_or_default();
            let has_tag = |tag| tags.split_whitespace().any(|value| value == tag);
            let scale = attachment_scale(text("size")).context("Invalid attachment size")?;
            (
                CosmeticPlacement::Attachment(AttachmentRule {
                    apply_type: apply_type.to_owned(),
                    scale,
                    scalable: has_tag("scalable"),
                    rotatable: has_tag("rotatable"),
                }),
                !apply_type.is_empty() && !seasons.is_empty(),
            )
        }

        CosmeticKind::Paint => (
            CosmeticPlacement::Paint {
                units_by_region: paint_usage(item, group)?,
            },
            true,
        ),
        CosmeticKind::ProjectionDecal => {
            let tags = text("tags").unwrap_or_default();
            let has_tag = |wanted| tags.split_whitespace().any(|tag| tag == wanted);
            let form = tags
                .split_whitespace()
                .find(|tag| tag.starts_with("formfactor_"))
                .map(str::to_owned);
            let horizontal_mirror = if item.get_child("mirror").is_some() {
                item_defs::xml_flag(item, "mirror")
            } else {
                item_defs::xml_flag(group, "mirror")
            };
            (
                CosmeticPlacement::ProjectionDecal {
                    form,
                    horizontal_mirror,
                    vertical_mirror: !has_tag("disableVerticalMirror"),
                    only_vertical_mirror: has_tag("onlyVerticalMirror"),
                },
                true,
            )
        }
        CosmeticKind::Inscription | CosmeticKind::PersonalNumber => {
            use InscriptionSlot::*;
            let digits = (kind == CosmeticKind::PersonalNumber)
                .then(|| {
                    item.get_child_integer("digitsCount")
                        .or_else(|| group.get_child_integer("digitsCount"))
                        .unwrap_or(3)
                })
                .map(usize::try_from)
                .transpose()?;
            (
                CosmeticPlacement::Inscription {
                    slots: BTreeSet::from([
                        HullFirst,
                        HullSecond,
                        TurretFirst,
                        TurretSecond,
                        GunFirst,
                        GunSecond,
                    ]),
                    digits,
                },
                digits.is_none_or(|digits| (1..=8).contains(&digits)),
            )
        }
    };
    let rule = CosmeticRule {
        price: price.filter(|_| usable && !seasons.is_empty()),
        seasons,
        placement,
        max_owned,
    };
    Ok((
        CosmeticDefinition {
            rule,
            available_for_custom_outfits: !restricted
                && usable
                && (!vehicle_bound || kind == CosmeticKind::StatTracker),
            include,
            exclude,
        },
        display_price,
    ))
}

pub(super) fn attachment_scale(size: Option<&str>) -> Option<u8> {
    match size.unwrap_or_default() {
        "" => Some(0),
        "small" => Some(1),
        "medium" => Some(2),
        "large" => Some(3),
        _ => None,
    }
}

pub(super) fn paint_region(name: &str) -> Option<PaintRegion> {
    match name {
        "CHASSIS" => Some(PaintRegion::Chassis),
        "HULL" => Some(PaintRegion::Hull),
        "TURRET" => Some(PaintRegion::Turret),
        "GUN" => Some(PaintRegion::Gun),
        "GUN_2" => Some(PaintRegion::Mantlet),
        _ => None,
    }
}

fn paint_usage(item: &Element, group: &Element) -> Result<BTreeMap<PaintRegion, u32>> {
    use PaintRegion::*;
    let regions = [Chassis, Hull, Turret, Gun, Mantlet];
    let mut costs = BTreeMap::from(regions.map(|region| (region, 1)));
    for section in [group, item] {
        for (_, usage) in section
            .get_child_element("usages")
            .into_iter()
            .flat_map(Element::iter_child_elements)
        {
            let units = u32::try_from(usage.get_child_integer("cost").unwrap_or(1))?;
            ensure!(units <= 100, "Paint usage exceeds 100 units");
            let components = usage.get_child_string("componentType").unwrap_or_default();
            for area in components.split_whitespace() {
                if area.eq_ignore_ascii_case("ALL") {
                    costs.extend(regions.map(|region| (region, units)));
                } else if let Some(region) = paint_region(&area.to_ascii_uppercase()) {
                    costs.insert(region, units);
                }
            }
        }
    }
    Ok(costs)
}

fn cosmetic_descriptor(subtype: u8, id: u16) -> IntCompactDescr {
    IntCompactDescr {
        id,
        nation: subtype,
        item_type: item_type::CUSTOMIZATION,
    }
}

pub(super) fn cosmetic_subtype(kind: CosmeticKind) -> u8 {
    match kind {
        CosmeticKind::Camouflage => CAMOUFLAGE_TYPE,
        CosmeticKind::Style => STYLE_TYPE,
        CosmeticKind::Paint => 1,
        CosmeticKind::Inscription => 3,
        CosmeticKind::PersonalNumber => 9,
        CosmeticKind::Effect => 5,
        CosmeticKind::ProjectionDecal => 7,
        CosmeticKind::Attachment => ATTACHMENT_TYPE,
        CosmeticKind::StatTracker => STAT_TRACKER_TYPE,
    }
}

pub fn cosmetic_item(descriptor: i32) -> Option<CosmeticItem> {
    let decoded = IntCompactDescr::from_int(descriptor.into());
    let kind = match decoded.nation {
        CAMOUFLAGE_TYPE => CosmeticKind::Camouflage,
        1 => CosmeticKind::Paint,
        3 => CosmeticKind::Inscription,
        9 => CosmeticKind::PersonalNumber,
        5 => CosmeticKind::Effect,
        7 => CosmeticKind::ProjectionDecal,
        ATTACHMENT_TYPE => CosmeticKind::Attachment,
        STAT_TRACKER_TYPE => CosmeticKind::StatTracker,
        _ => return None,
    };
    (cosmetic_descriptor(cosmetic_subtype(kind), decoded.id).to_int() == i64::from(descriptor))
        .then_some((kind, decoded.id))
}

impl GarageCatalog {
    pub fn default_vehicle_emblem(
        &self,
        snapshot: &AccountSnapshot,
        inventory_id: i64,
    ) -> Option<u16> {
        self.owned_vehicle_template(snapshot, inventory_id)
            .ok()?
            .default_emblem
    }

    pub(crate) fn change_cosmetics(
        &self,
        snapshot: &mut AccountSnapshot,
        inventory_id: i64,
        change: CosmeticChange,
    ) -> Result<bool, ProgressionError> {
        if inventory_id == 0 && change.is_purchase() {
            let rules = self
                .cosmetics
                .definitions
                .iter()
                .map(|(&id, def)| (id, def.rule.clone()))
                .collect();
            return change_cosmetics(
                snapshot,
                inventory_id,
                None,
                change,
                &rules,
                &self.cosmetics.prohibited_numbers,
                &VehicleCosmeticSlots::default(),
            );
        }
        let (vehicle_type, exterior, rules) =
            self.vehicle_cosmetic_rules(snapshot, inventory_id, None)?;
        change_cosmetics(
            snapshot,
            inventory_id,
            Some(vehicle_type),
            change,
            &rules,
            &self.cosmetics.prohibited_numbers,
            &exterior,
        )
    }

    pub(super) fn vehicle_cosmetic_rules(
        &self,
        snapshot: &AccountSnapshot,
        inventory_id: i64,
        kind: Option<CosmeticKind>,
    ) -> Result<
        (
            i32,
            VehicleCosmeticSlots,
            BTreeMap<CosmeticItem, CosmeticRule>,
        ),
        ProgressionError,
    > {
        let vehicle = self.owned_vehicle_template(snapshot, inventory_id)?;
        let vehicle_type = vehicle.modules.rules.vehicle;
        let modules = vehicle.modules.rules.loadout(snapshot, inventory_id);
        let exterior = vehicle
            .modules
            .exterior_slots(&modules)
            .ok_or(ProgressionError::InvalidCosmetic)?;
        let offer = self
            .offers
            .get(&vehicle_type)
            .ok_or(ProgressionError::VehicleNotFound)?;
        let rules = self.cosmetics.rules_for(
            &offer.key,
            &vehicle.customization_nation,
            offer,
            &exterior,
            kind,
        );
        Ok((vehicle_type, exterior, rules))
    }
}

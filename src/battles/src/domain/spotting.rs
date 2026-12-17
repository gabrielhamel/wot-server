use super::parameters::{BattleParameters, SpottingSystem};
use glam::Vec3;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use wot_shared_kernel::{SpottingModifiers, VehicleSpotting};

#[derive(Clone, Copy)]
pub(crate) struct SightGeometry {
    pub checkpoints: [Vec3; 6],
    pub ports: [Vec3; 2],
}

impl SightGeometry {
    fn target_points(self) -> impl Iterator<Item = Vec3> {
        let mantlet = self.ports[1];
        self.checkpoints
            .into_iter()
            .chain((mantlet != self.checkpoints[1]).then_some(mantlet))
    }
}

pub(crate) fn local_checkpoints(profile: &VehicleSpotting) -> [Vec3; 6] {
    let [min, max] = profile.hull_bounds;
    let mount = profile.turret_offset + profile.gun_mount;
    let top = max.y.max(profile.turret_offset.y + profile.turret_top);
    let middle = min.midpoint(max);
    [
        Vec3::Y * (profile.hull_offset.y + top),
        profile.hull_offset + mount,
        profile.hull_offset + Vec3::new(0.0, middle.y, max.z),
        profile.hull_offset + Vec3::new(0.0, middle.y, min.z),
        profile.hull_offset + Vec3::new(max.x, mount.y, middle.z),
        profile.hull_offset + Vec3::new(min.x, mount.y, middle.z),
    ]
}

pub(crate) struct Combatant {
    pub entity: u32,
    pub team: u8,
    pub position: Vec3,
    pub geometry: Option<SightGeometry>,
    pub view_range: f32,
    pub radio_range: f32,
    pub concealment: f32,
    pub modifiers: SpottingModifiers,
    pub gun_direction: Option<Vec3>,
    pub moving: bool,
    pub sixth_sense_available: bool,
    pub fresh_shot: bool,
    pub foliage_after_shot: Option<f32>,
}

type RadioLinks = HashMap<u32, Arc<HashSet<u32>>>;

#[derive(Default)]
pub(crate) struct Spotting {
    checks: HashMap<(u32, u32), Check>,
    contacts: HashMap<u32, Contact>,
    radio_links: RadioLinks,
}

#[derive(Default)]
struct Check {
    last_tick: Option<u32>,
    detected: bool,
}

#[derive(Default)]
struct Contact {
    reports: HashMap<u32, Report>,
    previously_spotted: bool,
    visible_since: Option<u32>,
    alerted: bool,
}

impl Contact {
    fn observe(
        &mut self,
        observer: &Combatant,
        target: &Combatant,
        recipients: &Arc<HashSet<u32>>,
        parameters: &BattleParameters,
    ) -> bool {
        let enemy = observer.team != target.team;
        let retention_ticks = if enemy {
            let mut seconds =
                observer.modifiers.enemy_spotted_seconds + target.modifiers.own_spotted_seconds;
            if let Some(direction) = observer.gun_direction
                && let Some(to_target) = (target.position - observer.position).try_normalize()
                && direction.dot(to_target)
                    >= parameters
                        .spotting_designated_target_angle_degrees
                        .to_radians()
                        .cos()
            {
                seconds += observer.modifiers.designated_target_seconds;
            }
            adjusted_ticks(parameters.spotting_retention_ticks, seconds)
        } else {
            parameters.spotting_retention_ticks
        };
        let previous = self.reports.insert(
            observer.entity,
            Report {
                recipients: Arc::clone(recipients),
                retention_ticks,
                lost_at: None,
                enemy,
            },
        );
        enemy && previous.is_none()
    }

    fn advance_alert(
        &mut self,
        target: &Combatant,
        base_delay: u32,
        tick: u32,
        changes: &mut SpottingChanges,
    ) {
        if !self.reports.values().any(|report| report.enemy) {
            if self.visible_since.take().is_some() {
                changes.went_dark.push(target.entity);
            }
            self.alerted = false;
        } else {
            if self.visible_since.is_none() {
                changes.newly_spotted.push(target.entity);
            }
            let since = *self.visible_since.get_or_insert(tick);
            if !self.alerted
                && tick.saturating_sub(since)
                    >= adjusted_ticks(base_delay, target.modifiers.sixth_sense_seconds)
            {
                self.alerted = true;
                if target.sixth_sense_available {
                    changes.alerts.push(target.entity);
                } else {
                    changes.suppressed_alerts.push(target.entity);
                }
            }
        }
    }
}

struct Report {
    recipients: Arc<HashSet<u32>>,
    retention_ticks: u32,
    lost_at: Option<u32>,
    enemy: bool,
}

impl Report {
    fn expired(&self, tick: u32) -> bool {
        self.lost_at
            .is_some_and(|lost| tick.saturating_sub(lost) >= self.retention_ticks)
    }
}

#[derive(Default)]
pub(crate) struct SpottingChanges {
    pub alerts: Vec<u32>,
    pub suppressed_alerts: Vec<u32>,
    pub first_detections: Vec<(u32, u32)>,
    pub detections: Vec<(u32, u32)>,
    pub newly_spotted: Vec<u32>,
    pub went_dark: Vec<u32>,
    pub checked_pairs: usize,
    pub vision_rays: usize,
    pub radio_links: usize,
}

impl Spotting {
    pub fn update(
        &mut self,
        parameters: &BattleParameters,
        tick: u32,
        vehicles: &[Combatant],
        mut sight: impl FnMut(&Combatant, &Combatant, Vec3, Vec3) -> Option<f32>,
    ) -> SpottingChanges {
        let mut changes = SpottingChanges::default();
        if parameters.spotting_system == SpottingSystem::EveryoneVisible {
            return changes;
        }
        let (links, count) = radio_links(vehicles);
        self.radio_links = links;
        changes.radio_links = count;
        self.checks.retain(|(observer, target), _| {
            self.radio_links.contains_key(observer) && self.radio_links.contains_key(target)
        });
        self.contacts
            .retain(|target, _| self.radio_links.contains_key(target));
        let port = usize::from(!(tick / parameters.spotting_port_ticks).is_multiple_of(2));
        for target in vehicles {
            let contact = self.contacts.entry(target.entity).or_default();
            contact.reports.retain(|_, report| !report.expired(tick));
            for observer in vehicles
                .iter()
                .filter(|observer| observer.entity != target.entity)
            {
                let distance = observer.position.distance_squared(target.position);
                let pair = (observer.entity, target.entity);
                if distance > parameters.spotting_max_metres.powi(2) {
                    self.checks.remove(&pair);
                    continue;
                }
                let check = self.checks.entry(pair).or_default();
                let interval = check_interval(parameters, distance);
                if target.fresh_shot
                    || check
                        .last_tick
                        .is_none_or(|last| tick.saturating_sub(last) >= interval)
                {
                    check.last_tick = Some(tick);
                    changes.checked_pairs += 1;
                    check.detected = detects_vehicle(
                        observer,
                        target,
                        parameters,
                        distance,
                        port,
                        &mut changes.vision_rays,
                        &mut sight,
                    );
                }
                if check.detected
                    && check.last_tick == Some(tick)
                    && let Some(recipients) = self.radio_links.get(&observer.entity)
                    && contact.observe(observer, target, recipients, parameters)
                {
                    changes.detections.push(pair);
                }
            }
            if !contact.previously_spotted
                && let Some(source) = contact
                    .reports
                    .iter()
                    .filter_map(|(&source, report)| report.enemy.then_some(source))
                    .min()
            {
                changes.first_detections.push((source, target.entity));
                contact.previously_spotted = true;
            }
            contact.reports.retain(|source, report| {
                if self
                    .checks
                    .get(&(*source, target.entity))
                    .is_none_or(|check| !check.detected)
                {
                    report.lost_at.get_or_insert(tick);
                }
                if let Some(recipients) = self.radio_links.get(source) {
                    report.recipients.clone_from(recipients);
                }
                !report.expired(tick)
            });
            contact.advance_alert(
                target,
                parameters.spotting_sixth_sense_ticks,
                tick,
                &mut changes,
            );
        }
        changes
    }

    pub fn linked(&self, a: u32, b: u32) -> bool {
        self.radio_links
            .get(&a)
            .is_some_and(|peers| peers.contains(&b))
    }

    fn reports(&self, viewer: u32, target: u32) -> impl Iterator<Item = (u32, &Report)> + '_ {
        self.contacts
            .get(&target)
            .into_iter()
            .flat_map(move |contact| {
                contact.reports.iter().filter_map(move |(&source, report)| {
                    (self.radio_links.contains_key(&viewer) && report.recipients.contains(&viewer))
                        .then_some((source, report))
                })
            })
    }

    pub fn enemy_reporters(&self, viewer: u32, target: u32) -> impl Iterator<Item = u32> + '_ {
        self.reports(viewer, target)
            .filter_map(|(source, report)| report.enemy.then_some(source))
    }

    pub fn knows_vehicle(&self, viewer: u32, target: u32) -> bool {
        self.reports(viewer, target).next().is_some()
            || self
                .contacts
                .get(&target)
                .and_then(|contact| contact.reports.get(&viewer))
                .is_some_and(|report| report.enemy)
    }
}

fn adjusted_ticks(base_ticks: u32, adjustment_seconds: f32) -> u32 {
    (f64::from(base_ticks) + f64::from(adjustment_seconds) * 10.0).ceil() as u32
}

fn detects_vehicle(
    observer: &Combatant,
    target: &Combatant,
    parameters: &BattleParameters,
    distance_squared: f32,
    port: usize,
    vision_rays: &mut usize,
    sight: &mut impl FnMut(&Combatant, &Combatant, Vec3, Vec3) -> Option<f32>,
) -> bool {
    let proximity = parameters.spotting_proximity_metres;
    if distance_squared <= proximity.powi(2) {
        return true;
    }
    let Some((source, geometry)) = observer.geometry.zip(target.geometry) else {
        return false;
    };
    let enemy = observer.team != target.team;
    let vehicle_concealment = if enemy && target.moving {
        target.concealment * observer.modifiers.moving_target_factor
    } else {
        target.concealment
    };
    let view = observer.view_range.max(proximity);
    let in_range = |concealment: f32| {
        let visible_fraction = 1.0 - concealment.clamp(0.0, 1.0);
        let range = proximity + (view - proximity) * visible_fraction;
        distance_squared <= range.min(parameters.spotting_max_metres).powi(2)
    };
    if !in_range(vehicle_concealment) {
        return false;
    }
    let foliage_factor = if enemy {
        observer.modifiers.foliage_factor
    } else {
        1.0
    };
    geometry.target_points().any(|checkpoint| {
        *vision_rays += 1;
        sight(observer, target, source.ports[port], checkpoint)
            .is_some_and(|foliage| in_range(vehicle_concealment + foliage * foliage_factor))
    })
}

fn check_interval(parameters: &BattleParameters, distance_squared: f32) -> u32 {
    if distance_squared <= parameters.spotting_proximity_metres.powi(2) {
        parameters.spotting_proximity_ticks
    } else if distance_squared <= parameters.spotting_near_metres.powi(2) {
        parameters.spotting_near_ticks
    } else if distance_squared <= parameters.spotting_middle_metres.powi(2) {
        parameters.spotting_middle_ticks
    } else {
        parameters.spotting_far_ticks
    }
}

fn radio_links(vehicles: &[Combatant]) -> (RadioLinks, usize) {
    let mut links = HashMap::with_capacity(vehicles.len());
    let mut count = 0;
    for vehicle in vehicles {
        let peers: HashSet<_> = vehicles
            .iter()
            .filter(|ally| {
                ally.entity == vehicle.entity
                    || (ally.team == vehicle.team
                        && ally.radio_range > 0.0
                        && vehicle.radio_range > 0.0
                        && vehicle.position.distance_squared(ally.position)
                            <= (vehicle.radio_range + ally.radio_range).powi(2))
            })
            .map(|ally| ally.entity)
            .collect();
        count += peers.len().saturating_sub(1);
        links.insert(vehicle.entity, Arc::new(peers));
    }
    (links, count / 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    fn vehicle(entity: u32, team: u8, position: Vec3) -> Combatant {
        Combatant {
            entity,
            team,
            position,
            geometry: Some(SightGeometry {
                checkpoints: [position + Vec3::Y; 6],
                ports: [position + Vec3::Y, position + Vec3::Y * 2.0],
            }),
            view_range: 400.0,
            radio_range: 80.0,
            concealment: 0.1,
            modifiers: SpottingModifiers::default(),
            gun_direction: None,
            moving: false,
            sixth_sense_available: true,
            fresh_shot: false,
            foliage_after_shot: None,
        }
    }

    fn observe_at(
        parameters: &BattleParameters,
        tick: u32,
        vehicles: &[Combatant],
        sight: impl FnMut(&Combatant, &Combatant, Vec3, Vec3) -> Option<f32>,
    ) -> impl FnOnce(&mut Spotting) -> SpottingChanges {
        move |state| state.update(parameters, tick, vehicles, sight)
    }

    fn visible_to(viewer: u32, target: u32) -> impl FnOnce(&Spotting) -> bool {
        move |state| state.knows_vehicle(viewer, target)
    }

    #[test]
    fn proximity_is_three_dimensional_and_bypasses_geometry() {
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        let parameters = BattleParameters::default();
        let observer = vehicle(1, 1, Vec3::ZERO);
        let mut targets = [observer, vehicle(2, 2, Vec3::new(0.0, 30.0, 45.0))];
        let results = spotter.attempts_to(observe_at(&parameters, 0, &targets, |_, _, _, _| None));
        assert_eq!(results.vision_rays, 14);
        assert!(!spotter.asks(visible_to(1, 2)));
        targets[1].position.y = 0.0;
        let results = spotter.attempts_to(observe_at(&parameters, 1, &targets, |_, _, _, _| {
            panic!("proximity uses no ray")
        }));
        assert_eq!(results.vision_rays, 0);
        assert!(spotter.asks(visible_to(1, 2)));
    }

    #[test]
    fn a_stationary_vehicle_can_be_revealed_by_firing_and_then_go_dark() {
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        let parameters = BattleParameters::default();
        let mut vehicles = [vehicle(1, 1, Vec3::ZERO), vehicle(2, 2, Vec3::X * 305.0)];
        vehicles[0].view_range = 360.0;
        let still = 0.388 * 0.5;
        vehicles[1].concealment = still;
        let uncovered = |_: &Combatant, _: &Combatant, _, _| Some(0.0);
        spotter.attempts_to(observe_at(&parameters, 0, &vehicles, uncovered));
        assert!(!spotter.asks(visible_to(1, 2)));

        vehicles[1].concealment = still * 0.25;
        vehicles[1].fresh_shot = true;
        spotter.attempts_to(observe_at(&parameters, 1, &vehicles, uncovered));
        assert!(spotter.asks(visible_to(1, 2)));

        vehicles[1].fresh_shot = false;
        vehicles[1].concealment = still;
        spotter.attempts_to(observe_at(&parameters, 70, &vehicles, uncovered));
        spotter.attempts_to(observe_at(&parameters, 169, &vehicles, uncovered));
        assert!(spotter.asks(visible_to(1, 2)));
        assert_eq!(
            spotter
                .attempts_to(observe_at(&parameters, 170, &vehicles, uncovered))
                .went_dark,
            [2]
        );
        assert!(!spotter.asks(visible_to(1, 2)));
    }

    #[test]
    fn radio_reports_require_a_direct_link_to_the_spotter() {
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        let parameters = BattleParameters::default();
        let mut vehicles = [
            vehicle(1, 1, Vec3::ZERO),
            vehicle(2, 1, Vec3::X * 150.0),
            vehicle(3, 1, Vec3::X * 300.0),
            vehicle(4, 2, Vec3::X * 400.0),
        ];
        let visible = |observer: &Combatant, target: &Combatant, _: Vec3, _: Vec3| {
            (observer.entity == 3 && target.entity == 4).then_some(0.0)
        };
        let acquired = spotter.attempts_to(observe_at(&parameters, 0, &vehicles, visible));
        assert_eq!(acquired.radio_links, 2);
        assert_eq!(acquired.first_detections, [(3, 4)]);
        assert_eq!(acquired.detections, [(3, 4)]);
        assert!(!spotter.asks(visible_to(1, 4)));
        assert!(spotter.asks(visible_to(2, 4)));
        assert!(spotter.asks(visible_to(3, 4)));
        vehicles[1].radio_range = 0.0;
        spotter.attempts_to(observe_at(&parameters, 1, &vehicles, visible));
        assert!(!spotter.asks(visible_to(2, 4)));
        assert!(spotter.asks(visible_to(3, 4)));
        vehicles[1].radio_range = 80.0;
        vehicles[0].position.x = 140.0;
        spotter.attempts_to(observe_at(&parameters, 2, &vehicles, visible));
        assert!(spotter.asks(visible_to(1, 4)));
        vehicles[0].position.x = 139.0;
        spotter.attempts_to(observe_at(&parameters, 3, &vehicles, visible));
        assert!(!spotter.asks(visible_to(1, 4)));
    }

    #[test]
    fn reports_expire_per_spotter_and_survive_the_spotters_destruction() {
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        let parameters = BattleParameters {
            spotting_near_ticks: 1,
            spotting_middle_ticks: 1,
            spotting_far_ticks: 1,
            ..BattleParameters::default()
        };
        let mut vehicles = vec![
            vehicle(1, 1, Vec3::ZERO),
            vehicle(2, 1, Vec3::X * 150.0),
            vehicle(3, 1, Vec3::X * 300.0),
            vehicle(4, 2, Vec3::X * 180.0 + Vec3::Z * 100.0),
            vehicle(5, 1, Vec3::X * 450.0),
        ];
        vehicles[0].modifiers.enemy_spotted_seconds = 1.5;
        vehicles[3].modifiers.own_spotted_seconds = -0.5;
        let observe = |observers: &'static [u32]| {
            move |observer: &Combatant, target: &Combatant, _: Vec3, _: Vec3| {
                (observers.contains(&observer.entity) && target.entity == 4).then_some(0.0)
            }
        };
        let acquired = spotter.attempts_to(observe_at(&parameters, 0, &vehicles, observe(&[1, 3])));
        assert_eq!(acquired.first_detections, [(1, 4)]);
        assert_eq!(
            spotter
                .asks(|state| state.enemy_reporters(2, 4))
                .collect::<HashSet<_>>(),
            HashSet::from([1, 3])
        );
        spotter.attempts_to(observe_at(&parameters, 1, &vehicles, observe(&[1])));
        vehicles.remove(0);
        spotter.attempts_to(observe_at(&parameters, 10, &vehicles, observe(&[])));
        assert!(spotter.asks(visible_to(1, 4)));
        assert!(!spotter.asks(|state| state.linked(1, 2)));
        assert!(spotter.asks(visible_to(2, 4)));
        assert!(spotter.asks(visible_to(5, 4)));
        vehicles.last_mut().unwrap().position = Vec3::ZERO;
        spotter.attempts_to(observe_at(&parameters, 11, &vehicles, observe(&[])));
        assert!(!spotter.asks(visible_to(5, 4)));
        spotter.attempts_to(observe_at(&parameters, 96, &vehicles, observe(&[])));
        assert_eq!(
            spotter
                .asks(|state| state.enemy_reporters(2, 4))
                .collect::<Vec<_>>(),
            [1]
        );
        let expired = spotter.attempts_to(observe_at(&parameters, 120, &vehicles, observe(&[])));
        assert_eq!(expired.went_dark, [4]);
        assert!(!spotter.asks(visible_to(1, 4)));
        assert!(!spotter.asks(visible_to(2, 4)));
        let reacquired =
            spotter.attempts_to(observe_at(&parameters, 121, &vehicles, observe(&[3])));
        assert!(reacquired.first_detections.is_empty());
        assert_eq!(reacquired.detections, [(3, 4)]);
    }

    #[test]
    fn designated_target_uses_gun_direction_at_the_last_successful_check() {
        let parameters = BattleParameters {
            spotting_near_ticks: 2,
            spotting_retention_ticks: 10,
            ..BattleParameters::default()
        };
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        let mut vehicles = [
            vehicle(1, 1, Vec3::ZERO),
            vehicle(2, 2, Vec3::Z * 100.0),
            vehicle(3, 2, Vec3::X * 100.0),
        ];
        vehicles[0].modifiers.designated_target_seconds = 2.0;
        vehicles[0].gun_direction = Some(Vec3::Z);
        let clear = |_: &Combatant, _: &Combatant, _, _| Some(0.0);
        let blocked = |_: &Combatant, _: &Combatant, _, _| None;
        spotter.attempts_to(observe_at(&parameters, 0, &vehicles, clear));
        vehicles[0].gun_direction = Some(Vec3::X);
        spotter.attempts_to(observe_at(&parameters, 1, &vehicles, clear));
        spotter.attempts_to(observe_at(&parameters, 2, &vehicles, blocked));
        spotter.attempts_to(observe_at(&parameters, 12, &vehicles, blocked));
        assert!(spotter.asks(visible_to(1, 2)));
        assert!(!spotter.asks(visible_to(1, 3)));
        spotter.attempts_to(observe_at(&parameters, 32, &vehicles, blocked));
        assert!(!spotter.asks(visible_to(1, 2)));
    }

    #[test]
    fn visual_contact_with_a_friendly_vehicle_never_triggers_enemy_feedback() {
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        let mut vehicles = [
            vehicle(1, 1, Vec3::ZERO),
            vehicle(2, 1, Vec3::X * 150.0),
            vehicle(3, 1, Vec3::X * 200.0),
        ];
        vehicles[2].radio_range = 0.0;
        let changes = spotter.attempts_to(observe_at(
            &BattleParameters::default(),
            0,
            &vehicles,
            |_, _, _, _| None,
        ));
        assert!(!spotter.asks(|state| state.linked(1, 3)));
        assert!(spotter.asks(visible_to(1, 3)));
        assert!(changes.detections.is_empty());
        assert!(changes.newly_spotted.is_empty());
    }

    #[test]
    fn sixth_sense_uses_the_targets_delay_and_commander_at_the_due_tick() {
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        let parameters = BattleParameters {
            spotting_retention_ticks: 0,
            ..BattleParameters::default()
        };
        let mut vehicles = [vehicle(1, 1, Vec3::ZERO), vehicle(2, 2, Vec3::Z * 20.0)];
        vehicles[1].modifiers.sixth_sense_seconds = -0.75;
        let sight = |_: &Combatant, _: &Combatant, _, _| None;
        spotter.attempts_to(observe_at(&parameters, 0, &vehicles, sight));
        assert!(
            spotter
                .attempts_to(observe_at(&parameters, 22, &vehicles, sight))
                .alerts
                .is_empty()
        );
        assert_eq!(
            spotter
                .attempts_to(observe_at(&parameters, 23, &vehicles, sight))
                .alerts,
            [2]
        );
        vehicles[0].sixth_sense_available = false;
        assert!(
            spotter
                .attempts_to(observe_at(&parameters, 30, &vehicles, sight))
                .alerts
                .is_empty()
        );
        vehicles[0].sixth_sense_available = true;
        assert!(
            spotter
                .attempts_to(observe_at(&parameters, 31, &vehicles, sight))
                .alerts
                .is_empty()
        );
        vehicles[1].position.z = 1000.0;
        spotter.attempts_to(observe_at(&parameters, 32, &vehicles, sight));
        vehicles[1].position.z = 20.0;
        spotter.attempts_to(observe_at(&parameters, 33, &vehicles, sight));
        assert_eq!(
            spotter
                .attempts_to(observe_at(&parameters, 63, &vehicles, sight))
                .alerts,
            [1, 2]
        );
    }

    #[test]
    fn excess_view_range_offsets_camouflage_within_the_direct_spotting_cap() {
        let parameters = BattleParameters::default();
        for (view, distance, expected) in [
            (445.0, 390.0, false),
            (500.0, 390.0, true),
            (600.0, 445.0, true),
            (600.0, 445.1, false),
        ] {
            let mut observer = vehicle(1, 1, Vec3::ZERO);
            observer.view_range = view;
            let mut target = vehicle(2, 2, Vec3::X * distance);
            target.concealment = 0.2;
            let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
            spotter.attempts_to(observe_at(
                &parameters,
                0,
                &[observer, target],
                |_, _, _, _| Some(0.0),
            ));
            assert_eq!(
                spotter.asks(visible_to(1, 2)),
                expected,
                "{view} m view at {distance} m"
            );
        }
    }

    #[test]
    fn vision_system_reduces_moving_vehicle_and_foliage_contributions_independently() {
        let parameters = BattleParameters::default();
        for (moving, foliage, distance, expected) in [
            (false, 0.0, 340.0, false),
            (true, 0.0, 338.0, false),
            (true, 0.0, 337.0, true),
            (false, 0.8, 92.0, true),
            (false, 0.8, 93.0, false),
            (true, 0.8, 99.0, true),
            (true, 0.8, 100.0, false),
        ] {
            let mut observer = vehicle(1, 1, Vec3::ZERO);
            observer.modifiers.moving_target_factor = 0.9;
            observer.modifiers.foliage_factor = 0.85;
            let mut target = vehicle(2, 2, Vec3::X * distance);
            target.concealment = 0.2;
            target.moving = moving;
            let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
            spotter.attempts_to(observe_at(
                &parameters,
                0,
                &[observer, target],
                |_, _, _, _| Some(foliage),
            ));
            assert_eq!(
                spotter.asks(visible_to(1, 2)),
                expected,
                "moving {moving}, foliage {foliage}, distance {distance}"
            );
        }
    }

    #[test]
    fn a_rotated_mantlet_can_be_the_only_exposed_target_point() {
        let parameters = BattleParameters::default();
        let observer = vehicle(1, 1, Vec3::ZERO);
        let mut target = vehicle(2, 2, Vec3::X * 100.0);
        let mantlet = target.position + Vec3::Z * 2.0;
        target.geometry.as_mut().unwrap().ports[1] = mantlet;
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        spotter.attempts_to(observe_at(
            &parameters,
            0,
            &[observer, target],
            |_, _, _, end| (end == mantlet).then_some(0.0),
        ));
        assert!(spotter.asks(visible_to(1, 2)));
        assert!(!spotter.asks(visible_to(2, 1)));
    }

    #[test]
    fn an_exposed_checkpoint_can_win_and_the_port_follows_the_clock() {
        let mut spotter = Actor::named("Spotter").who_can(Spotting::default());
        let parameters = BattleParameters::default();
        let mut target = vehicle(2, 2, Vec3::X * 300.0);
        target.geometry.as_mut().unwrap().checkpoints[5].z = 5.0;
        let vehicles = [vehicle(1, 1, Vec3::ZERO), target];
        spotter.attempts_to(observe_at(&parameters, 0, &vehicles, |_, _, _, end| {
            Some(if end.z == 5.0 { 0.0 } else { 0.8 })
        }));
        assert!(spotter.asks(visible_to(1, 2)));
        let changes = spotter.attempts_to(observe_at(&parameters, 6, &vehicles, |_, _, _, _| {
            panic!("pair is not due")
        }));
        assert_eq!(changes.checked_pairs, 0);
        spotter.attempts_to(observe_at(
            &parameters,
            20,
            &vehicles,
            |observer, _, start, _| {
                assert_eq!(start, observer.position + Vec3::Y * 2.0);
                None
            },
        ));
        assert!(spotter.asks(visible_to(1, 2)));
    }
}

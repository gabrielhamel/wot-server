use super::*;
use wot_screenplay::Actor;

pub(super) struct Arena<'a, D = ImpactDelivery> {
    pub battle: &'a mut Battle,
    pub delivery: &'a mut D,
    pub wire: &'a ArenaWire,
    pub id: u32,
}

pub(super) fn referee<'a, D: ArenaDelivery>(
    id: u32,
    wire: &'a ArenaWire,
    battle: &'a mut Battle,
    delivery: &'a mut D,
) -> Actor<Arena<'a, D>> {
    Actor::named("Battle referee").who_can(Arena {
        battle,
        delivery,
        wire,
        id,
    })
}

pub(super) fn fire_as<D: ArenaDelivery>(
    peer: ParticipantId,
    at: Instant,
) -> impl FnOnce(&mut Arena<'_, D>) -> Result<&'static str> {
    move |arena| {
        arena
            .battle
            .fire(arena.delivery, arena.wire, arena.id, peer, at)
    }
}

pub(super) fn advance_shells_to<D: ArenaDelivery>(at: Instant) -> impl FnOnce(&mut Arena<'_, D>) {
    move |arena| {
        arena
            .battle
            .advance_projectiles(arena.delivery, arena.wire, arena.id, at)
    }
}

pub(super) fn resolve_damage_at(at: Instant) -> impl FnOnce(&mut Arena) {
    move |arena| {
        arena
            .battle
            .advance_damage(arena.delivery, arena.wire, arena.id, at)
    }
}

pub(super) fn update_visibility_at<D: ArenaDelivery>(
    at: Instant,
) -> impl FnOnce(&mut Arena<'_, D>) {
    move |arena| {
        arena
            .battle
            .advance_spotting(arena.delivery, arena.wire, arena.id, at, &[])
    }
}

pub(super) fn update_hazards_at(at: Instant) -> impl FnOnce(&mut Arena) {
    move |arena| {
        arena
            .battle
            .advance_vehicle_hazards(arena.delivery, arena.wire, arena.id, at, &[])
    }
}

pub(super) fn health_of(peer: ParticipantId) -> impl FnOnce(&Arena) -> i16 {
    move |arena| arena.battle.players[&peer].tank.health
}

pub(super) fn sees<D: ArenaDelivery>(
    peer: ParticipantId,
    vehicle: u32,
) -> impl FnOnce(&Arena<'_, D>) -> bool {
    move |arena| {
        arena.battle.players[&peer]
            .visible_vehicles
            .contains(&vehicle)
    }
}

pub(super) fn feedback<'a>(arena: &'a Arena) -> &'a ImpactDelivery {
    arena.delivery
}

pub(super) fn battle_start(arena: &Arena) -> Instant {
    arena.battle.started_at
}

pub(super) fn regenerate_at(at: Instant) -> impl FnOnce(&mut Arena) {
    move |arena| {
        arena
            .battle
            .advance_regeneration(arena.delivery, arena.wire, at)
    }
}

pub(super) fn activate(
    peer: ParticipantId,
    item: u16,
    at: Instant,
) -> impl FnOnce(&mut Arena) -> &'static str {
    move |arena| {
        arena
            .battle
            .activate_consumable(arena.delivery, arena.wire, peer, item, at, false)
    }
}

pub(super) fn host(teams: &[u8]) -> Actor<&[u8]> {
    Actor::named("Training room host").who_can(teams)
}

use wot_battles::contract::PlayerScore;
use wot_platform::client_formats::pickle::Value;

pub(super) fn interactions(player: &PlayerScore) -> Value {
    let short = |value| u16::try_from(value).unwrap_or(u16::MAX).to_le_bytes();
    let mut bytes = Vec::new();
    for vehicle in player.details.keys() {
        bytes.extend(vehicle.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
    }
    for hit in player.details.values() {
        bytes.push(u8::from(hit.spotted));
        bytes.push(hit.death_reason.map_or(u8::MAX, |reason| reason.min(10)));
        // In recorded per-target rows both enemy-only hit counters stay zero.
        bytes.extend(short(hit.direct_hits));
        bytes.extend(0u16.to_le_bytes());
        bytes.extend(short(hit.explosion_hits));
        bytes.extend(short(hit.piercings));
        bytes.extend(0u16.to_le_bytes());
        bytes.extend(hit.damage_dealt.to_le_bytes());
        bytes.extend(short(hit.damage_assisted_track));
        bytes.extend(short(hit.damage_assisted_radio));
        bytes.extend(short(hit.damage_assisted_stun));
        bytes.extend(0u16.to_le_bytes()); // Smoke
        bytes.extend(0u16.to_le_bytes()); // Inspire
        bytes.extend(hit.crits.to_le_bytes());
        bytes.extend(short(hit.fire));
        bytes.extend(short(hit.stun_num));
        bytes.extend(hit.stun_duration.clamp(0.0, 65535.0).to_le_bytes());
        bytes.extend(hit.damage_blocked_by_armor.to_le_bytes());
        bytes.extend(short(hit.damage_received));
        bytes.extend(short(hit.ricochets_received));
        bytes.extend(short(hit.no_damage_direct_hits_received));
        bytes.push(u8::try_from(hit.target_kills).unwrap_or(u8::MAX));
        bytes.extend(short(hit.direct_hits_received));
        bytes.extend(hit.damage_ramming.to_le_bytes());
    }
    Value::Bytes(bytes)
}

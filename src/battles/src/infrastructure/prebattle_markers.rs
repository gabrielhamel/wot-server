use super::{
    ArenaDelivery, AvatarUpdate, Battle, ParticipantId, RoundPhase, avatar::MessengerArgs,
};
use anyhow::{Context, Result};
use wot_platform::mercury::app::entity::Bytes;
use wot_resources::{ResourceBundle, maps::PrebattleMarker};

pub(super) struct TeamMarker {
    pub(super) id: i32,
    pub(super) team: u8,
    pub(super) marker: PrebattleMarker,
}

impl TeamMarker {
    pub(super) fn load(
        resources: &ResourceBundle,
        geometry: &str,
        arena_type: i32,
        pings: &mut super::tactical_pings::TacticalPings,
    ) -> Result<Vec<Self>> {
        let mut markers = Vec::new();
        for marker in resources.prebattle_markers(geometry, arena_type)? {
            for (team, visible) in [1, 2].into_iter().zip(marker.teams) {
                if visible {
                    markers.push(Self {
                        id: pings
                            .next_location_id()
                            .context("Prebattle marker IDs exhausted")?,
                        team,
                        marker: marker.clone(),
                    });
                }
            }
        }
        Ok(markers)
    }
}

impl Battle {
    pub(super) fn has_prebattle_marker(&self, team: u8, id: i32) -> bool {
        self.round.phase == RoundPhase::Countdown
            && self
                .prebattle_markers
                .iter()
                .any(|marker| marker.team == team && marker.id == id)
    }

    #[tracing::instrument(name = "battles.prebattle_markers", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id,
        input.participant.id = peer.0, input.team = team, input.marker.remove = remove,
        output.markers.count = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ), err)]
    pub(super) fn send_prebattle_markers(
        &self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        peer: ParticipantId,
        team: u8,
        remove: bool,
    ) -> Result<()> {
        let mut queued = 0;
        let span = tracing::Span::current();
        for entry in self
            .prebattle_markers
            .iter()
            .filter(|entry| entry.team == team)
        {
            let name = if remove {
                "PREBATTLE_WAYPOINT"
            } else {
                &entry.marker.name
            };
            let position = entry
                .marker
                .position
                .to_array()
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect();
            delivery
                .send_avatar(
                    peer,
                    AvatarUpdate::Messenger {
                        action: if remove { 74 } else { 79 },
                        request: 0,
                        args: MessengerArgs {
                            int32Arg1: entry.id,
                            int64Arg1: i64::try_from(self.arena_unique_id)?,
                            strArg1: Bytes(name.as_bytes().to_vec()),
                            strArg2: Bytes(position),
                            ..Default::default()
                        },
                    },
                )
                .inspect_err(|_| {
                    span.record("otel.status_code", "ERROR");
                    span.record("output.markers.count", queued);
                })?;
            queued += 1;
        }
        span.record("output.markers.count", queued);
        Ok(())
    }
}

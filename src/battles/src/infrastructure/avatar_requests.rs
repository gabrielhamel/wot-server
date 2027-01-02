use super::{ArenaDelivery, AvatarUpdate, Participant, ParticipantId};
use crate::application::{AvatarOperation, AvatarRequest};
use tracing::{Span, error, field::Empty};
use wot_shared_kernel::ArenaSeason;

const SET_ACTIVE_VEHICLE_SEASON: i16 = 121;
const REQUEST_NO_RESPONSE: i16 = 202;
const SUCCESS: i16 = 0;
const FAILURE: i16 = -1;
const WRONG_ARGS: i16 = -2;

pub(super) fn decode(request_id: i16, command_id: i16, arg0: i64, arg1: i64) -> AvatarRequest {
    let operation = match command_id {
        SET_ACTIVE_VEHICLE_SEASON => AvatarOperation::ConfirmVehicleSeason {
            vehicle_type_id: arg0,
            season: arg1,
        },
        _ => AvatarOperation::Unsupported,
    };
    AvatarRequest {
        request_id,
        command_id,
        operation,
    }
}

fn season_code(season: ArenaSeason) -> i64 {
    match season {
        ArenaSeason::Winter => 1,
        ArenaSeason::Summer => 2,
        ArenaSeason::Desert => 4,
    }
}

impl Participant {
    #[tracing::instrument(name = "battles.avatar_command", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id,
        input.participant.id = sender.0, input.request_id = request.request_id,
        input.command_id = request.command_id, input.vehicle_type_id = Empty, input.season = Empty,
        output.outcome = Empty, output.response_code = Empty, output.delivery = Empty,
        otel.status_code = Empty,
    ))]
    pub(super) fn avatar_request(
        &self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        sender: ParticipantId,
        request: AvatarRequest,
        parent: &Span,
    ) {
        let span = Span::current();
        let AvatarRequest {
            request_id,
            command_id,
            operation,
        } = request;
        let (outcome, result_id, error) = match operation {
            AvatarOperation::ConfirmVehicleSeason {
                vehicle_type_id,
                season,
            } => {
                span.record("input.vehicle_type_id", vehicle_type_id);
                span.record("input.season", season);
                if vehicle_type_id <= 0 || vehicle_type_id != self.score.vehicle_type_id {
                    ("wrong_vehicle", WRONG_ARGS, "Invalid arena vehicle")
                } else if season != season_code(self.tank.season) {
                    ("wrong_season", WRONG_ARGS, "Invalid arena season")
                } else {
                    ("confirmed", SUCCESS, "")
                }
            }
            AvatarOperation::Unsupported => {
                span.record("otel.status_code", "ERROR");
                parent.record("otel.status_code", "ERROR");
                error!(request_id, command_id, "Avatar command is not implemented");
                ("unimplemented", FAILURE, "Avatar command not implemented")
            }
        };
        span.record("output.outcome", outcome);
        parent.record("output.outcome", outcome);
        if request_id == REQUEST_NO_RESPONSE {
            span.record("output.delivery", "not_requested");
            return;
        }
        span.record("output.response_code", result_id);
        let response = AvatarUpdate::CommandResponse {
            request_id,
            result_id,
            error,
        };
        if let Err(error) = delivery.send_avatar(sender, response) {
            span.record("output.delivery", "enqueue_failed");
            span.record("otel.status_code", "ERROR");
            parent.record("otel.status_code", "ERROR");
            error!(%error, request_id, command_id, "Could not queue Avatar command response");
        } else {
            span.record("output.delivery", "queued");
        }
    }
}

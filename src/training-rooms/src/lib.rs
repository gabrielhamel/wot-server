#![forbid(unsafe_code)]

mod application;
mod domain;

pub mod contract {
    pub use crate::application::{RoomDeparture, TrainingRooms};
    pub use crate::domain::{
        HostRequired, JoinRejection, MAX_ASSIGNED_PLAYERS, MAX_ROOM_PLAYERS, ReadySeat,
        RoomEntrant, RoomHost, RoomMember, RosterSlot, RoundRejection, TeamConfirmation,
        TrainingRoom, TrainingRoomSettings, VoiceChatMode, valid_invitation_comment,
    };
}

//! Arena output delivery to native clients and bot controllers.

use super::{
    AvatarUpdate, ParticipantId, ScriptValue, bots::BotPeer, mercury::MercuryArena,
    wire::EntryBootstrap, worker::BattleOutput,
};
use crate::application::{bots::BotCombatEvent, feedback::DamageFeedback};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::SocketAddrV4,
};
use tokio::sync::mpsc;
use tracing::{Span, error};
use wot_platform::mercury::{
    app::client::element::arena::{AvatarPosition, CreateArenaEntity, VehiclePosition},
    net::element::{Element, SimpleElement},
};

#[derive(Default)]
pub(super) struct ObserverHuds {
    target_by_observer: HashMap<ParticipantId, ParticipantId>,
    observers_by_target: HashMap<ParticipantId, Vec<ParticipantId>>,
}

impl ObserverHuds {
    pub(super) fn following(&self, driver: ParticipantId) -> &[ParticipantId] {
        self.observers_by_target
            .get(&driver)
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn follow(&mut self, observer: ParticipantId, target: Option<ParticipantId>) {
        if let Some(previous) = self.target_by_observer.remove(&observer)
            && let Some(viewers) = self.observers_by_target.get_mut(&previous)
        {
            viewers.retain(|id| *id != observer);
            if viewers.is_empty() {
                self.observers_by_target.remove(&previous);
            }
        }
        if let Some(driver) = target {
            self.target_by_observer.insert(observer, driver);
            self.observers_by_target
                .entry(driver)
                .or_default()
                .push(observer);
        }
    }

    pub(super) fn remove(&mut self, peer: ParticipantId) {
        self.follow(peer, None);
        for observer in self.observers_by_target.remove(&peer).unwrap_or_default() {
            self.target_by_observer.remove(&observer);
        }
    }
}

pub(super) trait ArenaDelivery {
    fn observer_huds(&mut self) -> &mut ObserverHuds;
    fn bot(&mut self, _participant: ParticipantId) -> Option<&mut BotPeer> {
        None
    }
    fn close_bot(&mut self, _participant: ParticipantId) {}
    fn bot_combat(&mut self, participant: ParticipantId, event: BotCombatEvent) {
        if let Some(peer) = self.bot(participant) {
            peer.send_combat(event);
        }
    }
    fn send_damage_feedback(
        &mut self,
        participant: ParticipantId,
        feedback: DamageFeedback,
    ) -> io::Result<()> {
        self.send_damage_feedbacks(participant, [feedback])
    }
    fn send_damage_feedbacks(
        &mut self,
        participant: ParticipantId,
        feedback: impl IntoIterator<Item = DamageFeedback>,
    ) -> io::Result<()> {
        if let Some(peer) = self.bot(participant) {
            for event in feedback {
                peer.send_combat(event.into());
            }
            return Ok(());
        }
        let events = feedback.into_iter().map(Into::into).collect();
        self.send_avatar(participant, AvatarUpdate::BattleEvents(events))
    }
    fn disconnect(&mut self, participant: ParticipantId);
    fn bootstrap(
        &mut self,
        participant: ParticipantId,
        bootstrap: EntryBootstrap,
        vehicle: CreateArenaEntity,
        tick: u32,
    ) -> io::Result<()>;
    fn enable_arena_cell(&mut self, participant: ParticipantId, vehicle_id: u32) -> io::Result<()>;
    fn send_avatar(&mut self, participant: ParticipantId, update: AvatarUpdate) -> io::Result<()>;
    fn send_arena_element<E: SimpleElement + Send + 'static>(
        &mut self,
        participant: ParticipantId,
        element: E,
    ) -> io::Result<()>;
    fn send_arena_property(
        &mut self,
        participant: ParticipantId,
        entity_id: Option<u32>,
        element_id: u8,
        property: impl Element<()> + Send + 'static,
    ) -> io::Result<()>;
    fn arena_vehicle_method(
        &mut self,
        participant: ParticipantId,
        entity_id: u32,
        name: &str,
        args: Vec<ScriptValue>,
    ) -> io::Result<()>;
    fn publish_positions(&mut self, positions: BattlePositions);
}

type DeliveryAction = Box<dyn FnOnce(&mut MercuryArena<'_>) -> io::Result<()> + Send>;

pub struct BattleDelivery {
    participant: ParticipantId,
    parent: Span,
    action: DeliveryAction,
}

impl BattleDelivery {
    pub fn participant(&self) -> ParticipantId {
        self.participant
    }

    pub fn deliver(self, adapter: &mut MercuryArena<'_>) -> io::Result<()> {
        self.parent.in_scope(|| {
            let result = (self.action)(adapter);
            if let Err(error) = &result {
                self.parent.record("otel.status_code", "ERROR");
                error!(%error, "Queued arena message could not be delivered");
            }
            result
        })
    }
}

pub struct BattlePositions {
    pub(super) battle_id: u32,
    pub(super) tick: u8,
    pub(super) recipients: Vec<(ParticipantId, HashSet<u32>, Option<glam::Vec3>)>,
    pub(super) vehicles: Vec<VehiclePosition>,
    pub(super) spans: Vec<Span>,
}

impl BattlePositions {
    pub fn deliver(self, adapter: &mut MercuryArena<'_>) {
        let replication = self
            .spans
            .first()
            .cloned()
            .unwrap_or_else(tracing::Span::none);
        let mut delivered = 0;
        let mut attempted = 0;
        for (participant, visible, detached_camera) in &self.recipients {
            if !adapter.has_client(*participant) {
                continue;
            }
            attempted += 1;
            let result = replication.in_scope(|| {
                adapter.deliver_positions(
                    *participant,
                    self.tick,
                    AvatarPosition {
                        reference: 0,
                        position: detached_camera.unwrap_or(glam::Vec3::ZERO),
                        direction: glam::Vec3::ZERO,
                    },
                    self.vehicles
                        .iter()
                        .filter(|pose| visible.contains(&pose.entity_id))
                        .cloned(),
                )
            });
            match result {
                Ok(()) => delivered += 1,
                Err(error) => {
                    replication.in_scope(|| {
                        error!(%error, battle_id = self.battle_id, "Could not send battle tick");
                    });
                    if error.kind() != io::ErrorKind::WouldBlock {
                        adapter.disconnect(*participant);
                    }
                }
            }
        }
        if delivered == attempted {
            self.finish(attempted, delivered, None);
        } else {
            self.finish(
                attempted,
                delivered,
                Some("Arena pose snapshot delivery failed"),
            );
        }
    }

    fn finish(self, recipients: usize, delivered: usize, error: Option<&str>) {
        for span in self.spans {
            span.record("output.recipients.count", recipients);
            span.record("output.delivered.count", delivered);
            if let Some(error) = error {
                span.record("otel.status_code", "ERROR");
                span.in_scope(|| error!(reason = error, "Arena pose replication incomplete"));
            }
        }
    }
}

pub(super) struct QueuedDelivery {
    pub(super) address: SocketAddrV4,
    pub(super) outbox: mpsc::Sender<BattleOutput>,
    pub(super) bots: HashMap<ParticipantId, BotPeer>,
    observer_huds: ObserverHuds,
}

impl QueuedDelivery {
    pub(super) fn new(address: SocketAddrV4, outbox: mpsc::Sender<BattleOutput>) -> Self {
        Self {
            address,
            outbox,
            bots: HashMap::new(),
            observer_huds: ObserverHuds::default(),
        }
    }

    fn send(
        &self,
        participant: ParticipantId,
        action: impl FnOnce(&mut MercuryArena<'_>) -> io::Result<()> + Send + 'static,
    ) -> io::Result<()> {
        if self.bots.contains_key(&participant) {
            return Ok(());
        }
        self.outbox
            .blocking_send(BattleOutput::Deliver(BattleDelivery {
                participant,
                parent: Span::current(),
                action: Box::new(action),
            }))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Arena output queue closed"))
    }
}

impl ArenaDelivery for QueuedDelivery {
    fn observer_huds(&mut self) -> &mut ObserverHuds {
        &mut self.observer_huds
    }

    fn bot(&mut self, participant: ParticipantId) -> Option<&mut BotPeer> {
        self.bots.get_mut(&participant)
    }

    fn close_bot(&mut self, participant: ParticipantId) {
        self.bots.remove(&participant);
    }

    fn disconnect(&mut self, participant: ParticipantId) {
        if let Some(peer) = self.bot(participant) {
            peer.stop();
            return;
        }
        let _ = self.send(participant, move |adapter| {
            adapter.disconnect(participant);
            Ok(())
        });
    }

    fn bootstrap(
        &mut self,
        participant: ParticipantId,
        bootstrap: EntryBootstrap,
        vehicle: CreateArenaEntity,
        tick: u32,
    ) -> io::Result<()> {
        self.send(participant, move |adapter| {
            adapter.bootstrap(participant, bootstrap, vehicle, tick)
        })
    }

    fn enable_arena_cell(&mut self, participant: ParticipantId, vehicle: u32) -> io::Result<()> {
        self.send(participant, move |adapter| {
            adapter.enable_arena_cell(participant, vehicle)
        })
    }

    fn send_avatar(&mut self, participant: ParticipantId, update: AvatarUpdate) -> io::Result<()> {
        if let Some(bot) = self.bots.get_mut(&participant) {
            update.publish_bot_combat(|event| bot.send_combat(event));
            return Ok(());
        }
        self.send(participant, move |adapter| {
            adapter.send_avatar(participant, update)
        })
    }

    fn send_arena_element<E: SimpleElement + Send + 'static>(
        &mut self,
        participant: ParticipantId,
        element: E,
    ) -> io::Result<()> {
        self.send(participant, move |adapter| {
            adapter.send_arena_element(participant, element)
        })
    }

    fn send_arena_property(
        &mut self,
        participant: ParticipantId,
        entity: Option<u32>,
        element: u8,
        property: impl Element<()> + Send + 'static,
    ) -> io::Result<()> {
        self.send(participant, move |adapter| {
            adapter.send_arena_property(participant, entity, element, property)
        })
    }

    fn arena_vehicle_method(
        &mut self,
        participant: ParticipantId,
        entity: u32,
        name: &str,
        args: Vec<ScriptValue>,
    ) -> io::Result<()> {
        let name = name.to_owned();
        self.send(participant, move |adapter| {
            adapter.arena_vehicle_method(participant, entity, &name, args)
        })
    }

    fn publish_positions(&mut self, positions: BattlePositions) {
        if let Err(mpsc::error::TrySendError::Full(BattleOutput::Positions(positions))) =
            self.outbox.try_send(BattleOutput::Positions(positions))
        {
            let recipients = positions.recipients.len();
            positions.finish(recipients, 0, Some("arena output queue full"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_output_queue_drops_only_the_unreliable_snapshot() {
        let (outbox, mut outputs) = mpsc::channel(1);
        let mut gateway = wot_screenplay::Actor::named("Delivery gateway").who_can(
            QueuedDelivery::new(SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0), outbox),
        );
        let participant = ParticipantId(3);
        gateway.attempts_to(|delivery| delivery.disconnect(participant));
        let snapshot = || BattlePositions {
            battle_id: 1,
            tick: 7,
            recipients: vec![(participant, Default::default(), None)],
            vehicles: Vec::new(),
            spans: Vec::new(),
        };

        gateway.attempts_to(|delivery| delivery.publish_positions(snapshot()));
        let BattleOutput::Deliver(disconnect) = outputs.try_recv().unwrap() else {
            panic!("disconnect should keep its slot");
        };
        assert_eq!(disconnect.participant(), participant);
        assert!(matches!(
            outputs.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));

        gateway.attempts_to(|delivery| delivery.publish_positions(snapshot()));
        assert!(matches!(outputs.try_recv(), Ok(BattleOutput::Positions(_))));
    }
}

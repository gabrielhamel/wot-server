//! Prepares Account creation off the gateway and attaches it to the live session.

use super::*;
use wot_platform::{mercury::app::base::PreparedBasePlayer, work::ParallelJobs};

pub(super) const CONCURRENCY: usize = 4;
pub(super) type GarageJobs =
    ParallelJobs<(ClientKey, u64), std::io::Result<PreparedBasePlayer<Account>>>;

impl Gateway {
    #[tracing::instrument(name = "player_sessions.enable", skip_all,
        parent = self.sessions.get(&client).and_then(|session| session.garage_return.as_ref()?.id())
            .or_else(|| self.temporary.enable_parent(client)), fields(
        ddd.bounded_context.name = "player_sessions", input.client.address = %client,
        input.participant.id = tracing::field::Empty,
        output.account.version_property = tracing::field::Empty,
        output.account.static_components_count = tracing::field::Empty,
        output.store.host = tracing::field::Empty,
        output.training_room.visible = tracing::field::Empty,
        output.training_room.description_enabled = tracing::field::Empty,
        output.equipment_upgrades.enabled = tracing::field::Empty,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ), err)]
    pub(super) fn enable(&mut self, client: ClientKey) -> Result<()> {
        self.queue_entity_bootstrap(client).inspect_err(|_| {
            let span = tracing::Span::current();
            span.record("output.outcome", "bootstrap_failed");
            span.record("otel.status_code", "ERROR");
        })
    }

    fn queue_entity_bootstrap(&mut self, client: ClientKey) -> Result<()> {
        let span = tracing::Span::current();
        if let Some(participant) = self.temporary.enable(client) {
            span.record("input.participant.id", participant.0);
            span.record("output.outcome", "awaiting_arena");
            return Ok(());
        }
        let Some(session) = self.sessions.get_mut(&client) else {
            span.record("output.outcome", "stale");
            return Ok(());
        };
        let participant = ParticipantId(session.generation);
        span.record("input.participant.id", participant.0);
        if session.location == SessionLocation::Arena {
            let result = self.battle_worker.enter(participant);
            if result.is_ok() {
                span.record("output.outcome", "arena_entry_queued");
            }
            self.handle_battle_submission(client, result);
            return Ok(());
        }
        if session.location != SessionLocation::AwaitingGarage {
            span.record("output.outcome", "already_enabled");
            return Ok(());
        }
        session.garage_return = None;
        let store_settings = if let Some((origin, host)) = self
            .store
            .as_ref()
            .and_then(|store| store.origin_for(client.addr()))
        {
            if session.store_token.is_none() {
                session.store_token = Some(StoreToken::generate()?);
            }
            session.store_token.as_ref().map(|token| {
                (
                    format!("{origin}/shop/#{}", token.encode()),
                    host.into_owned(),
                )
            })
        } else {
            None
        };
        let advertised = super::super::endpoint::advertised_base(
            self.config.advertised_base,
            self.base.addr()?,
            client.addr(),
        )?;
        let display_name = session.account.snapshot.display_name().to_owned();
        let account_id = session.account.snapshot.id();
        let generation = session.generation;
        let bootstrap = self.account_bootstrap.clone();
        let dispatch = self.base.shared_dispatch();
        let entity_id = self.base.reserve_entity_id();
        let training = self.config.training_room_visible;
        let equipment_upgrades = self.catalog.equipment_upgrades_enabled();
        anyhow::ensure!(
            self.garage_bootstraps
                .submit(&self.runtime, (client, generation), move || {
                    let span = tracing::Span::current();
                    let encode = tracing::info_span!(
                        "player_sessions.encode_garage",
                        "ddd.bounded_context.name" = "player_sessions",
                        "input.participant.id" = generation,
                        "user.id" = account_id,
                        "output.account.settings_count" = tracing::field::Empty,
                        "output.outcome" = tracing::field::Empty,
                        "otel.status_code" = tracing::field::Empty,
                    );
                    encode.in_scope(|| {
                        let settings = bootstrap::server_settings_with_chat(
                            advertised,
                            store_settings
                                .as_ref()
                                .map(|(url, host)| (url.as_str(), host.as_str())),
                            training,
                            equipment_upgrades,
                        );
                        if let wot_platform::client_formats::pickle::Value::Dict(entries) =
                            &settings.0
                            && let Ok(count) = i64::try_from(entries.len())
                        {
                            encode.record("output.account.settings_count", count);
                        }
                        let result = PreparedBasePlayer::encode(
                            &dispatch,
                            entity_id,
                            bootstrap.encode(&display_name, settings),
                        );
                        let player = match result {
                            Ok(player) => {
                                encode.record("output.outcome", "encoded");
                                player
                            }
                            Err(error) => {
                                encode.record("output.outcome", "encoding_failed");
                                encode.record("otel.status_code", "ERROR");
                                error!(%error, "Could not encode garage bootstrap");
                                return Err(error);
                            }
                        };
                        span.record("output.training_room.visible", training);
                        span.record("output.training_room.description_enabled", training);
                        span.record("output.equipment_upgrades.enabled", equipment_upgrades);
                        if let Some((_, host)) = store_settings {
                            span.record("output.store.host", host.as_str());
                        }
                        Ok(player)
                    })
                }),
            "Garage bootstrap queue full"
        );
        session.location = SessionLocation::PreparingGarage;
        Ok(())
    }

    pub(super) fn poll_garage_bootstraps(&mut self) {
        while let Some(completion) = self.garage_bootstraps.try_recv() {
            let (client, generation) = completion.key;
            completion.parent.in_scope(|| {
                let result = self.complete_garage_bootstrap(
                    client,
                    generation,
                    completion
                        .result
                        .map_err(anyhow::Error::from)
                        .and_then(|result| result.map_err(anyhow::Error::from)),
                );
                if let Err(error) = result {
                    completion
                        .parent
                        .record("output.outcome", "bootstrap_failed");
                    completion.parent.record("otel.status_code", "ERROR");
                    error!(%error, "Garage bootstrap failed");
                    self.base.disconnect_client(client);
                }
            });
        }
    }

    fn complete_garage_bootstrap(
        &mut self,
        client: ClientKey,
        generation: u64,
        player: Result<PreparedBasePlayer<Account>>,
    ) -> Result<()> {
        let span = tracing::Span::current();
        let Some(session) = self.sessions.get_mut(&client).filter(|session| {
            session.generation == generation && session.location == SessionLocation::PreparingGarage
        }) else {
            span.record("output.outcome", "stale");
            return Ok(());
        };
        let entity = self.base.attach_base_player(client, player?)?;
        span.record(
            "output.account.version_property",
            self.account_bootstrap.version_property(),
        );
        span.record(
            "output.account.static_components_count",
            self.account_bootstrap.static_components_count,
        );
        session.location = SessionLocation::LoadingGarage(entity);
        let snapshot = &session.account.snapshot;
        let account_id = snapshot.id();
        self.base
            .entity(entity)?
            .showGUI(bootstrap::show_gui_ctx(account_id))?;
        span.record("output.outcome", "garage_created");
        info!(account_id, vehicles = snapshot.vehicle_count(), %client, "Garage account created");
        Ok(())
    }
}

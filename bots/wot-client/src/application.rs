use crate::{
    Action, Event, NativeBundle,
    infrastructure::{connection::Connection, controls, replication::World},
};
use anyhow::{Context, Result, ensure};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, MissedTickBehavior},
};
use tracing::{Span, field::Empty};
use wot_mercury::mercury::{app::dispatch::ScriptDispatch, net::bundle::Bundle, script};
use wot_resources::ResourceBundle;

enum Output {
    Stationary,
    Observations(mpsc::Sender<Event>),
    Native(mpsc::Sender<NativeBundle>),
}

impl Output {
    async fn receive(&self, world: &mut World<'_>, bundle: Bundle) -> Result<()> {
        match self {
            Self::Native(sender) => deliver(sender, world.receive(bundle).await?).await,
            Self::Observations(sender) => {
                for message in world.update(&bundle).await? {
                    deliver(
                        sender,
                        Event {
                            seat: world.seat,
                            message,
                        },
                    )
                    .await?;
                }
                Ok(())
            }
            Self::Stationary => world.update(&bundle).await.map(drop),
        }
    }
}

async fn deliver<T>(sender: &mpsc::Sender<T>, event: T) -> Result<()> {
    match sender.send_timeout(event, Duration::from_secs(2)).await {
        Ok(()) => Ok(()),
        Err(mpsc::error::SendTimeoutError::Closed(_)) => {
            anyhow::bail!("Client event receiver closed")
        }
        Err(mpsc::error::SendTimeoutError::Timeout(_)) => {
            anyhow::bail!("Client event queue stalled")
        }
    }
}

pub struct Login {
    pub address: SocketAddr,
    pub username: String,
    pub password: String,
    pub public_key: Option<Arc<rsa::RsaPublicKey>>,
}

#[derive(Clone)]
pub struct Client {
    dispatch: Arc<ScriptDispatch>,
    models: Option<Arc<crate::loadout::Models>>,
}

impl Client {
    /// Share a prevalidated script dispatch when no local model lookup is required.
    pub fn new(dispatch: Arc<ScriptDispatch>) -> Self {
        Self {
            dispatch,
            models: None,
        }
    }

    pub fn load(resources: &ResourceBundle) -> Result<Self> {
        let dispatch = ScriptDispatch::new(script::load(resources)?);
        controls::validate(&dispatch)?;
        Ok(Self {
            dispatch: Arc::new(dispatch),
            models: Some(Arc::new(crate::loadout::Models::load(resources)?)),
        })
    }

    pub async fn stationary(&self, login: Login, cancel: watch::Receiver<bool>) -> Result<()> {
        let (_sender, commands) = mpsc::channel(1);
        self.session(login, cancel, Output::Stationary, commands)
            .await
    }

    pub async fn run(
        &self,
        login: Login,
        cancel: watch::Receiver<bool>,
        events: mpsc::Sender<Event>,
        commands: mpsc::Receiver<(Span, Action)>,
    ) -> Result<()> {
        self.session(login, cancel, Output::Observations(events), commands)
            .await
    }

    /// Receive every accepted battle bundle in channel order, including entry,
    /// effects, post-round traffic and the final reset. Readiness is automatic.
    pub async fn run_native(
        &self,
        login: Login,
        cancel: watch::Receiver<bool>,
        events: mpsc::Sender<NativeBundle>,
        commands: mpsc::Receiver<(Span, Action)>,
    ) -> Result<()> {
        self.session(login, cancel, Output::Native(events), commands)
            .await
    }

    #[tracing::instrument(name = "client.session", skip_all, fields(
        ddd.bounded_context.name = "bot_controller", input.stationary = matches!(events, Output::Stationary),
        input.native_stream = matches!(events, Output::Native(_)),
        input.encrypted_login = login.public_key.is_some(), input.battle.id = Empty,
        input.entity_id = Empty, output.outcome = Empty, otel.status_code = Empty,
    ))]
    async fn session(
        &self,
        login: Login,
        mut cancel: watch::Receiver<bool>,
        events: Output,
        commands: mpsc::Receiver<(Span, Action)>,
    ) -> Result<()> {
        let outcome = self.participate(login, &mut cancel, events, commands).await;
        let span = Span::current();
        match outcome {
            Ok(label) => {
                span.record("output.outcome", label);
                Ok(())
            }
            Err(error) => {
                span.record("output.outcome", "failed");
                span.record("otel.status_code", "ERROR");
                tracing::error!(%error, "Mercury client session failed");
                Err(error)
            }
        }
    }

    async fn participate(
        &self,
        login: Login,
        cancel: &mut watch::Receiver<bool>,
        events: Output,
        commands: mpsc::Receiver<(Span, Action)>,
    ) -> Result<&'static str> {
        let mut connection = tokio::select! {
            _ = cancel.wait_for(|value| *value) => return Ok("cancelled"),
            result = Connection::login(login) => result?,
        };
        let outcome = tokio::select! {
            _ = cancel.wait_for(|value| *value) => Ok("cancelled"),
            result = self.play(&mut connection, events, commands) => result,
        };
        if !matches!(outcome, Ok("finished"))
            && let Err(error) = connection.disconnect().await
        {
            tracing::warn!(%error, "Could not notify BaseApp of session closure");
        }
        outcome
    }

    async fn play(
        &self,
        connection: &mut Connection,
        events: Output,
        mut commands: mpsc::Receiver<(Span, Action)>,
    ) -> Result<&'static str> {
        let mut world = World::new(&self.dispatch, self.models.as_deref())?;
        let mut maintenance = tokio::time::interval(Duration::from_millis(100));
        maintenance.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut received = Instant::now();
        let mut ready = false;
        loop {
            tokio::select! {
                packet = connection.read() => {
                    let bundles = connection.accept(packet?).await?;
                    if !bundles.is_empty() { received = Instant::now(); }
                    for bundle in bundles {
                        events.receive(&mut world, bundle).await?;
                        if !ready && world.started() {
                            let span = Span::current();
                            span.record("input.battle.id", world.seat.battle_id);
                            span.record("input.entity_id", world.seat.bot_id);
                            let mut packet = connection.authenticated()?;
                            controls::ready(&self.dispatch, &mut packet)?;
                            connection.send(packet, true).await?;
                            ready = true;
                        }
                        if world.finished() {
                            return Ok("finished");
                        }
                    }
                }
                command = commands.recv(), if ready => {
                    let Some((parent, action)) = command else { return Ok("controller_closed") };
                    let input = controls::Input { action, avatar: world.avatar, seat: world.seat, tick: world.tick };
                    input.send(&parent, &self.dispatch, connection).await?;
                }
                _ = maintenance.tick() => {
                    ensure!(received.elapsed() < Duration::from_secs(30), "Mercury client timed out");
                    connection.maintain().await.context("Mercury maintenance failed")?;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn bundle_dispatch() -> Arc<ScriptDispatch> {
    static DISPATCH: std::sync::LazyLock<Arc<ScriptDispatch>> = std::sync::LazyLock::new(|| {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        Client::load(&resources).unwrap().dispatch
    });
    Arc::clone(&DISPATCH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, Poses};

    #[tokio::test]
    async fn a_busy_controller_gets_both_poses_in_order_or_an_explicit_failure() {
        let (sender, mut events) = mpsc::channel(1);
        let pose = |tick| {
            Message::Poses(Poses {
                tick,
                ..Default::default()
            })
        };
        deliver(&sender, pose(20)).await.unwrap();
        let pending = deliver(&sender, pose(21));
        tokio::pin!(pending);
        tokio::select! {
            biased;
            _ = &mut pending => panic!("The full queue must wait for capacity"),
            _ = tokio::task::yield_now() => {}
        }
        assert!(matches!(
            events.recv().await,
            Some(Message::Poses(Poses { tick: 20, .. }))
        ));
        pending.await.unwrap();
        assert!(matches!(
            events.recv().await,
            Some(Message::Poses(Poses { tick: 21, .. }))
        ));
        events.close();
        assert!(deliver(&sender, pose(22)).await.is_err());
    }
}

use super::*;
use crate::contract::{BotBehavior, bots::BotId};
use std::process::{Child, Command};
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
    time::{sleep, timeout},
};
use wot_screenplay::Actor;

struct Connector(Child);

impl Drop for Connector {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires WOT_RESOURCE_DIR, SKILL4LTU_BIN and SKILL4LTU_MODEL"]
async fn skill4ltu_drives_a_stationary_tank_through_the_live_connector() -> Result<()> {
    let (id, mut battle, wire) = projectile_tests::prepare_projectile_battle(
        &[1, 2],
        Default::default(),
        Some(BotBehavior::Connector),
    );
    let bot = BotId(22);
    let driver = ParticipantId::bot(bot.0);
    let human = ParticipantId(1);
    let start = battle.started_at;
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        battle.map.bounds,
        battle.parameters,
    )?;
    for (&player, participant) in &mut battle.players {
        participant.entered = true;
        participant.tank.position = if player == driver {
            Vec3::ZERO
        } else {
            Vec3::X * 100.
        };
        participant.vehicle.position = participant.tank.position;
        participant.vehicle.direction = Vec3::ZERO;
    }
    battle
        .physics
        .warm_spawns(&battle.obstacles, &battle.players);
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(human, id)].into(),
        wire: Some(wire),
    };
    let (outbox, _outputs) = mpsc::channel(4096);
    let mut delivery = delivery::QueuedDelivery::new("127.0.0.1:20010".parse()?, outbox);
    let registry = BotConnectors::default();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let (shutdown, watch) = watch::channel(false);
    let server = tokio::spawn(registry.clone().serve(listener, watch));
    let connector = Connector(
        Command::new(std::env::var_os("SKILL4LTU_BIN").context("missing binary")?)
            .args(["--endpoint", &endpoint, "--model"])
            .arg(std::env::var_os("SKILL4LTU_MODEL").context("missing model")?)
            .spawn()?,
    );
    let host = Actor::named("Battle host").who_can(registry);
    let choice = timeout(Duration::from_secs(15), async {
        loop {
            if let Some(choice) = host.asks(BotConnectors::choices).pop() {
                break choice;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_eq!(choice.name, "Skill4ltu");
    let assignment = host
        .asks(|registry| registry.reserve(&choice.id, bot))
        .context("seat reservation")?;
    let (control, _) = mpsc::channel(1);
    let (commands, mut input) = mpsc::channel(16);
    let controller = BotControl(control.downgrade(), commands.downgrade());
    let seat = tokio::task::block_in_place(|| {
        simulation.attach_bot_seat(&mut delivery, id, bot, start, true)
    })?;
    assignment.deliver(id, controller.session(id, bot, seat));
    for tick in 0..60 {
        let now = start + TICK * tick;
        if tick % 2 == 0 {
            let (span, command) = timeout(Duration::from_secs(3), input.recv())
                .await?
                .context("no drive command")?;
            tokio::task::block_in_place(|| {
                span.in_scope(|| simulation.apply_bot_input(&mut delivery, command, now))
            });
        }
        tokio::task::block_in_place(|| simulation.tick_with_delivery(&mut delivery, now + TICK));
    }
    let position = simulation.active[&id].players[&driver].tank.position;
    println!("Position after six seconds: {position:?}");
    assert!(position.z > 1. && position.y.abs() < 1.);
    shutdown.send(true)?;
    drop(connector);
    timeout(Duration::from_secs(5), server).await???;
    Ok(())
}

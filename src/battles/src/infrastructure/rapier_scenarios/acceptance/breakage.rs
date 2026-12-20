use super::*;

#[test]
fn fracturing_tall_and_low_props_preserves_flat_ground_pitch_and_vertical_speed() {
    let analyst = telemetry_analyst("scenery-fracture");
    let driver = ParticipantId(1);
    let dt = 1.0 / 60.0;
    let mut runs = Vec::new();
    for (height, part) in [(0.0, 0), (4.0, obstacles::TREE_PART), (0.24, 1)] {
        let obstacles = if part == 0 {
            obstacles::Scenery::default()
        } else {
            let a = Vec3::new(0.6, -0.5, 14.0);
            let b = Vec3::new(1.8, -0.5, 14.0);
            let c = b.with_y(height);
            let d = a.with_y(height);
            let e = c + Vec3::Z * 0.5;
            let f = d + Vec3::Z * 0.5;
            obstacles::Scenery::test_numbered_mesh(
                Some(0x7f7f_0002),
                [[a, b, c], [a, c, d], [d, c, e], [d, e, f]]
                    .map(|tri| (tri, Some((part, 1))))
                    .to_vec(),
            )
        };
        let mut battle =
            test_arena::with_scene(&[1], terrain::Terrain::flat_with_material(0), obstacles);
        let player = battle.players.get_mut(&driver).unwrap();
        place(player, Vec3::ZERO, 0.0);
        player.tank.drive(1);
        let mut broken = 0;
        let mut samples = Vec::new();
        let mut prev_y = 0.0;
        for tick in 1..=260 {
            broken += battle
                .advance_world(dt, f64::from(tick) * f64::from(dt))
                .iter()
                .map(|u| u.broken.len())
                .sum::<usize>();
            let vehicle = &battle.players[&driver].vehicle;
            samples.push((vehicle.direction.y, (vehicle.position.y - prev_y) / dt));
            prev_y = vehicle.position.y;
        }
        runs.push((samples, broken));
    }
    let (baseline, baseline_breaks) = &runs[0];
    assert_eq!(*baseline_breaks, 0);
    for (samples, broken) in &runs[1..] {
        assert_eq!(*broken, 1);
        for (tick, ((pitch, speed), (flat_pitch, flat_speed))) in
            samples.iter().zip(baseline).enumerate()
        {
            assert!(
                (pitch - flat_pitch).abs().to_degrees() < 1.0,
                "pitch at tick {tick}"
            );
            assert!(
                (speed - flat_speed).abs() < 0.15,
                "vertical speed at tick {tick}"
            );
        }
    }
    let spans = analyst.asks(finished_spans);
    assert!(spans.iter().any(|motion| {
        motion.name == "battles.world_motion"
            && has(motion, "input.entity_id", "12")
            && has(motion, "output.world.fragments_destroyed", "1")
            && has(motion, "output.world.post_solve_fractures", "0")
            && has(motion, "output.world.light_fragile_fractures", "1")
            && spans
                .iter()
                .any(|step| step.name == "battles.hull_physics" && child_of(motion, step))
    }));
}

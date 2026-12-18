#![forbid(unsafe_code)]
use bot_skill4ltu::domain::{Decision, History, Pose};
use wot_screenplay::Actor;

#[test]
fn driver_uses_local_motion_and_resets_after_a_gap() {
    let mut driver = Actor::named("Driver").who_can(History::default());
    let mut pose = Pose {
        x: 0.,
        z: 0.,
        yaw: std::f32::consts::FRAC_PI_2,
        pitch: 0.,
        roll: 0.,
    };
    let first = driver.ability_mut().observe(100, pose).unwrap();
    assert_eq!(first[9][8], 1.);
    assert_eq!(first[0], [0.; 9]);
    pose.x = 2.;
    assert!(driver.ability_mut().observe(200, pose).is_none());
    assert!(driver.ability_mut().observe(50, pose).is_none());
    let next = driver.ability_mut().observe(300, pose).unwrap();
    assert!((next[9][0] - 0.5).abs() < 0.0001);
    assert!(next[9][1].abs() < 0.0001);
    assert_eq!(next[8][7], 1.);
    let reset = driver.ability_mut().observe(11000, pose).unwrap();
    assert_eq!(reset[8], [0.; 9]);
    assert_eq!(reset[9][8], 0.);
    pose.x = f32::NAN;
    assert!(driver.ability_mut().observe(11200, pose).is_none());
}

#[test]
fn controls_use_independent_logits_and_ignore_invalid_predictions() {
    let decision = Decision::from_output([0., -1., 2., 0., 1., -2., -0.5, 0.25]).unwrap();
    assert_eq!((decision.throttle, decision.steering), (2, 1));
    assert_eq!(
        (decision.forward_metres, decision.right_metres),
        (-15., 7.5)
    );
    assert!(Decision::from_output([f32::NAN; 8]).is_none());
}

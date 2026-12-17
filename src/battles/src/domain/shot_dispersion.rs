use super::parameters::BattleParameters;
use glam::Vec3;
use std::f64::consts::TAU;

pub(super) fn launch_direction(
    center: Vec3,
    dispersion: f32,
    parameters: &BattleParameters,
) -> Vec3 {
    if !parameters.combat_rng
        || dispersion <= 0.0
        || parameters.shot_radial_standard_deviation == 0.0
    {
        return center;
    }

    let standard_normal =
        (-2.0 * (-fastrand::f64()).ln_1p()).sqrt() * (TAU * fastrand::f64()).cos();
    let radius = standard_normal.abs() * f64::from(parameters.shot_radial_standard_deviation);
    let mut radius = if radius <= 1.0 {
        radius
    } else {
        fastrand::f64()
    };
    let bullseye = f64::from(parameters.shot_bullseye_radius_fraction);
    if radius < bullseye
        && bullseye < 1.0
        && fastrand::f64() >= f64::from(parameters.shot_bullseye_retention)
    {
        let next_ring_width = bullseye.min(1.0 - bullseye);
        radius = bullseye + next_ring_width * (radius / bullseye);
    }
    let (sin, cos) = (TAU * fastrand::f64()).sin_cos();
    let forward = center.as_dvec3().normalize();
    let (right, up) = forward.any_orthonormal_pair();
    let offset = (right * cos + up * sin) * (radius * f64::from(dispersion));
    (forward + offset).normalize().as_vec3()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn shots_stay_inside_the_reticle_and_cluster_toward_the_center() {
        let gunner = Actor::named("Gunner").who_can(BattleParameters::default());
        let dispersion = 0.02;
        fastrand::seed(3767);
        for center in [Vec3::Y, -Vec3::Y, Vec3::new(1.0, -0.5, 0.3).normalize()] {
            let mut inside_half_radius = 0;
            let mut inside_bullseye = 0;
            let mut average_offset = Vec3::ZERO;
            for _ in 0..4096 {
                let direction =
                    gunner.asks(|settings| launch_direction(center, dispersion, settings));
                assert!(direction.is_normalized());
                let forward = center.dot(direction);
                assert!(forward > 0.0);
                let offset = direction / forward - center;
                let radius = offset.length() / dispersion;
                assert!(radius <= 1.00001);
                inside_half_radius += usize::from(radius < 0.5);
                inside_bullseye += usize::from(radius < 0.1);
                average_offset += offset / dispersion / 4096.0;
            }
            assert!((2600..3100).contains(&inside_half_radius));
            assert!((340..490).contains(&inside_bullseye));
            assert!(average_offset.length() < 0.03);
        }
    }

    #[test]
    fn disabling_rng_returns_the_exact_center_without_consuming_a_random_draw() {
        let gunner = Actor::named("Gunner").who_can(BattleParameters {
            combat_rng: false,
            ..Default::default()
        });
        let center = Vec3::new(1.0, -0.2, 0.45).normalize();
        fastrand::seed(5);
        let first = fastrand::u64(..);
        fastrand::seed(5);
        assert_eq!(
            gunner.asks(|settings| launch_direction(center, 0.35, settings)),
            center
        );
        assert_eq!(fastrand::u64(..), first);
    }
}

//! Trajectory calculations shared by the server simulation and external controllers.

/// Low trajectory elevation in radians for a shot to the given displacement.
pub fn projectile_elevation(horizontal: f32, height: f32, speed: f32, gravity: f32) -> f32 {
    if gravity <= 0.0 || horizontal < 0.001 {
        return height.atan2(horizontal);
    }
    let squared_speed = speed * speed;
    let discriminant = squared_speed * squared_speed
        - gravity * (gravity * horizontal * horizontal + 2.0 * height * squared_speed);
    if discriminant < 0.0 {
        return squared_speed.atan2(gravity * horizontal);
    }
    (gravity * horizontal * horizontal + 2.0 * height * squared_speed)
        .atan2(horizontal * (squared_speed + discriminant.sqrt()))
}

#[cfg(test)]
mod tests {
    use super::projectile_elevation as elevation;

    #[test]
    fn angle_intersects_target_after_gravity_drop() {
        let (distance, height, speed, gravity) = (300.0, 15.0, 200.0, 9.81);
        let pitch = elevation(distance, height, speed, gravity);
        let seconds = distance / (speed * pitch.cos());
        let impact = speed * pitch.sin() * seconds - 0.5 * gravity * seconds * seconds;
        assert!((impact - height).abs() < 0.001);
        assert!(pitch > elevation(distance, height, speed, 0.0));
    }
}

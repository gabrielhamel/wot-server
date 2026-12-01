use super::{
    parameters::{BattleParameters, MAX_ARENA_SECONDS},
    vehicle::Shot,
};
use glam::Vec3;

pub(crate) struct FlightSegment {
    pub shot: Shot,
    pub distance: f32,
    pub started: f32,
    pub seconds: f32,
    launch_velocity: Vec3,
}

impl FlightSegment {
    pub fn contact_speed(&self, elapsed: f32) -> f32 {
        (self.launch_velocity - Vec3::Y * self.shot.ballistics.gravity * elapsed).length()
    }
}

impl Shot {
    pub fn flight_segments(
        self,
        parameters: &BattleParameters,
    ) -> impl Iterator<Item = FlightSegment> + use<> {
        let mut origin = self.origin;
        let mut velocity = self.direction * self.ballistics.speed;
        let acceleration = -Vec3::Y * self.ballistics.gravity;
        let mut travelled = 0.0;
        let mut elapsed = 0.0;
        let step_seconds = parameters.flight_step_seconds;
        (0..parameters.max_flight_segments).map_while(move |_| {
            let remaining = self.max_distance - travelled;
            let remaining_seconds = MAX_ARENA_SECONDS as f32 - elapsed;
            if remaining <= 0.0 || remaining_seconds <= 0.0 {
                return None;
            }
            let speed = velocity.length();
            let step = if self.ballistics.gravity > 0.0 {
                step_seconds
            } else {
                remaining / speed
            }
            .min(remaining_seconds);
            let displacement = (velocity + acceleration * (0.5 * step)) * step;
            let length = displacement.length();
            if length < 0.00001 {
                return None;
            }
            let distance = length.min(remaining);
            let seconds = step * (distance / length);
            let direction = displacement / length;
            let mut shot = self;
            shot.origin = origin;
            shot.direction = direction;
            shot.travelled += travelled;
            shot.max_distance = remaining;
            shot.ballistics.speed = speed;
            let segment = FlightSegment {
                shot,
                distance,
                started: elapsed,
                seconds,
                launch_velocity: velocity,
            };
            origin += direction * distance;
            velocity += acceleration * seconds;
            travelled += distance;
            elapsed += seconds;
            Some(segment)
        })
    }
}

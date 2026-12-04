use glam::Vec3;

use super::{parameters::BattleParameters, vehicle::Shot};

pub(crate) struct Flight {
    pub shot: Shot,
    velocity: Vec3,
    elapsed: f64,
    time_limit: f64,
}

pub(crate) struct FlightStep {
    pub shot: Shot,
    pub distance: f32,
    pub seconds: f32,
    velocity: Vec3,
}

impl Flight {
    pub fn new(shot: Shot, parameters: &BattleParameters) -> Self {
        let time_limit = if parameters.max_flight_segments == 0 {
            0.0
        } else if shot.ballistics.gravity > 0.0 {
            f64::from(parameters.flight_step_seconds) * parameters.max_flight_segments as f64
        } else {
            f64::INFINITY
        };
        Self {
            velocity: shot.direction * shot.ballistics.speed,
            shot,
            elapsed: 0.0,
            time_limit,
        }
    }

    pub fn step(&self, seconds: f32, parameters: &BattleParameters) -> Option<FlightStep> {
        let mut seconds = seconds.min((self.time_limit - self.elapsed) as f32);
        let acceleration = Vec3::NEG_Y * self.shot.ballistics.gravity;
        if self.shot.ballistics.gravity > 0.0 {
            seconds = seconds.min(parameters.flight_step_seconds);
        }
        if seconds <= 0.0
            || self.shot.max_distance <= 0.0
            || (self.velocity == Vec3::ZERO && acceleration == Vec3::ZERO)
        {
            return None;
        }
        let displacement = (self.velocity + acceleration * (0.5 * seconds)) * seconds;
        let length = displacement.length();
        if !length.is_finite() {
            return None;
        }
        let range_expired = length >= self.shot.max_distance;
        let direction = if length > 0.0 {
            displacement / length
        } else {
            self.shot.direction
        };
        let distance = length.min(self.shot.max_distance);
        if range_expired {
            seconds *= distance / length;
        }
        Some(FlightStep {
            shot: Shot {
                direction,
                ..self.shot
            },
            distance,
            seconds,
            velocity: self.velocity,
        })
    }

    pub fn advance(&mut self, step: &FlightStep, seconds: f32) {
        let seconds = seconds.clamp(0.0, step.seconds);
        let (displacement, distance) = step.displacement_at(seconds);
        self.velocity = step.velocity_at(seconds);
        self.elapsed += f64::from(seconds);
        self.shot.origin = step.shot.origin + displacement;
        self.shot.travelled = step.shot.travelled + distance;
        self.shot.max_distance = step.shot.max_distance - distance;
    }

    pub fn end_reason(&self) -> &'static str {
        if self.shot.max_distance <= 0.0 {
            "range_expired"
        } else if self.velocity == Vec3::ZERO && self.shot.ballistics.gravity == 0.0 {
            "stationary_projectile"
        } else {
            "flight_limit"
        }
    }

    pub fn ricocheted(&self) -> bool {
        self.shot.ricocheted
    }

    pub fn finished(&self) -> bool {
        self.shot.max_distance <= 0.0 || self.elapsed >= self.time_limit
    }
}

impl FlightStep {
    pub fn seconds_at(&self, distance: f32) -> f32 {
        self.seconds * (distance / self.distance).clamp(0.0, 1.0)
    }

    pub fn velocity_at(&self, seconds: f32) -> Vec3 {
        self.velocity + Vec3::NEG_Y * (self.shot.ballistics.gravity * seconds)
    }

    fn displacement_at(&self, seconds: f32) -> (Vec3, f32) {
        if seconds == self.seconds {
            return (self.shot.direction * self.distance, self.distance);
        }
        let displacement = (self.velocity
            + Vec3::NEG_Y * (0.5 * self.shot.ballistics.gravity * seconds))
            * seconds;
        (displacement, displacement.length().min(self.distance))
    }

    pub fn tracer_sample(&self, seconds: f32) -> Shot {
        let seconds = seconds.clamp(0.0, self.seconds);
        let velocity = self.velocity_at(seconds);
        let (displacement, distance) = self.displacement_at(seconds);
        Shot {
            origin: self.shot.origin + displacement,
            direction: velocity.try_normalize().unwrap_or(self.shot.direction),
            ballistics: wot_shared_kernel::ShellBallistics {
                speed: velocity.length(),
                ..self.shot.ballistics
            },
            max_distance: self.shot.max_distance - distance,
            travelled: self.shot.travelled + distance,
            ..self.shot
        }
    }

    pub fn impact_shot(&self, distance: f32) -> Shot {
        let velocity = self.velocity_at(self.seconds_at(distance));
        let direction = velocity.try_normalize().unwrap_or(self.shot.direction);
        Shot {
            origin: self.shot.origin + (self.shot.direction - direction) * distance,
            direction,
            ballistics: wot_shared_kernel::ShellBallistics {
                speed: velocity.length(),
                ..self.shot.ballistics
            },
            ..self.shot
        }
    }
}

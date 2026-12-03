use clap::{Args, value_parser};

use crate::domain::Settings;

#[derive(Args)]
#[command(next_help_heading = "Bot AI")]
pub(crate) struct SettingsArgs {
    /// Maximum distance from the nearest ally before regrouping, in metres.
    #[arg(long = "ally-distance-metres", default_value_t = 65.0, value_parser = nonnegative)]
    pub(crate) ally_distance: f32,
    /// Maximum distance in metres to pursue an enemy that cannot be engaged in place.
    #[arg(long = "pursuit-metres", default_value_t = 300.0, value_parser = nonnegative)]
    pub(crate) pursuit: f32,
    /// Minimum predicted penetration chance for choosing HE, from zero to one.
    #[arg(long, default_value_t = 0.8, value_parser = probability)]
    pub(crate) he_penetration_chance: f32,
    /// Obstacle lookahead in metres.
    #[arg(long = "probe-metres", default_value_t = 10.0, value_parser = nonnegative)]
    pub(crate) probe: f32,
    /// Maximum terrain grade as rise per metre.
    #[arg(long, default_value_t = 0.65, value_parser = nonnegative)]
    pub(crate) max_grade: f32,
    /// Arrival distance in metres for waypoints and last known enemy positions.
    #[arg(long = "waypoint-metres", default_value_t = 5.0, value_parser = nonnegative)]
    pub(crate) waypoint: f32,
    /// Time without movement before reversing, in 100 ms ticks.
    #[arg(long, default_value_t = 30, value_parser = value_parser!(u32).range(1..))]
    pub(crate) stuck_ticks: u32,
    /// Reverse attempt duration in 100 ms ticks.
    #[arg(long, default_value_t = 12)]
    pub(crate) reverse_ticks: u32,
    /// Time without pursuit progress before switching targets, in 100 ms ticks.
    #[arg(long, default_value_t = 200, value_parser = value_parser!(u32).range(1..))]
    pub(crate) focus_ticks: u32,
    /// Distance in metres that counts as progress.
    #[arg(long = "progress-metres", default_value_t = 1.0, value_parser = nonnegative)]
    pub(crate) progress: f32,
    /// Steering alignment tolerance in radians.
    #[arg(long = "steering-radians", default_value_t = 0.16, value_parser = nonnegative)]
    pub(crate) steering: f32,
    /// Gun alignment tolerance before firing, in radians.
    #[arg(long = "fire-alignment-radians", default_value_t = 0.004, value_parser = nonnegative)]
    pub(crate) alignment: f32,
    /// Maximum hull speed before firing, in metres per second.
    #[arg(long = "fire-speed-mps", default_value_t = 0.35, value_parser = nonnegative)]
    pub(crate) fire_speed: f32,
    /// Maximum hull turn rate before firing, in radians per second.
    #[arg(long = "fire-turn-radians-per-second", default_value_t = 0.08, value_parser = nonnegative)]
    pub(crate) fire_turn: f32,
}

impl From<SettingsArgs> for Settings {
    fn from(args: SettingsArgs) -> Self {
        Self {
            he_penetration_chance: args.he_penetration_chance,
            ally_distance: args.ally_distance,
            pursuit: args.pursuit,
            probe: args.probe,
            max_grade: args.max_grade,
            waypoint: args.waypoint,
            stuck_ticks: args.stuck_ticks,
            reverse_ticks: args.reverse_ticks,
            focus_ticks: args.focus_ticks,
            progress: args.progress,
            steering: args.steering,
            alignment: args.alignment,
            fire_speed: args.fire_speed,
            fire_turn: args.fire_turn,
        }
    }
}

fn probability(input: &str) -> Result<f32, &'static str> {
    let value = nonnegative(input)?;
    if value <= 1.0 {
        Ok(value)
    } else {
        Err("expected a probability between zero and one")
    }
}

fn nonnegative(input: &str) -> Result<f32, &'static str> {
    const ERROR: &str = "expected a finite nonnegative number";
    let value: f32 = input.parse().map_err(|_| ERROR)?;
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(ERROR)
    }
}

//! Identical causal motion features for playback and live seats.
pub const STEPS: usize = 10;
pub const WIDTH: usize = 9;
pub type Window = [[f32; WIDTH]; STEPS];

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub x: f32,
    pub z: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
}

impl Pose {
    pub fn displacement(self, other: Self) -> [f32; 2] {
        let (sin, cos) = self.yaw.sin_cos();
        let dx = other.x - self.x;
        let dz = other.z - self.z;
        [dx * sin + dz * cos, dx * cos - dz * sin]
    }
}

#[derive(Default)]
pub struct History {
    started: Option<u32>,
    last: Option<(u32, Pose)>,
    window: Window,
}

impl History {
    pub fn observe(&mut self, millis: u32, pose: Pose) -> Option<&Window> {
        if ![pose.x, pose.z, pose.yaw, pose.pitch, pose.roll]
            .into_iter()
            .all(f32::is_finite)
        {
            return None;
        }
        let elapsed = millis.checked_sub(*self.started.get_or_insert(millis))?;
        let mut frame = [
            0.,
            0.,
            0.,
            pose.pitch,
            pose.roll,
            pose.yaw.sin(),
            pose.yaw.cos(),
            1.,
            (1.0 - elapsed as f32 / 10000.).max(0.),
        ];
        if let Some((previous, before)) = self.last {
            let dt = millis.checked_sub(previous)?;
            if dt < 150 {
                return None;
            }
            if dt <= 350 {
                let [forward, right] = before.displacement(pose);
                let seconds = dt as f32 / 1000.;
                frame[0] = forward / (seconds * 20.);
                frame[1] = right / (seconds * 20.);
                frame[2] = (pose.yaw - before.yaw).sin() / seconds;
            } else {
                self.window = Window::default();
            }
        }
        if !frame.iter().all(|v| v.is_finite()) {
            return None;
        }
        self.window.rotate_left(1);
        *self.window.last_mut()? = frame;
        self.last = Some((millis, pose));
        Some(&self.window)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decision {
    pub throttle: u8,
    pub steering: u8,
    pub forward_metres: f32,
    pub right_metres: f32,
}

impl Decision {
    pub fn from_output(values: [f32; 8]) -> Option<Self> {
        let [
            neutral,
            forward,
            reverse,
            straight,
            left,
            right,
            ahead,
            across,
        ] = values;
        let choose = |zero, one, two| {
            if one > zero && one >= two {
                1
            } else if two > zero {
                2
            } else {
                0
            }
        };
        values.iter().all(|v| v.is_finite()).then_some(Self {
            throttle: choose(neutral, forward, reverse),
            steering: choose(straight, left, right),
            forward_metres: ahead * 30.,
            right_metres: across * 30.,
        })
    }
}

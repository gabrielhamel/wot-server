#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct DriveInput {
    pub throttle: Throttle,
    pub steering: Steering,
    pub speed: DriveSpeed,
    pub brake: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Throttle {
    #[default]
    Neutral,
    Forward,
    Reverse,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Steering {
    #[default]
    Straight,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DriveSpeed {
    #[default]
    Full,
    Half,
}

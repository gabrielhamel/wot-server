use super::{Fragment, ObstacleGeometry, ObstacleHit, SHELLS_PASS, VEHICLES_PASS};
use glam::Vec3;

/// Shapes intersected by a shell segment. An obstruction anywhere on the segment takes precedence.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ShotPath {
    #[default]
    Clear,
    Breakable(Vec<FragmentHit>),
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FragmentHit {
    /// Metres from the segment origin to the first face of this fragment.
    pub distance: f32,
    pub fragment: Fragment,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum VehiclePath {
    #[default]
    Clear,
    Breakable(FragmentHit),
    Blocked,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RayKind {
    Vehicle,
    Projectile,
    Sight,
}

impl RayKind {
    pub(super) fn pass_mask(self) -> u32 {
        match self {
            Self::Vehicle => VEHICLES_PASS,
            Self::Projectile => SHELLS_PASS,
            Self::Sight => SHELLS_PASS | VEHICLES_PASS,
        }
    }
}

impl FragmentHit {
    fn compare(&self, other: &Self) -> std::cmp::Ordering {
        self.distance
            .total_cmp(&other.distance)
            .then_with(|| self.fragment.object.cmp(&other.fragment.object))
            .then_with(|| self.fragment.part.cmp(&other.fragment.part))
    }
}

impl VehiclePath {
    pub(in crate::maps) fn add_fragment(&mut self, hit: FragmentHit) {
        if matches!(self, Self::Clear)
            || matches!(self, Self::Breakable(prior) if hit.compare(prior).is_lt())
        {
            *self = Self::Breakable(hit);
        }
    }
}

pub(super) trait RayHits {
    fn accepts_distance(&self, distance: f32, range: f32, _: RayKind) -> bool {
        distance <= self.limit(range)
    }
    fn limit(&self, range: f32) -> f32;
    fn record(&mut self, hit: ObstacleHit);
}

impl RayHits for Option<ObstacleHit> {
    fn accepts_distance(&self, distance: f32, range: f32, kind: RayKind) -> bool {
        if self.is_none() && kind == RayKind::Projectile {
            distance <= range
        } else {
            distance < self.limit(range)
        }
    }
    fn limit(&self, range: f32) -> f32 {
        self.map_or(range, |hit| hit.distance)
    }

    fn record(&mut self, hit: ObstacleHit) {
        *self = Some(hit);
    }
}

impl RayHits for VehiclePath {
    fn limit(&self, range: f32) -> f32 {
        if *self == Self::Blocked { 0.0 } else { range }
    }

    fn record(&mut self, hit: ObstacleHit) {
        if let Some(fragment) = hit.fragment {
            self.add_fragment(FragmentHit {
                distance: hit.distance,
                fragment,
            });
        } else {
            *self = Self::Blocked;
        }
    }
}

impl RayHits for ShotPath {
    fn limit(&self, range: f32) -> f32 {
        if matches!(self, Self::Blocked) {
            0.0
        } else {
            range
        }
    }

    fn record(&mut self, hit: ObstacleHit) {
        const MAX_FRAGMENTS_PER_SEGMENT: usize = 32;
        let Some(fragment) = hit.fragment else {
            *self = Self::Blocked;
            return;
        };
        let contact = FragmentHit {
            distance: hit.distance,
            fragment,
        };
        match self {
            Self::Clear => *self = Self::Breakable(vec![contact]),
            Self::Breakable(hits) => {
                if let Some(previous) = hits
                    .iter_mut()
                    .find(|earlier| earlier.fragment.same_part(fragment))
                {
                    if contact.distance < previous.distance {
                        *previous = contact;
                    }
                } else if hits.len() < MAX_FRAGMENTS_PER_SEGMENT {
                    hits.push(contact);
                } else {
                    *self = Self::Blocked;
                }
            }
            Self::Blocked => {}
        }
    }
}

impl ObstacleGeometry {
    pub(in crate::maps) fn shot_path(
        &self,
        start: Vec3,
        direction: Vec3,
        range: f32,
        destroyed: &impl Fn(Fragment) -> bool,
    ) -> ShotPath {
        let mut path = self.intersections(
            start,
            direction,
            range,
            RayKind::Projectile,
            destroyed,
            ShotPath::Clear,
        );
        if let ShotPath::Breakable(parts) = &mut path {
            parts.sort_unstable_by(FragmentHit::compare);
        }
        path
    }

    pub(in crate::maps) fn vehicle_path(
        &self,
        start: Vec3,
        direction: Vec3,
        range: f32,
        destroyed: &impl Fn(Fragment) -> bool,
    ) -> VehiclePath {
        self.intersections(
            start,
            direction,
            range,
            RayKind::Vehicle,
            destroyed,
            VehiclePath::Clear,
        )
    }
}

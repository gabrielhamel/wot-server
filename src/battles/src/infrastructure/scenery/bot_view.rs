use super::*;
use crate::application::bots::BotDestroyedFragment;

pub(super) struct RenderedFragment {
    id: BotDestroyedFragment,
    point: Vec3,
}

impl RenderedFragment {
    pub(super) fn new(native: u32, part: u32, point: Vec3) -> Self {
        Self {
            id: BotDestroyedFragment { native, part },
            point,
        }
    }
}

#[derive(Default)]
pub(in super::super) struct SceneryView {
    observed: HashSet<BotDestroyedFragment>,
    cursor: usize,
}

impl SceneryView {
    fn discover(
        &mut self,
        history: &[RenderedFragment],
        first_new: Option<usize>,
        visible: impl Fn(Vec3) -> bool,
    ) -> Vec<BotDestroyedFragment> {
        if history.is_empty() {
            return Vec::new();
        }
        const MAX_CHECKS_PER_FRAME: usize = 16;
        let start = first_new.unwrap_or(self.cursor).min(history.len());
        let count = if first_new.is_some() {
            history.len() - start
        } else {
            history.len().min(MAX_CHECKS_PER_FRAME)
        };
        let mut result = Vec::new();
        for part in history[start..].iter().chain(history.iter()).take(count) {
            if !self.observed.contains(&part.id) && visible(part.point) {
                self.observed.insert(part.id);
                result.push(part.id);
            }
        }
        if first_new.is_none() {
            self.cursor = (start + count) % history.len();
        }
        result
    }
}

impl Battle {
    pub(in super::super) fn visible_scenery(
        &self,
        viewer: &Participant,
        view: &mut SceneryView,
        first_new: Option<usize>,
    ) -> Vec<BotDestroyedFragment> {
        if !viewer.entered
            || !viewer.ready
            || viewer.observer
            || viewer.departed
            || viewer.tank.health <= 0
            || self.areas.rendered.len() == view.observed.len()
            || first_new == Some(self.areas.rendered.len())
        {
            return Vec::new();
        }
        let Some(geometry) = viewer
            .tank
            .spotting_state(
                viewer.vehicle.entity_id,
                viewer.team,
                false,
                false,
                Instant::now(),
            )
            .geometry
        else {
            return Vec::new();
        };
        let origin = geometry.ports[0];
        let draw_range = self.parameters.spotting_draw_metres;
        view.discover(&self.areas.rendered, first_new, |point| {
            let ray = point - origin;
            let distance = ray.length();
            if !distance.is_finite() || distance > draw_range {
                return false;
            }
            if distance <= f32::EPSILON {
                return true;
            }
            let direction = ray / distance;
            !self.ground.blocks_sight(origin, direction, distance)
                && !self.obstacles.blocks_sight(origin, direction, distance)
                && self.obstacles.foliage_cover(
                    &self.parameters,
                    viewer.tank.position,
                    None,
                    origin,
                    direction,
                    distance,
                ) == 0.0
        })
    }

    pub(in super::super) fn publish_visible_scenery(
        &self,
        viewer: &Participant,
        peer: &mut bots::BotPeer,
        tick: u32,
        first_new: Option<usize>,
    ) {
        let fragments = self.visible_scenery(viewer, &mut peer.scenery, first_new);
        if fragments.is_empty() {
            return;
        }
        peer.send_scenery(tick, fragments);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rechecks_unseen_native_breaks_in_bounded_batches_without_leaking_between_seats() {
        let history: Vec<_> = (0..35)
            .map(|native| RenderedFragment::new(native, 1, Vec3::X * native as f32))
            .collect();
        let mut left = wot_screenplay::Actor::named("Left scout").who_can(SceneryView::default());
        let mut right = wot_screenplay::Actor::named("Right scout").who_can(SceneryView::default());
        let left_visible = |point: Vec3| point.x < 17.0;
        let right_visible = |point: Vec3| point.x >= 20.0;
        assert_eq!(
            left.attempts_to(|left| left.discover(&history, None, left_visible))
                .len(),
            16
        );
        assert!(
            right
                .attempts_to(|right| right.discover(&history, None, right_visible))
                .is_empty()
        );
        assert_eq!(
            left.attempts_to(|left| left.discover(&history, None, left_visible)),
            [BotDestroyedFragment {
                native: 16,
                part: 1
            }]
        );
        let observed = right.attempts_to(|right| right.discover(&history, Some(16), right_visible));
        assert_eq!(observed.len(), 15);
        assert!(observed.iter().all(|id| id.native >= 20));
        assert!(
            right
                .attempts_to(|right| right.discover(&history, None, right_visible))
                .is_empty()
        );
        assert_eq!(
            left.attempts_to(|left| left.discover(&history, None, |point| point.x == 34.0)),
            [BotDestroyedFragment {
                native: 34,
                part: 1
            }]
        );
    }
}

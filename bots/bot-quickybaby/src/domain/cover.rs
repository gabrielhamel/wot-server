use glam::Vec3;
use wot_resources::maps::{
    FragmentHit,
    collision::{FIRST_MODULE, Fragment},
};
use wot_shared_kernel::{MAX_OBSTACLES_PIERCED, shell_value_at_distance};

use super::{Scene, ShellRange, ShotPath, artillery};

/// Ordered intact parts along a single shell's arc. A part crossing two arc
/// segments and parts removed by its destruction cascade count only once.
#[derive(Default)]
pub(super) struct Cover {
    hits: Vec<FragmentHit>,
}

pub(super) enum Effect {
    Clear,
    Pierced { damage_hp: u64 },
    Stopped { damage_hp: u64 },
}

impl Cover {
    pub fn along(
        scene: &Scene<'_>,
        muzzle: Vec3,
        target: Vec3,
        shell: &ShellRange,
        direction: Vec3,
    ) -> Option<Self> {
        let mut cover = Self::default();
        let mut distance = 0.0;
        artillery::clear_path(
            |from, to| {
                match scene.shot_path(from, to) {
                    ShotPath::Blocked => return false,
                    ShotPath::Clear => {}
                    ShotPath::Breakable(hits) => {
                        for mut hit in hits {
                            if cover.hits.len() > usize::from(MAX_OBSTACLES_PIERCED) {
                                break;
                            }
                            if cover
                                .hits
                                .iter()
                                .any(|earlier| removes(earlier.fragment, hit.fragment))
                            {
                                continue;
                            }
                            hit.distance += distance;
                            cover.hits.push(hit);
                        }
                    }
                }
                distance += from.distance(to);
                true
            },
            muzzle,
            target,
            shell,
            direction,
        )
        .then_some(cover)
    }

    pub fn count(&self) -> u8 {
        self.hits.len() as u8
    }

    pub fn effect(&self, shell: &ShellRange) -> Effect {
        if self.hits.is_empty() {
            return Effect::Clear;
        }
        let mut damage_hp = 0;
        for (index, hit) in self.hits.iter().enumerate() {
            damage_hp += u64::from(shell.obstacle_damage_hp.min(hit.fragment.health));
            let penetration = shell_value_at_distance(shell.penetration_mm, hit.distance);
            let accumulated_loss = shell.obstacle_penetration_loss_mm * (index + 1) as f32;
            let passes = shell.obstacle_penetration
                && index < usize::from(MAX_OBSTACLES_PIERCED)
                && hit.fragment.health as f32 <= shell.max_obstacle_health_hp
                && shell.obstacle_damage_hp >= hit.fragment.health
                && penetration > accumulated_loss;
            if !passes {
                return Effect::Stopped { damage_hp };
            }
        }
        Effect::Pierced { damage_hp }
    }
}

fn removes(earlier: Fragment, other: Fragment) -> bool {
    earlier.object == other.object
        && (earlier.part == other.part
            || other
                .part
                .checked_sub(FIRST_MODULE)
                .and_then(|bit| 1u32.checked_shl(bit))
                .is_some_and(|mask| earlier.cascade & mask != 0))
}

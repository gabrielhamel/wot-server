use std::collections::HashMap;

use glam::Vec3Swizzles;

use super::{Contact, Pose, Poses, State, Vec2};

#[derive(Default)]
pub(crate) struct TeamView {
    pub members: usize,
    pub sightings: HashMap<u32, usize>,
    pub targets: HashMap<u32, usize>,
}

pub(super) struct KnownVehicle<'a> {
    pub entity: u32,
    pub health: i32,
    pub position: Vec2,
    pub visible: Option<(&'a Pose, &'a Contact)>,
}

impl State {
    pub(crate) fn active_team(&self, vehicle: u32) -> Option<u32> {
        self.roster
            .iter()
            .find(|row| row.vehicle == vehicle && row.ready && !row.observer && !row.destroyed)
            .map(|row| row.team)
    }

    pub(super) fn destroyed(&self, vehicle: u32) -> bool {
        self.roster
            .iter()
            .any(|row| row.vehicle == vehicle && row.destroyed)
            || self
                .visible
                .iter()
                .any(|c| c.vehicle == vehicle && c.health <= 0)
            || self
                .minimap
                .iter()
                .any(|c| c.vehicle == vehicle && c.health <= 0)
    }

    pub(crate) fn has_live_contact(&self, vehicle: u32) -> bool {
        self.visible
            .iter()
            .any(|c| c.vehicle == vehicle && c.health > 0)
            || self
                .minimap
                .iter()
                .any(|c| c.vehicle == vehicle && c.health > 0)
    }

    fn known_vehicle<'a>(&'a self, poses: &'a Poses, entity: u32) -> Option<KnownVehicle<'a>> {
        if let Some(contact) = self.visible.iter().find(|c| c.vehicle == entity) {
            if contact.health <= 0 {
                return None;
            }
            let pose = poses.visible.iter().find(|p| p.vehicle == entity)?;
            return Some(KnownVehicle {
                entity,
                health: contact.health,
                position: pose.position?.xz(),
                visible: Some((pose, contact)),
            });
        }
        let contact = self
            .minimap
            .iter()
            .find(|c| c.vehicle == entity && c.health > 0)?;
        Some(KnownVehicle {
            entity,
            health: contact.health,
            position: contact.position,
            visible: None,
        })
    }

    pub(super) fn targets<'a>(
        &'a self,
        poses: &'a Poses,
        team: u32,
        own_target: Option<u32>,
    ) -> Vec<KnownVehicle<'a>> {
        let mut targets: Vec<_> = self
            .roster
            .iter()
            .filter(|row| row.team != team && row.ready && !row.observer && !row.destroyed)
            .filter_map(|row| self.known_vehicle(poses, row.vehicle))
            .collect();
        targets.sort_unstable_by_key(|target| {
            let peers = poses
                .teammates
                .sightings
                .get(&target.entity)
                .copied()
                .unwrap_or(0);
            let observers = peers + usize::from(target.visible.is_some());
            let focused = poses
                .teammates
                .targets
                .get(&target.entity)
                .copied()
                .unwrap_or(0)
                + usize::from(own_target == Some(target.entity));
            (
                target.health,
                std::cmp::Reverse(observers),
                std::cmp::Reverse(focused),
                target.entity,
            )
        });
        targets
    }

    pub(super) fn nearest_ally(
        &self,
        poses: &Poses,
        team: u32,
        own: u32,
        position: Vec2,
    ) -> Option<Vec2> {
        self.roster
            .iter()
            .filter(|row| {
                row.vehicle != own
                    && row.team == team
                    && row.ready
                    && !row.observer
                    && !row.destroyed
            })
            .filter(|row| !self.destroyed(row.vehicle))
            .filter_map(|row| {
                let point = self.known_vehicle(poses, row.vehicle)?.position;
                Some((position.distance_squared(point), row.vehicle, point))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, _, point)| point)
    }
}

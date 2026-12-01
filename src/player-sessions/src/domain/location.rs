#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionLocation<Entity> {
    AwaitingGarage,
    PreparingGarage,
    LoadingGarage(Entity),
    SynchronizedGarage(Entity),
    Arena,
}

impl<Entity: Copy + PartialEq> SessionLocation<Entity> {
    pub fn garage_entity(self) -> Option<Entity> {
        match self {
            Self::LoadingGarage(entity) | Self::SynchronizedGarage(entity) => Some(entity),
            _ => None,
        }
    }

    pub fn synchronized_entity(self) -> Option<Entity> {
        match self {
            Self::SynchronizedGarage(entity) => Some(entity),
            _ => None,
        }
    }

    pub fn synchronize(&mut self, entity: Entity) -> bool {
        if *self == Self::LoadingGarage(entity) {
            *self = Self::SynchronizedGarage(entity);
            true
        } else {
            false
        }
    }
}

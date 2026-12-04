use wot_shared_kernel::ShellEffects;

#[derive(Clone, Copy)]
pub(crate) enum DamageSource {
    Shot(ShellEffects),
    Fire,
    Ramming,
}

#[derive(Clone, Copy)]
pub(crate) struct DamageFeedback {
    pub other_vehicle: u32,
    pub amount: u16,
    pub count: u16,
    pub received: bool,
    pub source: DamageSource,
}

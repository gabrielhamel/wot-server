/// Equipment installed on a tank when it enters an arena. Zero denotes an empty slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BattleFittings {
    pub chassis: Option<i32>,
    pub turret: Option<i32>,
    pub gun: Option<i32>,
    pub engine: Option<i32>,
    pub fuel_tank: Option<i32>,
    pub radio: Option<i32>,
    pub equipment: Vec<i32>,
    pub consumables: Vec<i32>,
    pub directive: Option<i32>,
}

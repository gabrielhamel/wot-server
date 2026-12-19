#![forbid(unsafe_code)]

//! A single native Mercury participant per client session. Events are local
//! observations derived from received packets. No controller protocol is used.
mod application;
mod domain;
mod infrastructure;
mod loadout;
mod native;
mod nrl;

pub use native::{MethodCall, NativeBundle, NativeElement, NativeProperty, Value};
pub use nrl::{NrlChange, NrlEvent};

pub use application::{Client, Login};
pub use domain::*;

#[cfg(test)]
mod tests {
    use super::*;
    use wot_resources::ResourceBundle;
    use wot_screenplay::Actor;

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn all_native_commands_match_the_bundle() {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let participant = Actor::named("Driver").who_can(Client::load);
        participant.reads(&resources).unwrap();
    }
}

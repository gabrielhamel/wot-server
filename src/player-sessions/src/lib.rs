#![forbid(unsafe_code)]

//! Player admission, garage sessions and delivery of player updates.
//!
//! ```compile_fail,E0603
//! use wot_player_sessions::infrastructure::gateway;
//! ```

mod application;
mod domain;
mod infrastructure;
use application::{GrantDelivery, GrantRequestError, PlayerGrants};
pub use infrastructure::{BindBattles, Gateway, GatewayAccounts, GatewayConfig};

#[cfg(feature = "integration-test-support")]
#[doc(hidden)]
pub mod test_support {
    pub use crate::application::grants::GrantRequest;
    use std::{
        collections::HashSet,
        sync::{Arc, Mutex},
    };

    #[derive(Clone, Default)]
    pub struct HandoffDisconnects(Arc<Mutex<HashSet<i64>>>);

    impl HandoffDisconnects {
        pub fn disconnect_next(&self, account_id: i64) {
            self.0.lock().unwrap().insert(account_id);
        }

        pub(crate) fn take(&self, account_id: i64) -> bool {
            self.0.lock().unwrap().remove(&account_id)
        }
    }

    pub fn grant_channel() -> (
        super::PlayerGrants,
        tokio::sync::mpsc::Receiver<GrantRequest>,
    ) {
        super::PlayerGrants::channel()
    }
}

pub mod contract;

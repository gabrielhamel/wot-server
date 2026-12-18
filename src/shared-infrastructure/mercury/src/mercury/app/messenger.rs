//! Native messenger arguments shared by Account and Avatar proxies.

use super::entity::Bytes;
use crate::script_dict;

script_dict! {
    #[derive(Debug, Clone, Default)]
    pub struct MessengerArgs {
        pub int32Arg1: i32,
        pub int64Arg1: i64,
        pub floatArg1: f64,
        pub strArg1: Bytes,
        pub strArg2: Bytes,
        pub int8Arg1: i8,
    }
}

pub mod commands;
pub mod custom;
pub mod parser;

pub use commands::{
    Command, CommandError, FRAME_TERMINATOR, FunctioningMode, MAX_CURRENT_AMPS, MIN_CURRENT_AMPS,
};
pub use parser::{ProtocolEvent, parse_line};

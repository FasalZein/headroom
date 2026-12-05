//! Headroom Provider modules behind the core Provider trait, the shared sign-in flows and the
//! direct HTTPS transport.

pub mod codex;
pub mod copilot;
pub mod cursor;
pub mod device_code;
pub mod direct;
mod jwt;

pub use codex::CodexProvider;
pub use copilot::CopilotProvider;
pub use cursor::CursorProvider;
pub use direct::DirectTransport;

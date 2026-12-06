//! Headroom Provider modules behind the core Provider trait, the shared sign-in flows and the
//! direct HTTPS transport.

pub mod api_key;
pub mod claude;
pub mod codex;
pub mod codex_sign_in;
pub mod copilot;
pub mod cursor;
pub mod device_code;
pub mod direct;
pub mod grok;
mod jwt;
pub mod oauth;
pub mod ollama;
pub mod openrouter;
pub mod zai;

pub use claude::ClaudeProvider;
pub use codex::CodexProvider;
pub use copilot::CopilotProvider;
pub use cursor::CursorProvider;
pub use direct::DirectTransport;
pub use grok::GrokProvider;
pub use ollama::OllamaProvider;
pub use openrouter::OpenRouterProvider;
pub use zai::ZaiProvider;

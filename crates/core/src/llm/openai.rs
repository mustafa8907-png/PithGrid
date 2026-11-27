//! Backwards-compatible path for the OpenAI adapter.
//!
//! The implementation lives in [`crate::providers::openai`] alongside the
//! other native adapters; this module keeps older imports working.

pub use crate::providers::openai::{OpenAiConfig, OpenAiProvider};

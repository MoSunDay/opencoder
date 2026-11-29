//! `/config` and `/model` modals for the TUI.
//!
//! - Both open on the same Act/Plan scope selector ([`mode_select`]); Shared
//!   is the config-file inheritance base, never a menu scope.
//! - `/config` — per-mode generation-parameter form (reasoning, interleave,
//!   max_tokens, context_limit, cache_salt). No model/base_url/api_key — those
//!   live in `/model`.
//! - `/model` — provider CRUD: list (select/edit/add/delete) and add/edit form
//!   (name, model_id, base_url, api_key, custom headers).
//!
//! The top-level dispatch is in [`state`]: `handle_model_key` routes to the
//! per-mode handler. Each mode takes ownership of its form, mutates it, and
//! returns `(ModelOutcome, Option<ModelMenu>)`. Rendering dispatch is in
//! [`view`]. The menus own no I/O — they return a JSON merge-patch and the
//! caller (`app.rs`) persists it via `Config::save`.

pub mod env;
pub mod env_view;
pub mod headers;
pub mod list;
pub mod mode_config_form;
pub mod mode_config_view;
pub mod mode_select;
pub mod patch;
pub mod provider_form;
pub mod reasoning;
pub mod state;
pub mod view;

pub use env::EnvMenu;
pub use headers::HeadersEditor;
pub use list::{ProviderEntry, ProviderList};
pub use mode_config_form::{ModeConfigForm, ModeField};
pub use mode_select::{ModeMenuKind, ModeSelection, SaveTargetInfo};
pub use patch::ProviderPatch;
pub use provider_form::{ProviderField, ProviderForm};
pub use reasoning::Reasoning;
pub use state::{handle_model_key, mask_key, ModelMenu, ModelOutcome};
pub use view::render_model_popup;

#[cfg(test)]
mod tests;

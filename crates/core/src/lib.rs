//! TagRex core.
//!
//! Module boundaries follow `docs/architecture.md` in the repository root.
//! The one invariant everything else follows from: **no module writes tags or
//! renames files directly** — every operation is compiled into a
//! [`plan::ChangePlan`], previewed, applied through [`plan::Executor`], and
//! journaled for rollback.

mod audio;
pub mod cover;
pub mod export;
pub mod journal;
pub mod mask;
pub mod matching;
mod matroska;
pub mod model;
pub mod pairing;
pub mod plan;
pub mod provider;
mod room;
pub mod scanner;
mod second_tag;
pub mod transform;

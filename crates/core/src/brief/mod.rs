//! Port of `ai-brief`: decomposing a brief into tasks for human review.

pub mod criteria;
pub mod decompose;
pub mod extract;
pub mod graph;
pub mod launch;
pub mod lint;
pub mod prompt;
pub mod stamp;
pub(crate) mod text;

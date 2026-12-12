//! Local dubbing, quality checks and chapter planning, independent of HTTP.
mod casting;
mod chapter;
pub use casting::{Cast, CastRequest, Outcome, Session, assess, id, new_take, now};
pub use chapter::{ChapterPlan, ChapterRequest};

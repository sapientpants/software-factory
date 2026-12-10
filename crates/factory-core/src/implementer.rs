//! What an implementer session is given and what it returns (SPEC 10.4,
//! 10.5), as pure functions: the role prompt, the system prompt with the
//! instruction set, the prompt with the task block and the handoff block,
//! the feedback that the host writes for the next session, and the result
//! with its schema.
//!
//! The results of the planner, the reviewer and the test author are not
//! here: each arrives with its role (22).

mod feedback;
mod prompt;
mod result;

pub use crate::input::{FeedbackFile, Handoff};
pub use feedback::{
    CheckFeedback, Deadline, Exit, Feedback, GateFeedback, Limit, LineComment, ReviewFeedback,
    Split, TAIL_LINES,
};
pub use prompt::{BUILT_IN_ROLE_PROMPT, PROMPT_PATH, prompt, role_prompt, system_prompt};
pub use result::{
    CriterionResult, CriterionState, FollowUp, ImplementerResult, ResultError, Status,
    check_result, result_schema,
};

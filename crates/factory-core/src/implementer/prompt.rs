//! The input of an implementer session (SPEC 10.4): its role prompt, and
//! the system prompt and the prompt that [`crate::input`] lays out for the
//! role of the implementer (AG-23).

use crate::input::{Handoff, Input};
use crate::instructions::InstructionSet;
use crate::issue::Criterion;
use crate::role::Role;
use crate::snapshot::Snapshot;

/// The path of the implementer's role prompt at the policy commit, which
/// takes the place of the built-in one where the policy has it (10.4).
pub const PROMPT_PATH: &str = ".factory/prompts/implement.md";

/// The built-in role prompt of the implementer, which says what AG-21 asks
/// of it. Onboarding writes this text to [`PROMPT_PATH`] (20.1).
pub const BUILT_IN_ROLE_PROMPT: &str = include_str!("../../prompts/implement.md");

/// The role prompt: the prompt file of the policy commit, where the policy
/// has one, and the built-in one otherwise (10.4).
#[must_use]
pub fn role_prompt(policy_file: Option<&str>) -> &str {
    policy_file.unwrap_or(BUILT_IN_ROLE_PROMPT)
}

/// The system prompt file of an implementer session: the role prompt, then
/// each file of the instruction set in the order of the set (10.4, AG-2a).
/// It is a function of the policy commit alone, so it is byte-stable for a
/// stage and a policy version.
#[must_use]
pub fn system_prompt(role_prompt: &str, instructions: &InstructionSet) -> String {
    crate::input::system_prompt(Role::Implementer, role_prompt, instructions)
}

/// The prompt of an implementer session: the task block with the snapshot,
/// the handoff block and the close-out protocol, which names the ids of the
/// criteria that the host read from the snapshot (10.4, 10.5).
#[must_use]
pub fn prompt(snapshot: &Snapshot, criteria: &[Criterion<'_>], handoff: &Handoff<'_>) -> String {
    let instructions = InstructionSet {
        files: Vec::new(),
        left_out: Vec::new(),
        unclosed_comments: Vec::new(),
    };
    Input {
        role: Role::Implementer,
        role_prompt: "",
        instructions: &instructions,
        snapshot,
        criteria,
        handoff: *handoff,
    }
    .prompt()
}

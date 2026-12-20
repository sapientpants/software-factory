//! The policy of version 1 (SPEC 16.2, CFG-2, CFG-7): the example of 16.2,
//! the policy of the table of BOOT-6, what a key left out holds, and each
//! case that makes a policy invalid, with the key that the error names.

use factory_core::policy::{
    EcosystemName, MergeStrategy, PlanStage, Policy, PolicyError, UpdateWhenBehind, json_schema,
};

/// The example of 16.2, read from the specification itself so that the two
/// cannot drift apart.
fn spec_example() -> Option<&'static str> {
    let spec = include_str!("../../../SPEC.md");
    let (_, section) = spec.split_once("\n### 16.2 ")?;
    let (_, block) = section.split_once("```toml\n")?;
    let (toml, _) = block.split_once("```")?;
    Some(toml)
}

/// The policy of the table of BOOT-6.
const BOOT_6: &str = include_str!("fixtures/policy-boot-6.toml");

fn patterns(list: &[factory_core::path_pattern::PathPattern]) -> Vec<&str> {
    list.iter().map(|pattern| pattern.as_str()).collect()
}

#[test]
fn the_example_of_16_2_parses_with_its_values() {
    let policy = Policy::parse(
        spec_example()
            .expect("16.2 holds the example as a TOML block")
            .as_bytes(),
    )
    .expect("the example is valid");

    assert_eq!(policy.ecosystem, EcosystemName::Rust);
    assert_eq!(policy.stages.plan, Some(PlanStage::Auto));
    assert_eq!(policy.stages.author_tests, Some(false));
    assert_eq!(policy.stages.review, Some(true));

    fn model(model: &Option<factory_core::policy::Model>) -> Option<(&str, &str)> {
        model
            .as_ref()
            .map(|model| (model.id.as_str(), model.effort.as_str()))
    }
    assert_eq!(
        model(&policy.models.plan),
        Some(("claude-opus-5-5", "high"))
    );
    assert_eq!(
        model(&policy.models.implement),
        Some(("claude-opus-5-5", "medium"))
    );
    assert_eq!(
        model(&policy.models.review),
        Some(("claude-sonnet-5-5", "high"))
    );

    assert_eq!(policy.limits.plan_rounds.get(), 2);
    assert_eq!(policy.limits.verify_rounds.get(), 3);
    assert_eq!(policy.limits.ci_rounds.get(), 2);
    assert_eq!(policy.limits.review_rounds.get(), 2);
    assert_eq!(policy.limits.max_changed_lines.get(), 600);
    assert_eq!(policy.limits.tool_call_timeout_secs.get(), 1800);
    assert_eq!(policy.limits.slots.map(|slots| slots.get()), Some(2));
    assert_eq!(policy.limits.review_queue.map(|queue| queue.get()), Some(3));

    assert_eq!(policy.setup.commands.len(), 1);
    assert_eq!(policy.setup.timeout_secs.get(), 600);
    assert_eq!(policy.verify.commands.len(), 3);
    assert_eq!(policy.verify.timeout_secs.get(), 1800);

    assert_eq!(policy.tools.len(), 1);
    assert_eq!(policy.tools[0].version(), "0.9.105");

    assert_eq!(policy.ci.timeout_secs.get(), 3600);
    assert!(policy.ci.extra_required_checks.is_empty());
    assert_eq!(policy.merge.strategy, MergeStrategy::FactorySerial);
    assert_eq!(
        policy.merge.update_when_behind,
        UpdateWhenBehind::OnConflict
    );
    assert_eq!(patterns(&policy.instructions.directories), ["/docs/**"]);
    assert_eq!(patterns(&policy.paths.protected_extra), ["migrations/**"]);
    assert_eq!(patterns(&policy.paths.generated), ["**/*.snap"]);
    assert_eq!(policy.paths.lockfiles.len(), 1);
}

#[test]
fn the_policy_of_boot_6_parses_and_leaves_the_rest_to_the_defaults() {
    let policy = Policy::parse(BOOT_6.as_bytes()).expect("the policy of BOOT-6 is valid");

    assert_eq!(policy.ecosystem, EcosystemName::Rust);
    let implement = policy.models.implement.as_ref().expect("a model");
    assert_eq!(
        (implement.id.as_str(), implement.effort.as_str()),
        ("claude-opus-5-5", "medium")
    );
    assert_eq!(policy.setup.commands.len(), 1);
    assert_eq!(policy.verify.commands.len(), 4, "the four commands of 11.2");
    let tools: Vec<String> = policy.tools.iter().map(ToString::to_string).collect();
    assert_eq!(tools.len(), 6);
    assert!(tools.contains(&"typos 1.52.2".to_owned()), "{tools:?}");
    assert_eq!(policy.merge.strategy, MergeStrategy::Human);
    assert_eq!(patterns(&policy.instructions.directories), ["/GLOSSARY.md"]);
    assert_eq!(
        policy.paths.protected_extra.len(),
        19,
        "the patterns of BOOT-4"
    );
    assert_eq!(patterns(&policy.paths.lockfiles).len(), 1);
    assert!(policy.paths.lockfiles[0].as_str().starts_with('/'));

    // What the policy leaves out (BOOT-6).
    assert_eq!(policy.stages.plan, None);
    assert_eq!(policy.stages.author_tests, None);
    assert_eq!(policy.stages.review, None);
    assert_eq!(policy.models.plan, None);
    assert_eq!(policy.models.review, None);
    assert_eq!(policy.limits.verify_rounds.get(), 3);
    assert_eq!(policy.limits.max_changed_lines.get(), 600);
    assert_eq!(policy.limits.tool_call_timeout_secs.get(), 1800);
    // The operator's limits of 8.3 hold (CFG-1).
    assert_eq!(policy.limits.slots, None);
    assert_eq!(policy.limits.review_queue, None);
    assert_eq!(policy.setup.timeout_secs.get(), 600);
    assert_eq!(policy.verify.timeout_secs.get(), 1800);
    assert_eq!(policy.ci.timeout_secs.get(), 3600);
    assert!(policy.ci.extra_required_checks.is_empty());
    assert_eq!(
        policy.merge.update_when_behind,
        UpdateWhenBehind::OnConflict
    );
    assert!(policy.paths.generated.is_empty());
}

/// The keys that a policy may not leave out, and nothing else (16.2).
const MINIMAL: &str =
    "schema_version = 1\necosystem = \"rust\"\n[verify]\ncommands = [\"make test\"]\n";

#[test]
fn a_key_left_out_gets_what_the_table_of_16_2_says() {
    let policy = Policy::parse(MINIMAL.as_bytes()).expect("the minimal policy is valid");

    assert_eq!(policy.verify.commands, ["make test"]);
    assert_eq!(policy.stages.plan, None);
    assert_eq!(policy.stages.author_tests, None);
    assert_eq!(policy.stages.review, None);
    assert_eq!(policy.models.plan, None);
    assert_eq!(policy.models.implement, None);
    assert_eq!(policy.models.review, None);
    // The round caps of 7.3, the size budget of 11.3 and the deadlines of 8.2.
    assert_eq!(policy.limits.plan_rounds.get(), 2);
    assert_eq!(policy.limits.verify_rounds.get(), 3);
    assert_eq!(policy.limits.ci_rounds.get(), 2);
    assert_eq!(policy.limits.review_rounds.get(), 2);
    assert_eq!(policy.limits.max_changed_lines.get(), 600);
    assert_eq!(policy.limits.tool_call_timeout_secs.get(), 1800);
    // The operator's limits of 8.3 hold (CFG-1).
    assert_eq!(policy.limits.slots, None);
    assert_eq!(policy.limits.review_queue, None);
    assert!(policy.setup.commands.is_empty());
    assert_eq!(policy.setup.timeout_secs.get(), 600);
    assert_eq!(policy.verify.timeout_secs.get(), 1800);
    assert!(policy.tools.is_empty());
    assert_eq!(policy.ci.timeout_secs.get(), 3600);
    assert!(policy.ci.extra_required_checks.is_empty());
    assert_eq!(policy.merge.strategy, MergeStrategy::FactorySerial);
    assert_eq!(
        policy.merge.update_when_behind,
        UpdateWhenBehind::OnConflict
    );
    assert_eq!(patterns(&policy.instructions.directories), ["/docs/**"]);
    assert!(policy.paths.protected_extra.is_empty());
    assert!(policy.paths.generated.is_empty());
    assert!(policy.paths.lockfiles.is_empty());
}

#[test]
fn the_values_that_a_key_may_take() {
    let file = format!(
        "{MINIMAL}[stages]\nplan = false\nauthor_tests = true\nreview = false\n\
         [models]\nimplement = {{ id = \"m\", effort = \"low\" }}\n\
         plan = {{ id = \"m\", effort = \"xhigh\" }}\nreview = {{ id = \"m\", effort = \"max\" }}\n\
         [merge]\nupdate_when_behind = \"always\"\n\
         [ci]\nextra_required_checks = [{{ name = \"check\", app_id = 15368 }}]\n\
         [instructions]\ndirectories = []\n"
    );
    let policy = Policy::parse(file.as_bytes()).expect("valid");
    assert_eq!(policy.stages.plan, Some(PlanStage::Off));
    assert_eq!(policy.stages.author_tests, Some(true));
    assert_eq!(policy.stages.review, Some(false));
    fn effort(model: &Option<factory_core::policy::Model>) -> Option<&str> {
        model.as_ref().map(|m| m.effort.as_str())
    }
    assert_eq!(effort(&policy.models.implement), Some("low"));
    assert_eq!(effort(&policy.models.plan), Some("xhigh"));
    assert_eq!(effort(&policy.models.review), Some("max"));
    assert_eq!(policy.merge.update_when_behind, UpdateWhenBehind::Always);
    assert_eq!(policy.ci.extra_required_checks.len(), 1);
    assert_eq!(policy.ci.extra_required_checks[0].name, "check");
    assert_eq!(policy.ci.extra_required_checks[0].app_id, 15368);
    assert!(
        policy.instructions.directories.is_empty(),
        "an empty list admits no file beside AGENTS.md"
    );
}

#[test]
fn the_check_tools_come_in_order_of_name() {
    let file = format!("{MINIMAL}[tools]\ntypos = \"1.52.2\"\nab = \"2\"\nm-1 = \"v0+x\"\n");
    let policy = Policy::parse(file.as_bytes()).expect("valid");
    let tools: Vec<String> = policy.tools.iter().map(ToString::to_string).collect();
    assert_eq!(tools, ["ab 2", "m-1 v0+x", "typos 1.52.2"]);
}

#[test]
fn a_pattern_is_read_by_the_grammar_of_val_5c() {
    let file = format!("{MINIMAL}[paths]\ngenerated = [\"**/*.snap\"]\n");
    let policy = Policy::parse(file.as_bytes()).expect("valid");
    assert!(policy.paths.generated[0].matches("a.snap"));
    assert!(policy.paths.generated[0].matches("x/y/A.SNAP"));
}

/// A policy that holds `MINIMAL` and then `rest`.
fn with(rest: &str) -> String {
    format!("{MINIMAL}{rest}")
}

/// A policy that holds `MINIMAL` with `keys` at its top level.
fn top(keys: &str) -> String {
    MINIMAL.replace("[verify]", &format!("{keys}[verify]"))
}

/// Each case that makes a policy invalid (CFG-2, CFG-7, VAL-5c, WS-7a): the
/// policy, the key that the error names and a part of what it says is wrong.
fn invalid_cases() -> Vec<(&'static str, String, &'static str, &'static str)> {
    const MISSING: &str = "is missing";
    const UNKNOWN: &str = "is no key of version 1 of the policy";
    const LIMIT: &str = "expected a whole number greater than zero";
    const UNREADABLE: &str = "cannot be read";
    vec![
        // CFG-2: the version.
        (
            "no version",
            MINIMAL.replace("schema_version = 1\n", ""),
            "schema_version",
            MISSING,
        ),
        (
            "version 2",
            MINIMAL.replace("= 1", "= 2"),
            "schema_version",
            "is 2, a version that this build does not know",
        ),
        (
            "version as a string",
            MINIMAL.replace("= 1", "= \"1\""),
            "schema_version",
            "is not a whole number",
        ),
        (
            "version 2 with a key of its own",
            "schema_version = 2\nlater = true\n".into(),
            "schema_version",
            "is 2",
        ),
        // CFG-2: unknown keys, at each depth.
        (
            "unknown top-level key",
            top("later = 1\n"),
            "later",
            UNKNOWN,
        ),
        (
            "unknown table",
            with("[budgets]\nissue_usd = 1\n"),
            "budgets",
            UNKNOWN,
        ),
        (
            "unknown stage",
            with("[stages]\ncapture = false\n"),
            "stages.capture",
            UNKNOWN,
        ),
        (
            "a model for a stage without one",
            with("[models]\nauthor_tests = { id = \"m\", effort = \"low\" }\n"),
            "models.author_tests",
            UNKNOWN,
        ),
        (
            "unknown key of a model",
            with("[models]\nimplement = { id = \"m\", effort = \"low\", turns = 9 }\n"),
            "models.implement.turns",
            UNKNOWN,
        ),
        (
            "a session limit, which is operator configuration (CFG-5)",
            with("[limits]\nturns = 100\n"),
            "limits.turns",
            UNKNOWN,
        ),
        (
            "the session table of the operator configuration",
            with("[limits.session]\nturns = 100\n"),
            "limits.session",
            UNKNOWN,
        ),
        (
            "unknown key of setup",
            with("[setup]\nenv = []\n"),
            "setup.env",
            UNKNOWN,
        ),
        (
            "unknown key beside the verify commands",
            MINIMAL.replace("commands", "retries = 1\ncommands"),
            "verify.retries",
            UNKNOWN,
        ),
        (
            "unknown key of ci",
            with("[ci]\nrequired_checks = []\n"),
            "ci.required_checks",
            UNKNOWN,
        ),
        (
            "unknown key of merge",
            with("[merge]\nsquash = true\n"),
            "merge.squash",
            UNKNOWN,
        ),
        (
            "unknown key of instructions",
            with("[instructions]\nfiles = []\n"),
            "instructions.files",
            UNKNOWN,
        ),
        (
            "unknown list of paths",
            with("[paths]\ndeny = []\n"),
            "paths.deny",
            UNKNOWN,
        ),
        (
            "unknown key of an extra required check",
            with("[ci]\nextra_required_checks = [{ name = \"c\", app_id = 1, kind = \"x\" }]\n"),
            "ci.extra_required_checks[0].kind",
            UNKNOWN,
        ),
        // CFG-7: the keys that a policy may not leave out.
        (
            "no ecosystem",
            MINIMAL.replace("ecosystem = \"rust\"\n", ""),
            "ecosystem",
            MISSING,
        ),
        (
            "no verify table",
            MINIMAL.replace("[verify]\ncommands = [\"make test\"]\n", ""),
            "verify",
            MISSING,
        ),
        (
            "no verify commands",
            MINIMAL.replace("commands = [\"make test\"]\n", "timeout_secs = 60\n"),
            "verify.commands",
            MISSING,
        ),
        (
            "a model without its effort",
            with("[models]\nimplement = { id = \"m\" }\n"),
            "models.implement.effort",
            MISSING,
        ),
        (
            "a model without its id",
            with("[models]\nimplement = { effort = \"low\" }\n"),
            "models.implement.id",
            MISSING,
        ),
        (
            "an extra required check without its App",
            with("[ci]\nextra_required_checks = [{ name = \"c\" }]\n"),
            "ci.extra_required_checks[0].app_id",
            MISSING,
        ),
        // CFG-7: the verify list holds a command.
        (
            "an empty verify list",
            MINIMAL.replace("[\"make test\"]", "[]"),
            "verify.commands",
            "expected at least one command",
        ),
        (
            "an empty command",
            with("[setup]\ncommands = [\"make\", \" \"]\n"),
            "setup.commands[1]",
            "expected a command line that is not blank",
        ),
        (
            "an empty verify command",
            MINIMAL.replace("[\"make test\"]", "[\"\"]"),
            "verify.commands[0]",
            "expected a command line that is not blank",
        ),
        (
            "an empty model id",
            with("[models]\nimplement = { id = \"\", effort = \"low\" }\n"),
            "models.implement.id",
            "expected a model id that is not blank",
        ),
        // The values of version 1.
        (
            "another ecosystem",
            MINIMAL.replace("\"rust\"", "\"python\""),
            "ecosystem",
            "unknown variant `python`",
        ),
        (
            "plan always",
            with("[stages]\nplan = true\n"),
            "stages.plan",
            "expected `\"auto\"` or `false`",
        ),
        (
            "plan by another word",
            with("[stages]\nplan = \"tier\"\n"),
            "stages.plan",
            "expected `\"auto\"` or `false`",
        ),
        (
            "review as a string",
            with("[stages]\nreview = \"yes\"\n"),
            "stages.review",
            "invalid type",
        ),
        (
            "a blank effort",
            with("[models]\nimplement = { id = \"m\", effort = \" \" }\n"),
            "models.implement.effort",
            "expected an effort that is not blank",
        ),
        (
            "the merge queue, which is not scheduled",
            with("[merge]\nstrategy = \"native_queue\"\n"),
            "merge.strategy",
            "unknown variant `native_queue`",
        ),
        (
            "update when behind never",
            with("[merge]\nupdate_when_behind = \"never\"\n"),
            "merge.update_when_behind",
            "unknown variant `never`",
        ),
        // CFG-7: a limit is a whole number greater than zero.
        (
            "zero verify rounds",
            with("[limits]\nverify_rounds = 0\n"),
            "limits.verify_rounds",
            LIMIT,
        ),
        (
            "negative plan rounds",
            with("[limits]\nplan_rounds = -1\n"),
            "limits.plan_rounds",
            LIMIT,
        ),
        (
            "zero ci rounds",
            with("[limits]\nci_rounds = 0\n"),
            "limits.ci_rounds",
            LIMIT,
        ),
        (
            "zero review rounds",
            with("[limits]\nreview_rounds = 0\n"),
            "limits.review_rounds",
            LIMIT,
        ),
        (
            "fractional size budget",
            with("[limits]\nmax_changed_lines = 1.5\n"),
            "limits.max_changed_lines",
            LIMIT,
        ),
        (
            "zero tool-call timeout",
            with("[limits]\ntool_call_timeout_secs = 0\n"),
            "limits.tool_call_timeout_secs",
            LIMIT,
        ),
        (
            "zero slots",
            with("[limits]\nslots = 0\n"),
            "limits.slots",
            LIMIT,
        ),
        (
            "an empty review queue",
            with("[limits]\nreview_queue = 0\n"),
            "limits.review_queue",
            LIMIT,
        ),
        (
            "zero setup timeout",
            with("[setup]\ntimeout_secs = 0\n"),
            "setup.timeout_secs",
            LIMIT,
        ),
        (
            "verify timeout as a string",
            MINIMAL.replace("commands", "timeout_secs = \"60\"\ncommands"),
            "verify.timeout_secs",
            LIMIT,
        ),
        (
            "zero ci timeout",
            with("[ci]\ntimeout_secs = 0\n"),
            "ci.timeout_secs",
            LIMIT,
        ),
        // VAL-5c: a pattern that the matcher cannot read, in each list.
        (
            "a protected pattern that names a directory",
            with("[paths]\nprotected_extra = [\"migrations/\"]\n"),
            "paths.protected_extra[0]",
            "`migrations/` cannot be read: it ends in `/`; everything below a directory is written `migrations/**`",
        ),
        (
            "a generated pattern with an empty component",
            with("[paths]\ngenerated = [\"**/*.snap\", \"a//b\"]\n"),
            "paths.generated[1]",
            UNREADABLE,
        ),
        (
            "a lockfile pattern with a reserved character",
            with("[paths]\nlockfiles = [\"[ab].lock\"]\n"),
            "paths.lockfiles[0]",
            UNREADABLE,
        ),
        (
            "an instruction pattern that names nothing",
            with("[instructions]\ndirectories = [\"/\"]\n"),
            "instructions.directories[0]",
            UNREADABLE,
        ),
        (
            "an instruction pattern with `..`",
            with("[instructions]\ndirectories = [\"/docs/../x\"]\n"),
            "instructions.directories[0]",
            UNREADABLE,
        ),
        (
            "a pattern with `**` inside a component",
            with("[paths]\nprotected_extra = [\"a**b\"]\n"),
            "paths.protected_extra[0]",
            UNREADABLE,
        ),
        (
            "a list of patterns that is no list",
            with("[paths]\ngenerated = \"**/*.snap\"\n"),
            "paths.generated",
            "expected a list",
        ),
        (
            "a list of commands that is no list",
            with("[setup]\ncommands = \"make\"\n"),
            "setup.commands",
            "expected a list",
        ),
        (
            "a pattern that is no string",
            with("[paths]\ngenerated = [1]\n"),
            "paths.generated[0]",
            "invalid type",
        ),
        // WS-7a: the name and the version of a check tool.
        (
            "a tool name with a capital",
            with("[tools]\nTypos = \"1.0.0\"\n"),
            "tools.Typos",
            "the check tool `Typos` has no name of WS-7a's form",
        ),
        (
            "a tool name that is a path",
            with("[tools]\n\"../x\" = \"1.0.0\"\n"),
            "tools.\"../x\"",
            "has no name of WS-7a's form",
        ),
        (
            "a tool version that is a range",
            with("[tools]\ntypos = \"^1\"\n"),
            "tools.typos",
            "the version `^1` is of no form of WS-7a",
        ),
        (
            "a tool version that is a path",
            with("[tools]\ntypos = \"../1\"\n"),
            "tools.typos",
            "is of no form of WS-7a",
        ),
        (
            "a tool version that is no string",
            with("[tools]\ntypos = 1\n"),
            "tools.typos",
            "invalid type",
        ),
    ]
}

#[test]
fn each_invalid_case_names_its_key() {
    let mut wrong = Vec::new();
    for (case, file, key, problem) in invalid_cases() {
        match Policy::parse(file.as_bytes()) {
            Ok(_) => wrong.push(format!("{case}: parsed")),
            Err(error) => {
                let text = error.to_string();
                if error.key() != Some(key)
                    || !text.contains(problem)
                    || !text.contains(&format!("`{key}`"))
                {
                    wrong.push(format!("{case}: {error:?}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "cases that went wrong:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn an_error_names_the_list_the_pattern_and_what_is_wrong_and_where() {
    let cases: &[(&str, String, &str)] = &[
        (
            "a pattern (VAL-5c)",
            with("[paths]\ngenerated = [\"x\", \"a/\"]\n"),
            "`paths.generated[1]` at line 6, column 19: the path pattern `a/` cannot be read: it ends in `/`; everything below a directory is written `a/**`",
        ),
        (
            "a tool name (WS-7a)",
            with("[tools]\nA = \"1\"\n"),
            "`tools.A` at line 6, column 1: the check tool `A` has no name of WS-7a's form: lowercase letters, digits and hyphens, beginning with a letter",
        ),
        (
            "an unknown key",
            with("[merge]\nsquash = true\n"),
            "`merge.squash` at line 6, column 1: is no key of version 1 of the policy",
        ),
        (
            "a version this build does not know",
            MINIMAL.replace("= 1", "= 2"),
            "`schema_version` at line 1, column 18: is 2, a version that this build does not know; it knows 1",
        ),
    ];
    for (case, file, text) in cases {
        let error = Policy::parse(file.as_bytes()).expect_err(case);
        assert_eq!(error.to_string(), *text, "{case}");
    }
}

#[test]
fn a_policy_that_is_not_utf8_or_not_toml_names_no_key() {
    let not_utf8 = Policy::parse(b"schema_version = 1\n\xFF\n").expect_err("not UTF-8");
    assert_eq!(not_utf8, PolicyError::NotUtf8 { offset: 19 });
    assert_eq!(not_utf8.key(), None);
    assert_eq!(
        not_utf8.to_string(),
        "the policy is not UTF-8: byte 19 starts no character"
    );

    let not_toml = Policy::parse(b"schema_version = 1\n\n[verify\n").expect_err("not TOML");
    assert_eq!(not_toml.key(), None);
    assert!(
        not_toml
            .to_string()
            .starts_with("the policy is not TOML at line 3, column "),
        "{not_toml}"
    );
}

/// The committed JSON Schema, for editor support (CFG-2).
const SCHEMA_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/schema/policy-v1.json");

#[test]
fn the_committed_json_schema_is_the_generated_one() {
    let generated =
        serde_json::to_string_pretty(&json_schema()).expect("a schema serialises") + "\n";
    if std::env::var_os("SF_WRITE_SCHEMA").is_some() {
        std::fs::write(SCHEMA_FILE, &generated).expect("the schema is written");
    }
    let committed = std::fs::read_to_string(SCHEMA_FILE).unwrap_or_default();
    assert!(
        committed == generated,
        "{SCHEMA_FILE} is not the schema of the types; run the test with SF_WRITE_SCHEMA=1 to write it"
    );
}

#[test]
fn the_json_schema_refuses_an_unknown_key_and_requires_what_16_2_requires() {
    let schema = serde_json::to_value(json_schema()).expect("a schema serialises");
    assert_eq!(schema["additionalProperties"], false);
    let mut required: Vec<&str> = schema["required"]
        .as_array()
        .expect("a list of required keys")
        .iter()
        .filter_map(|key| key.as_str())
        .collect();
    required.sort_unstable();
    assert_eq!(required, ["ecosystem", "schema_version", "verify"]);
    assert_eq!(schema["$defs"]["SchemaVersion"]["const"], 1);
}

#[test]
fn the_stages_that_this_build_runs_a_session_of_are_plan_implement_and_review() {
    use factory_core::policy::SessionStage;

    assert_eq!(
        SessionStage::BUILT,
        &[
            SessionStage::Plan,
            SessionStage::Implement,
            SessionStage::Review
        ]
    );
    let policy = Policy::parse(
        b"schema_version = 1\necosystem = \"rust\"\n[verify]\ncommands = [\"make\"]\n\
          [models]\nimplement = { id = \"m-impl\", effort = \"low\" }\n\
          review = { id = \"m-review\", effort = \"high\" }\n",
    )
    .expect("the policy is valid");
    let id = |stage| policy.models.get(stage).map(|model| model.id.as_str());
    assert_eq!(id(SessionStage::Implement), Some("m-impl"));
    assert_eq!(id(SessionStage::Review), Some("m-review"));
    assert_eq!(id(SessionStage::Plan), None);
    assert_eq!(SessionStage::Implement.to_string(), "implement");
    assert_eq!(SessionStage::Plan.key(), "plan");
    assert_eq!(SessionStage::Review.key(), "review");
}

#[test]
fn the_name_of_the_ecosystem_gives_its_implementation() {
    use factory_core::ecosystem::{Ecosystem as _, Rust};

    assert_eq!(
        EcosystemName::Rust.ecosystem().toolchain_file(),
        Rust.toolchain_file()
    );
    assert_eq!(factory_core::policy::PATH, ".factory/policy.toml");
}

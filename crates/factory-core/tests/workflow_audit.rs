//! The workflow audit of SPEC VAL-6a as tables: each condition with a
//! workflow that meets it and one that fails it, the classes of the events
//! that VAL-6a does not name (D-69), what the audit cannot resolve, and the
//! factory repository's own two workflows (DEV-5, DEV-12), which pass.

use std::collections::BTreeSet;

use factory_core::workflow_audit::{Condition, MAX_NODES, WorkflowFile, audit, is_workflow_path};

const CI: &str = include_str!("../../../.github/workflows/ci.yml");
const RELEASE: &str = include_str!("../../../.github/workflows/release.yml");

const BLOB: &str = "0123456789abcdef0123456789abcdef01234567";
const CHECKOUT: &str = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1";

fn file(text: &str) -> WorkflowFile {
    WorkflowFile {
        path: ".github/workflows/w.yml".to_owned(),
        mode: "100644".to_owned(),
        blob: BLOB.to_owned(),
        content: text.as_bytes().to_vec(),
    }
}

/// The conditions that `text` fails, with no blob acknowledged.
fn conditions(text: &str) -> Vec<Condition> {
    conditions_with(text, &BTreeSet::new())
}

fn conditions_with(text: &str, acknowledged: &BTreeSet<String>) -> Vec<Condition> {
    audit(&[file(text)], acknowledged)
        .into_iter()
        .map(|finding| {
            assert_eq!(finding.path, ".github/workflows/w.yml");
            finding.condition
        })
        .collect()
}

fn acknowledged() -> BTreeSet<String> {
    BTreeSet::from([BLOB.to_owned()])
}

fn unresolved(text: &str) -> bool {
    conditions(text)
        .iter()
        .any(|condition| matches!(condition, Condition::Unresolved(_)))
}

/// A workflow on `pull_request` whose job is `job`, indented by four.
fn pull_request(top: &str, job: &str) -> String {
    format!(
        "on: pull_request\n{top}jobs:\n  build:\n    runs-on: ubuntu-24.04\n{job}    steps:\n      - uses: {CHECKOUT}\n      - run: make\n"
    )
}

// ---------------------------------------------------------------------------
// The factory repository's own workflows

#[test]
fn the_ci_workflow_of_the_factory_repository_passes() {
    assert_eq!(conditions(CI), []);
}

#[test]
fn the_release_workflow_of_the_factory_repository_passes() {
    // A push of tags `v*` alone runs on no factory ref (D-69).
    assert_eq!(conditions(RELEASE), []);
}

#[test]
fn the_release_workflow_on_a_branch_push_would_not_pass() {
    // The same file, were it to run on a push to any branch: its secrets,
    // its write scopes and the runner of its matrix all count.
    let text = RELEASE.replace("    tags:\n      - 'v*'\n", "");
    let found = conditions(&text);
    assert!(
        found
            .iter()
            .any(|condition| matches!(condition, Condition::Secrets(_))),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|condition| matches!(condition, Condition::WriteScope(_))),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|condition| matches!(condition, Condition::Unresolved(_))),
        "{found:?}"
    );
}

// ---------------------------------------------------------------------------
// A workflow that runs in the context of a factory ref

#[test]
fn a_workflow_on_each_factory_event_meets_every_condition() {
    for on in [
        "pull_request",
        "merge_group",
        "push",
        "[push, pull_request]",
        "create",
    ] {
        let text = pull_request("permissions:\n  contents: read\n", "")
            .replace("on: pull_request", &format!("on: {on}"));
        assert_eq!(conditions(&text), [], "{on}");
    }
}

#[test]
fn the_top_level_permissions() {
    let cases: [(&str, &[Condition]); 6] = [
        ("permissions:\n  contents: read\n", &[]),
        ("permissions: read-all\n", &[]),
        ("permissions: {}\n", &[]),
        ("permissions:\n  contents: none\n", &[]),
        ("", &[Condition::NoTopLevelPermissions]),
        (
            "permissions: write-all\n",
            &[Condition::WriteScope(
                "`permissions` is `write-all`".to_owned(),
            )],
        ),
    ];
    for (top, expected) in cases {
        assert_eq!(conditions(&pull_request(top, "")), expected, "{top}");
    }
    let found = conditions(&pull_request(
        "permissions:\n  contents: read\n  pull-requests: write\n",
        "",
    ));
    assert_eq!(
        found,
        [Condition::WriteScope(
            "`permissions` gives `pull-requests: write`".to_owned()
        )]
    );
}

#[test]
fn a_job_that_gives_itself_a_write_scope_fails() {
    let found = conditions(&pull_request(
        "permissions: {}\n",
        "    permissions:\n      contents: write\n",
    ));
    assert_eq!(
        found,
        [Condition::WriteScope(
            "`jobs.build.permissions` gives `contents: write`".to_owned()
        )]
    );
    let read = pull_request(
        "permissions: {}\n",
        "    permissions:\n      contents: read\n",
    );
    assert_eq!(conditions(&read), []);
}

#[test]
fn a_reference_to_secrets_fails_wherever_it_is() {
    let cases = [
        "    env:\n      TOKEN: ${{ secrets.TOKEN }}\n",
        "    env:\n      TOKEN: ${{ SECRETS['TOKEN'] }}\n",
        "    env:\n      ALL: ${{ toJSON(secrets) }}\n",
        "    if: secrets.TOKEN != ''\n",
        "    env:\n      T: ${{ 'it''s' && secrets.TOKEN }}\n",
        "    env:\n      T: ${{ format('{0}', secrets.TOKEN) }}\n",
    ];
    for job in cases {
        let found = conditions(&pull_request("permissions: {}\n", job));
        assert!(
            matches!(found.as_slice(), [Condition::Secrets(_)]),
            "{job}: {found:?}"
        );
    }
    // Text that is no expression, a string literal and a property of
    // another context are no reference.
    let cases = [
        "    env:\n      NOTE: no secrets here\n",
        "    env:\n      NOTE: ${{ 'secrets' }}\n",
        "    env:\n      NOTE: ${{ github.event.secrets }}\n",
        "    env:\n      NOTE: ${{ 'it''s secrets.TOKEN' }}\n",
        "    env:\n      NOTE: ${{ github . secrets }}\n",
    ];
    for job in cases {
        assert_eq!(
            conditions(&pull_request("permissions: {}\n", job)),
            [],
            "{job}"
        );
    }
}

#[test]
fn secrets_inherit_fails() {
    // A job that calls a reusable workflow fails closed before the rest is
    // read; `secrets: inherit` outside one is a finding of its own.
    let found = conditions(&pull_request("permissions: {}\n", "    secrets: inherit\n"));
    assert_eq!(found, [Condition::SecretsInherit("build".to_owned())]);
}

#[test]
fn the_runner_of_a_job() {
    let cases: [(&str, bool); 15] = [
        ("ubuntu-24.04", true),
        ("[ubuntu-24.04]", true),
        ("ubuntu-24.04-arm", true),
        ("windows-2025", true),
        ("macos-15", true),
        ("macos-15-xlarge", true),
        ("Ubuntu-Latest", true),
        ("ubuntu-gpu", false),
        ("windows-mybox", false),
        ("ubuntu-24..04", false),
        ("ubuntu-", false),
        ("self-hosted", false),
        ("my-runner", false),
        ("[self-hosted, linux]", false),
        ("{ group: big }", false),
    ];
    for (runner, hosted) in cases {
        let text = pull_request("permissions: {}\n", "")
            .replace("runs-on: ubuntu-24.04", &format!("runs-on: {runner}"));
        let found = conditions(&text);
        if hosted {
            assert_eq!(found, [], "{runner}");
        } else {
            assert!(
                matches!(found.as_slice(), [Condition::Runner { job, .. }] if job == "build"),
                "{runner}: {found:?}"
            );
        }
    }
}

#[test]
fn a_runner_from_the_matrix_is_resolved() {
    let job = |matrix: &str| {
        format!(
            "on: pull_request\npermissions: {{}}\njobs:\n  build:\n    runs-on: ${{{{ matrix.os }}}}\n    strategy:\n      matrix:\n{matrix}    steps:\n      - run: make\n"
        )
    };
    let listed = job("        os: [ubuntu-24.04, macos-15]\n");
    assert_eq!(conditions(&listed), []);
    // Another context of the same name is not the matrix.
    assert!(unresolved(&listed.replace("matrix.os", "needs.os")));
    let included =
        job("        include:\n          - os: ubuntu-24.04\n          - os: self-hosted\n");
    assert_eq!(
        conditions(&included),
        [Condition::Runner {
            job: "build".to_owned(),
            runner: "self-hosted".to_owned()
        }]
    );
    // A matrix that an expression makes, and a name that it does not hold.
    for matrix in [
        "        os: ${{ fromJSON(inputs.os) }}\n",
        "        arch: [x86-64]\n",
    ] {
        assert!(unresolved(&job(matrix)), "{matrix}");
    }
    let computed = job("").replace(
        "      matrix:\n",
        "      matrix: ${{ fromJSON(needs.plan.outputs.matrix) }}\n",
    );
    assert!(unresolved(&computed));
    let other = pull_request("permissions: {}\n", "")
        .replace("runs-on: ubuntu-24.04", "runs-on: ${{ inputs.runner }}");
    assert!(unresolved(&other));
}

#[test]
fn an_action_is_pinned_to_a_full_commit_sha() {
    let cases: [(&str, bool); 8] = [
        (CHECKOUT, true),
        ("./.github/actions/local", true),
        (
            "docker://alpine@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            true,
        ),
        ("actions/checkout@v4", false),
        ("actions/checkout@main", false),
        ("actions/checkout@3d3c42e", false),
        ("actions/checkout", false),
        ("docker://alpine:3", false),
    ];
    for (uses, is_pinned) in cases {
        let text = pull_request("permissions: {}\n", "").replace(CHECKOUT, uses);
        let found = conditions(&text);
        if is_pinned {
            assert_eq!(found, [], "{uses}");
        } else {
            assert_eq!(
                found,
                [Condition::UnpinnedAction {
                    job: "build".to_owned(),
                    uses: uses.to_owned()
                }],
                "{uses}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// `push` and its filters

#[test]
fn a_push_runs_on_a_factory_ref_unless_its_filters_exclude_it() {
    // Without permissions the workflow fails, so a class shows as a finding.
    let class = |on: &str| {
        let text = format!(
            "on:\n  push:\n{on}jobs:\n  build:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: make\n"
        );
        conditions(&text) == [Condition::NoTopLevelPermissions]
    };
    let cases: [(&str, bool); 13] = [
        ("", true),
        ("    branches: [main]\n", false),
        ("    branches: 'factory/**'\n", true),
        ("    branches: [main, 'release/**']\n", false),
        ("    branches: ['**']\n", true),
        ("    branches: ['f*']\n", true),
        ("    branches: ['factory/issue-1']\n", true),
        ("    branches: ['fac?tory']\n", true),
        ("    branches-ignore: ['factory/**']\n", false),
        ("    branches-ignore: [main]\n", true),
        ("    tags: ['v*']\n", false),
        ("    tags-ignore: ['v*']\n", false),
        ("    paths: ['src/**']\n", true),
    ];
    for (on, factory) in cases {
        assert_eq!(class(on), factory, "{on}");
    }
}

// ---------------------------------------------------------------------------
// `pull_request_target` and `workflow_run`

#[test]
fn pull_request_target_and_workflow_run_exclude_factory_branches() {
    let workflow = |on: &str, condition: &str| {
        format!(
            "on:\n{on}permissions: {{}}\njobs:\n  label:\n{condition}    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hi\n"
        )
    };
    let target = "  pull_request_target:\n";
    let run = "  workflow_run:\n    workflows: [CI]\n";
    let guard = "    if: ${{ !startsWith(github.head_ref, 'factory/') }}\n";
    let failing = [
        (target, ""),
        (run, ""),
        ("  workflow_run:\n", ""),
        (target, "    if: github.actor != 'bot'\n"),
        (
            target,
            "    if: \"!startsWith(github.head_ref, 'factory/') && (a) || (b)\"\n",
        ),
        (
            target,
            "    if: \"!startsWith(github.head_ref, 'factory/') || true\"\n",
        ),
        (
            target,
            "    if: \"!startsWith(github.head_ref, 'factory/') && a || b\"\n",
        ),
        // A head ref that GitHub leaves empty under the event.
        (run, guard),
        (
            target,
            "    if: \"!startsWith(github.event.workflow_run.head_branch, 'factory/')\"\n",
        ),
    ];
    for (on, condition) in failing {
        let event = on.trim().split(':').next().unwrap_or_default().to_owned();
        assert_eq!(
            conditions(&workflow(on, condition)),
            [Condition::FactoryBranches(event)],
            "{on}{condition}"
        );
    }
    let passing = [
        (target, guard),
        (
            target,
            "    if: \"!startsWith(github.event.pull_request.head.ref, 'factory/') && (github.actor != 'bot' || true)\"\n",
        ),
        (
            run,
            "    if: \"!startsWith(github.event.workflow_run.head_branch, 'factory/')\"\n",
        ),
        (
            target,
            "    if: \"!startsWith(github.head_ref, 'factory/') && ((github.actor != ')') || github.actor == '(')\"\n",
        ),
        (
            "  workflow_run:\n    workflows: [CI]\n    branches-ignore: ['factory/**']\n",
            "",
        ),
        (
            "  workflow_run:\n    workflows: [CI]\n    branches: [main]\n",
            "",
        ),
    ];
    for (on, condition) in passing {
        assert_eq!(conditions(&workflow(on, condition)), [], "{on}{condition}");
    }
}

// ---------------------------------------------------------------------------
// A base-context workflow

/// A workflow on `event` whose one job has `steps`.
fn base(event: &str, steps: &str) -> String {
    format!("on: {event}\njobs:\n  triage:\n    runs-on: ubuntu-24.04\n    steps:\n{steps}")
}

#[test]
fn a_base_context_workflow_is_acknowledged_by_its_blob() {
    let steps = "      - run: echo triage\n";
    for event in [
        "issues",
        "issue_comment",
        "pull_request_review",
        "check_run",
        "check_suite",
        "status",
    ] {
        let text = base(event, steps);
        assert_eq!(conditions(&text), [Condition::NotAcknowledged], "{event}");
        assert_eq!(conditions_with(&text, &acknowledged()), [], "{event}");
    }
}

#[test]
fn a_changed_blob_is_no_longer_acknowledged() {
    let text = base("issues", "      - run: echo triage\n");
    let other = BTreeSet::from(["fedcba9876543210fedcba9876543210fedcba98".to_owned()]);
    assert_eq!(conditions_with(&text, &other), [Condition::NotAcknowledged]);
}

#[test]
fn a_base_context_workflow_checks_out_no_pull_request_head() {
    let failing = [
        format!(
            "      - uses: {CHECKOUT}\n        with:\n          ref: ${{{{ github.event.pull_request.head.sha }}}}\n"
        ),
        format!("      - uses: {CHECKOUT}\n        with:\n          repository: someone/fork\n"),
        "      - run: git fetch origin refs/pull/1/head\n".to_owned(),
        "      - run: gh pr checkout 1\n".to_owned(),
        "      - run: git fetch origin pull/1/head\n".to_owned(),
    ];
    for steps in failing {
        let found = conditions_with(&base("issue_comment", &steps), &acknowledged());
        assert!(
            matches!(found.as_slice(), [Condition::PullRequestHead { job, .. }] if job == "triage"),
            "{steps}: {found:?}"
        );
    }
    let plain = format!("      - uses: {CHECKOUT}\n");
    assert_eq!(
        conditions_with(&base("issue_comment", &plain), &acknowledged()),
        []
    );
    // A review event's own ref is the pull request's merge ref.
    let found = conditions_with(&base("pull_request_review", &plain), &acknowledged());
    assert!(
        matches!(found.as_slice(), [Condition::PullRequestHead { .. }]),
        "{found:?}"
    );
}

#[test]
fn a_base_context_workflow_interpolates_no_event_text_into_run() {
    let failing = [
        "      - run: echo \"${{ github.event.issue.title }}\"\n",
        "      - run: echo \"${{ GITHUB.EVENT.comment.body }}\"\n",
        "      - run: echo \"${{ github.head_ref }}\"\n",
        "      - run: echo \"${{ github['event'] }}\"\n",
        "      - run: echo '${{ toJSON(github) }}'\n",
        "      - run: echo '${{ inputs.name }}'\n",
    ];
    for steps in failing {
        assert_eq!(
            conditions_with(&base("issues", steps), &acknowledged()),
            [Condition::EventText("triage".to_owned())],
            "{steps}"
        );
    }
    let passing = [
        "      - run: echo \"$TITLE\"\n        env:\n          TITLE: ${{ github.event.issue.title }}\n",
        "      - run: echo \"${{ github.repository }}\"\n",
        "      - run: echo github.event\n",
        "      - run: echo \"${{ steps.github }}\"\n",
    ];
    for steps in passing {
        assert_eq!(
            conditions_with(&base("issues", steps), &acknowledged()),
            [],
            "{steps}"
        );
    }
}

#[test]
fn the_events_that_val_6a_does_not_name_are_classed() {
    // schedule, workflow_dispatch and any other event: base context.
    for on in [
        "schedule:\n    - cron: '0 0 * * *'",
        "workflow_dispatch:",
        "release:",
        "delete:",
        "repository_dispatch:",
        "pull_request_review_comment:",
        "some_future_event:",
    ] {
        let text = format!(
            "on:\n  {on}\njobs:\n  triage:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hi\n"
        );
        assert_eq!(conditions(&text), [Condition::NotAcknowledged], "{on}");
    }
    // A workflow in two classes is held to the conditions of both.
    let both = "on: [pull_request, issues]\njobs:\n  x:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hi\n";
    assert_eq!(
        conditions(both),
        [Condition::NoTopLevelPermissions, Condition::NotAcknowledged]
    );
}

// ---------------------------------------------------------------------------
// What the audit cannot resolve

#[test]
fn a_reusable_workflow_fails_closed() {
    let calls = "on: pull_request\npermissions: {}\njobs:\n  call:\n    uses: octo/repo/.github/workflows/w.yml@3d3c42e5aac5ba805825da76410c181273ba90b1\n";
    assert!(unresolved(calls));
    let called = "on:\n  workflow_call:\njobs:\n  x:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hi\n";
    assert!(unresolved(called));
    // Even on a push of tags alone, which is otherwise in no class.
    let tagged =
        "on:\n  push:\n    tags: ['v*']\njobs:\n  call:\n    uses: ./.github/workflows/other.yml\n";
    assert!(unresolved(tagged));
}

#[test]
fn an_expression_in_on_or_in_permissions_fails_closed() {
    let cases = [
        "on: ${{ inputs.event }}\npermissions: {}\njobs:\n  x:\n    runs-on: ubuntu-24.04\n",
        "on:\n  push:\n    branches: ['${{ github.ref }}']\npermissions: {}\njobs:\n  x:\n    runs-on: ubuntu-24.04\n",
        "on: pull_request\npermissions: ${{ inputs.permissions }}\njobs:\n  x:\n    runs-on: ubuntu-24.04\n",
        "on: pull_request\npermissions:\n  contents: ${{ inputs.level }}\njobs:\n  x:\n    runs-on: ubuntu-24.04\n",
        "on: pull_request\npermissions: {}\njobs:\n  x:\n    runs-on: ubuntu-24.04\n    permissions: ${{ inputs.p }}\n",
    ];
    for text in cases {
        assert!(unresolved(text), "{text}");
    }
}

#[test]
fn a_permission_level_that_the_audit_does_not_know_fails_closed() {
    let text = pull_request("permissions:\n  contents: admin\n", "");
    assert!(unresolved(&text));
    let text = pull_request("permissions: none\n", "");
    assert!(unresolved(&text));
}

#[test]
fn a_file_that_is_no_yaml_fails() {
    for text in [
        "on: [pull_request\n",
        "a: b\n  c: d\n: :\n- x",
        "\"unclosed\n",
    ] {
        let found = conditions(text);
        assert!(
            matches!(found.as_slice(), [Condition::NotYaml(_)]),
            "{text}: {found:?}"
        );
    }
    let mut bytes = file("on: push\n");
    bytes.content = vec![0xff, 0xfe, 0x00];
    let found = audit(&[bytes], &BTreeSet::new());
    assert!(matches!(
        found.as_slice(),
        [finding] if matches!(finding.condition, Condition::NotYaml(_))
    ));
}

#[test]
fn what_the_tree_cannot_hold_as_github_would_fails_closed() {
    let cases = [
        // No workflow at all.
        "",
        "just a string\n",
        "jobs: {}\n",
        "on: push\njobs: [a]\n",
        // A key twice, a merge key, a tag, a second document.
        "on: push\non: pull_request\njobs: {}\n",
        "base: &b\n  runs-on: ubuntu-24.04\non: push\njobs:\n  x:\n    <<: *b\n",
        "on: !!str push\njobs: {}\n",
        "on: push\njobs: {}\n---\non: push\njobs: {}\n",
    ];
    for text in cases {
        assert!(unresolved(text), "{text:?}");
    }
}

#[test]
fn aliases_are_read_and_their_size_is_bounded() {
    let aliased = format!(
        "on: pull_request\npermissions: &none {{}}\njobs:\n  build:\n    permissions: *none\n    runs-on: &runner ubuntu-24.04\n    steps:\n      - uses: {CHECKOUT}\n  test:\n    runs-on: *runner\n    steps:\n      - run: make\n"
    );
    assert_eq!(conditions(&aliased), []);
    let mut laughs = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
    // A million nodes: ten times the bound, and quick to build without one.
    for level in 1..6 {
        let previous = level - 1;
        laughs.push_str(&format!(
            "a{level}: &a{level} [*a{previous}, *a{previous}, *a{previous}, *a{previous}, *a{previous}, *a{previous}, *a{previous}, *a{previous}, *a{previous}, *a{previous}]\n"
        ));
    }
    laughs.push_str("on: push\njobs: {}\n");
    assert!(unresolved(&laughs));
}

#[test]
fn a_file_of_more_nodes_than_the_bound_fails_closed() {
    // Fourteen nodes besides `b`'s items: each scalar, key included, and
    // each collection counts one, and `*a` counts the six of `a`.
    let file = |extra: usize| {
        let total = MAX_NODES + extra - 14;
        let mut items = vec!["*a"; total / 6];
        items.extend(vec!["x"; total % 6]);
        format!(
            "on: push\njobs: {{}}\na: &a {{k: [x, x, x]}}\nb: [{}]\n",
            items.join(", ")
        )
    };
    assert!(!unresolved(&file(0)));
    assert!(unresolved(&file(1)));
}

#[test]
fn a_finding_says_its_file_and_its_condition() {
    let found = audit(
        &[file(&base("issues", "      - run: echo\n"))],
        &BTreeSet::new(),
    );
    let text: Vec<String> = found.iter().map(ToString::to_string).collect();
    assert_eq!(
        text,
        [
            "`.github/workflows/w.yml`: it is a base-context workflow, and the operator \
          configuration does not acknowledge its blob (VAL-6a)"
        ]
    );
    for condition in [
        Condition::NotYaml("x".to_owned()),
        Condition::Unresolved("x".to_owned()),
        Condition::NoTopLevelPermissions,
        Condition::WriteScope("x".to_owned()),
        Condition::Secrets("x".to_owned()),
        Condition::SecretsInherit("x".to_owned()),
        Condition::Runner {
            job: "j".to_owned(),
            runner: "r".to_owned(),
        },
        Condition::UnpinnedAction {
            job: "j".to_owned(),
            uses: "u".to_owned(),
        },
        Condition::FactoryBranches("e".to_owned()),
        Condition::PullRequestHead {
            job: "j".to_owned(),
            how: "h".to_owned(),
        },
        Condition::EventText("j".to_owned()),
    ] {
        assert!(condition.to_string().len() > 20, "{condition:?}");
    }
}

#[test]
fn a_symbolic_link_in_the_workflow_directory_fails_closed() {
    let mut link = file("../../ci/w.yml");
    link.mode = "120000".to_owned();
    let found = audit(&[link], &BTreeSet::new());
    assert!(matches!(
        found.as_slice(),
        [finding] if matches!(finding.condition, Condition::Unresolved(_))
    ));
}

#[test]
fn findings_name_their_file_in_order() {
    let mut first = file("on: [pull_request\n");
    first.path = ".github/workflows/a.yml".to_owned();
    let mut second = file(CI);
    second.path = ".github/workflows/b.yml".to_owned();
    let mut third = file(&base("issues", "      - run: echo\n"));
    third.path = ".github/workflows/c.yml".to_owned();
    let paths: Vec<String> = audit(&[first, second, third], &BTreeSet::new())
        .into_iter()
        .map(|finding| finding.path)
        .collect();
    assert_eq!(
        paths,
        [".github/workflows/a.yml", ".github/workflows/c.yml"]
    );
}

#[test]
fn what_github_takes_for_a_workflow() {
    for (path, workflow) in [
        (".github/workflows/ci.yml", true),
        (".github/workflows/ci.yaml", true),
        (".github/workflows/sub/ci.yml", false),
        (".github/workflows/.yml", false),
        (".github/workflows/README.md", false),
        (".GitHub/workflows/ci.yml", false),
        (".github/Workflows/ci.yml", false),
        ("sub/.github/workflows/ci.yml", false),
    ] {
        assert_eq!(is_workflow_path(path), workflow, "{path}");
    }
}

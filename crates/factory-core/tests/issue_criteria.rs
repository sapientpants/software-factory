//! The criterion parser of SPEC WI-3: the lines of its table, the bodies of
//! probe P-4 (WI-1b), and the three property tests of the row "Issue" of
//! 19.4.

use factory_core::issue::{
    Criterion, Failed, FailedLine, IdFault, Method, Reason, SectionName, criteria, parse, sections,
};
use proptest::prelude::*;

const ISSUE_1: &str = include_str!("fixtures/p-4/issue-1.txt");
const ISSUE_2: &str = include_str!("fixtures/p-4/issue-2.txt");
const ISSUE_3: &str = include_str!("fixtures/p-4/issue-3.txt");
const ISSUE_4: &str = include_str!("fixtures/p-4/issue-4.txt");

/// What the parser makes of one line given as a section by itself.
fn one(line: &str) -> Result<(u16, Method, &str), Reason> {
    match criteria(line) {
        Ok(read) => {
            assert_eq!(read.len(), 1, "{line}");
            Ok((read[0].id, read[0].method, read[0].statement))
        }
        Err(failed) => {
            assert_eq!(failed.lines.len(), 1, "{line}");
            assert_eq!(failed.lines[0].number, 1, "{line}");
            Err(failed.lines[0].reason)
        }
    }
}

/// A line, and what the parser reads of it.
type Row = (&'static str, Result<(u16, Method, &'static str), Reason>);

const XY: &str = "WHEN x THE SYSTEM SHALL y.";

#[test]
fn the_lines_of_the_table_of_wi_3() {
    let table: &[Row] = &[
        (
            "- AC-1 (test): WHEN x THE SYSTEM SHALL y.",
            Ok((1, Method::Test, XY)),
        ),
        (
            "* AC-12 (property): WHEN x THE SYSTEM SHALL y.",
            Ok((12, Method::Property, XY)),
        ),
        (
            "AC-3 (manual) : The README names the command.",
            Ok((3, Method::Manual, "The README names the command.")),
        ),
        (
            "1. AC-4 (review): WHEN x THE SYSTEM SHALL y.",
            Err(Reason::NumberedItem),
        ),
        (
            "- [ ] AC-5 (manual): WHEN x THE SYSTEM SHALL y.",
            Err(Reason::TaskBox),
        ),
        (
            "  - AC-6 (test): WHEN x THE SYSTEM SHALL y.",
            Err(Reason::Indented),
        ),
        (
            "- AC-7 (Test): WHEN x THE SYSTEM SHALL y.",
            Err(Reason::UnknownMethod),
        ),
        (
            "- **AC-8** (test): WHEN x THE SYSTEM SHALL y.",
            Err(Reason::IdNotAtItsPlace),
        ),
        (
            "- AC-09 (test): WHEN x THE SYSTEM SHALL y.",
            Err(Reason::Id(IdFault::LeadingZero)),
        ),
        ("- AC-9 (test):", Err(Reason::NoStatement)),
    ];
    for &(line, expected) in table {
        assert_eq!(one(line), expected, "{line}");
    }
}

#[test]
fn the_cases_of_the_line_that_the_table_leaves_out() {
    let table: &[Row] = &[
        ("+ AC-1 (review): s", Ok((1, Method::Review, "s"))),
        ("-\tAC-1 (test): s", Ok((1, Method::Test, "s"))),
        ("-   AC-1\t(test)\t:\ts\t ", Ok((1, Method::Test, "s"))),
        ("AC-1(test):s", Ok((1, Method::Test, "s"))),
        ("AC-9999 (test): s", Ok((9999, Method::Test, "s"))),
        ("AC-1 (test): a: (b) c", Ok((1, Method::Test, "a: (b) c"))),
        ("AC-10000 (test): s", Err(Reason::Id(IdFault::OutOfRange))),
        ("AC-0 (test): s", Err(Reason::Id(IdFault::OutOfRange))),
        ("AC-00 (test): s", Err(Reason::Id(IdFault::LeadingZero))),
        ("AC-99999 (test): s", Err(Reason::Id(IdFault::OutOfRange))),
        ("AC- (test): s", Err(Reason::Id(IdFault::NoNumber))),
        ("AC-1a (test): s", Err(Reason::Id(IdFault::NoNumber))),
        ("ac-1 (test): s", Err(Reason::IdNotAtItsPlace)),
        ("-AC-1 (test): s", Err(Reason::IdNotAtItsPlace)),
        ("- - AC-1 (test): s", Err(Reason::IdNotAtItsPlace)),
        ("\t- AC-1 (test): s", Err(Reason::Indented)),
        ("1) AC-1 (test): s", Err(Reason::NumberedItem)),
        ("12. AC-1 (test): s", Err(Reason::NumberedItem)),
        (". AC-1 (test): s", Err(Reason::IdNotAtItsPlace)),
        (") x", Err(Reason::NotACriterion)),
        ("1.x", Err(Reason::NotACriterion)),
        ("1.", Err(Reason::NumberedItem)),
        ("- [x] AC-1 (test): s", Err(Reason::TaskBox)),
        ("[ ] AC-1 (test): s", Err(Reason::TaskBox)),
        ("AC-1 test: s", Err(Reason::NoMethod)),
        ("AC-1: s", Err(Reason::NoMethod)),
        ("AC-1 (test s", Err(Reason::NoMethod)),
        ("AC-1 (): s", Err(Reason::UnknownMethod)),
        ("AC-1 (tests): s", Err(Reason::UnknownMethod)),
        ("AC-1 (test) s", Err(Reason::NoColon)),
        ("AC-1 (test):  \t ", Err(Reason::NoStatement)),
        ("AC-1 (test):\u{a0}", Err(Reason::NoStatement)),
        ("```", Err(Reason::Fence)),
        ("~~~ text", Err(Reason::Fence)),
        ("Some prose about the criteria.", Err(Reason::NotACriterion)),
        (
            "[NEEDS CLARIFICATION: which heading wins?]",
            Err(Reason::NotACriterion),
        ),
    ];
    for &(line, expected) in table {
        assert_eq!(one(line), expected, "{line}");
    }
}

#[test]
fn a_carriage_return_before_a_line_feed_is_no_part_of_a_statement() {
    let read = criteria("AC-1 (test): a\r\nAC-2 (test): b").unwrap();
    assert_eq!(read[0].statement, "a");
    assert_eq!(read[1].statement, "b");
}

#[test]
fn an_id_that_stands_twice_fails_on_its_second_line() {
    assert_eq!(
        criteria("AC-2 (test): a\n\nAC-2 (review): b"),
        Err(Failed {
            lines: vec![FailedLine {
                number: 3,
                reason: Reason::RepeatedId { first: 1 },
            }],
            no_criterion: false,
        })
    );
}

#[test]
fn a_section_with_no_criterion_fails_and_names_no_line_where_it_holds_none() {
    assert_eq!(
        criteria(""),
        Err(Failed {
            lines: vec![],
            no_criterion: true,
        })
    );
    assert_eq!(
        criteria("prose"),
        Err(Failed {
            lines: vec![FailedLine {
                number: 1,
                reason: Reason::NotACriterion,
            }],
            no_criterion: true,
        })
    );
}

#[test]
fn ids_need_not_begin_at_one_nor_stand_in_order() {
    let read = criteria("- AC-7 (test): a\n- AC-3 (manual): b").unwrap();
    let ids: Vec<u16> = read.iter().map(|c| c.id).collect();
    assert_eq!(ids, [7, 3]);
}

fn section_of(body: &str) -> &str {
    let parsed = parse(body).unwrap_or_else(|repeated| panic!("{repeated:?}"));
    parsed
        .get(SectionName::AcceptanceCriteria)
        .unwrap_or_else(|| panic!("no Acceptance criteria section"))
        .text
}

#[test]
fn the_body_with_every_field_filled_gives_two_criteria() {
    assert_eq!(
        criteria(section_of(ISSUE_3)),
        Ok(vec![
            Criterion {
                id: 1,
                method: Method::Test,
                statement: "WHEN a required section is missing THE SYSTEM SHALL name its heading in the lint output.",
            },
            Criterion {
                id: 2,
                method: Method::Review,
                statement: "WHEN every section is present THE SYSTEM SHALL print nothing and exit 0.",
            },
        ])
    );
}

#[test]
fn the_body_with_only_the_required_fields_gives_one_criterion() {
    assert_eq!(
        criteria(section_of(ISSUE_2)),
        Ok(vec![Criterion {
            id: 1,
            method: Method::Review,
            statement: "WHEN the README is read THE SYSTEM SHALL spell `factory` correctly.",
        }])
    );
}

#[test]
fn the_body_with_the_fence_left_open_gives_one_criterion_and_the_three_lines_of_the_fence_of_tildes()
 {
    assert_eq!(
        criteria(section_of(ISSUE_4)),
        Err(Failed {
            lines: vec![
                FailedLine {
                    number: 3,
                    reason: Reason::Fence
                },
                FailedLine {
                    number: 4,
                    reason: Reason::NotACriterion
                },
                FailedLine {
                    number: 5,
                    reason: Reason::Fence
                },
            ],
            no_criterion: false,
        })
    );
}

#[test]
fn the_second_section_of_the_repeated_name_gives_two_criteria_and_three_lines_that_fail() {
    let second = sections(ISSUE_1)
        .into_iter()
        .filter(|s| s.name == SectionName::AcceptanceCriteria)
        .nth(1)
        .unwrap();
    // AC-1 and AC-2 are criteria; the numbered item, the task box and the
    // clarification marker are not.
    assert_eq!(
        criteria(second.text),
        Err(Failed {
            lines: vec![
                FailedLine {
                    number: 3,
                    reason: Reason::NumberedItem
                },
                FailedLine {
                    number: 4,
                    reason: Reason::TaskBox
                },
                FailedLine {
                    number: 6,
                    reason: Reason::NotACriterion
                },
            ],
            no_criterion: false,
        })
    );
}

/// A criterion line of the form of WI-3, with its parts.
fn criterion_line() -> impl Strategy<Value = (String, Method, String)> {
    let bullet = prop::sample::select(vec!["", "- ", "* ", "+ ", "-\t", "-  "]);
    let method = prop::sample::select(vec![
        (Method::Test, "test"),
        (Method::Property, "property"),
        (Method::Review, "review"),
        (Method::Manual, "manual"),
    ]);
    let gap = prop::sample::select(vec!["", " ", "\t", " \t "]);
    let statement = "[^\\s\r\n][^\r\n]{0,40}[^\\s\r\n]|[^\\s\r\n]";
    (
        bullet,
        method,
        gap.clone(),
        gap.clone(),
        gap.clone(),
        gap,
        statement,
    )
        .prop_map(|(bullet, (method, word), a, b, c, d, statement)| {
            (
                format!("{bullet}AC-{{id}}{a}({word}){b}:{c}{statement}{d}"),
                method,
                statement,
            )
        })
}

/// Lines of the form with distinct ids, in the order written.
fn criterion_lines() -> impl Strategy<Value = Vec<(u16, String, Method, String)>> {
    prop::collection::vec(criterion_line(), 1..8).prop_flat_map(|lines| {
        let n = lines.len();
        (
            Just(lines),
            prop::sample::subsequence((1u16..=9999).collect::<Vec<_>>(), n).prop_shuffle(),
        )
            .prop_map(|(lines, ids)| {
                lines
                    .into_iter()
                    .zip(ids)
                    .map(|((line, method, statement), id)| {
                        (id, line.replace("{id}", &id.to_string()), method, statement)
                    })
                    .collect()
            })
    })
}

/// The lines joined by one line ending.
fn joined(lines: &[String], ending: &str) -> String {
    lines.join(ending)
}

/// A line that holds a character other than white space and is no
/// criterion.
fn no_criterion() -> impl Strategy<Value = String> {
    prop_oneof![
        "[^\\s\\-*+A0-9\\[`~][^\r\n]{0,30}",
        Just("1. AC-1 (test): s".to_owned()),
        Just("- [ ] AC-1 (test): s".to_owned()),
        Just("  - AC-1 (test): s".to_owned()),
        Just("- AC-1 (Test): s".to_owned()),
        Just("- AC-01 (test): s".to_owned()),
        Just("- AC-1 (test):".to_owned()),
    ]
}

proptest! {
    #[test]
    fn a_section_of_lines_of_the_form_with_distinct_ids_is_read_back_in_order(
        lines in criterion_lines(),
        crlf in any::<bool>(),
    ) {
        let text = joined(&lines.iter().map(|l| l.1.clone()).collect::<Vec<_>>(), if crlf { "\r\n" } else { "\n" });
        let read = criteria(&text).unwrap_or_else(|failed| panic!("{failed:?} in {text:?}"));
        let read: Vec<(u16, Method, &str)> = read.iter().map(|c| (c.id, c.method, c.statement)).collect();
        let written: Vec<(u16, Method, &str)> = lines.iter().map(|l| (l.0, l.2, l.3.as_str())).collect();
        prop_assert_eq!(read, written);
    }

    #[test]
    fn a_line_that_is_no_criterion_fails_the_section(
        lines in criterion_lines(),
        extra in no_criterion(),
        at in any::<prop::sample::Index>(),
        crlf in any::<bool>(),
    ) {
        let mut text: Vec<String> = lines.iter().map(|l| l.1.clone()).collect();
        let at = at.index(text.len() + 1);
        text.insert(at, extra);
        let text = joined(&text, if crlf { "\r\n" } else { "\n" });
        let failed = criteria(&text).expect_err(&text);
        prop_assert_eq!(failed.lines.len(), 1);
        prop_assert_eq!(failed.lines[0].number, at + 1);
        prop_assert!(!failed.no_criterion);
    }

    #[test]
    fn neither_answer_depends_on_the_line_ending(
        lines in prop::collection::vec(prop_oneof![
            criterion_line().prop_map(|l| l.0.replace("{id}", "1")),
            no_criterion(),
            Just(String::new()),
            Just(" \t".to_owned()),
        ], 0..8),
    ) {
        let lf = joined(&lines, "\n");
        let crlf = joined(&lines, "\r\n");
        let normalise = |read: Result<Vec<Criterion<'_>>, Failed>| {
            read.map(|all| all.iter().map(|c| (c.id, c.method, c.statement.to_owned())).collect::<Vec<_>>())
        };
        prop_assert_eq!(normalise(criteria(&lf)), normalise(criteria(&crlf)));
    }
}

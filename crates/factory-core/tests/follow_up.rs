//! The follow-ups of a run (6.5, 8.5): the marker, the title as it is
//! written, and what a delivery files of a result, with the cap of a run and
//! a follow-up that the run filed already.

use factory_core::follow_up::{
    BODY_CAP, CAP, Filed, TITLE_CAP, UNTITLED, marker, plan, read_marker, title,
};
use factory_core::implementer::FollowUp;
use factory_core::outbound::ZERO_WIDTH_SPACE;

fn follow_up(title: &str) -> FollowUp {
    FollowUp {
        title: title.to_owned(),
        body: format!("About {title}."),
    }
}

fn filed(index: usize, number: u64, title: &str) -> Filed {
    Filed {
        index,
        number,
        title: title.to_owned(),
    }
}

const RUN: &str = "0198c0de-0000-7000-8000-000000000001";

#[test]
fn a_marker_is_read_back_from_the_first_line_alone() {
    let line = marker(RUN, 2);
    assert_eq!(line, format!("<!-- factory:followup {RUN}/2 -->"));
    assert_eq!(read_marker(&format!("{line}\nThe body.")), Some((RUN, 2)));
    assert_eq!(read_marker(&line), Some((RUN, 2)));
    for body in [
        format!("Text first.\n{line}"),
        format!(" {line}"),
        format!("<!-- factory:subissue {RUN}/S1 -->"),
        format!("<!-- factory:followup {RUN}/ -->"),
        format!("<!-- factory:followup {RUN}/x -->"),
        format!("<!-- factory:followup {RUN}/+1 -->"),
        "<!-- factory:followup /1 -->".to_owned(),
        "<!-- factory:followup a b/1 -->".to_owned(),
        String::new(),
    ] {
        assert_eq!(read_marker(&body), None, "{body:?}");
    }
}

#[test]
fn a_title_is_one_line_neutralised_and_capped() {
    assert_eq!(title("  Fix\nthe   thing\t"), "Fix the thing");
    assert_eq!(title("See #12"), format!("See #{ZERO_WIDTH_SPACE}12"));
    assert_eq!(
        title("Ask @someone"),
        format!("Ask @{ZERO_WIDTH_SPACE}someone")
    );
    assert_eq!(title(" \n\t"), UNTITLED);
    let long = "é".repeat(TITLE_CAP + 10);
    assert_eq!(title(&long).chars().count(), TITLE_CAP);
}

#[test]
fn a_result_is_filed_in_its_order_from_index_0() {
    let follow_ups = [follow_up("A"), follow_up("B")];
    let plan = plan(&follow_ups, &[]);
    let filed: Vec<(usize, &str)> = plan
        .to_file
        .iter()
        .map(|one| (one.index, one.title.as_str()))
        .collect();
    assert_eq!(filed, [(0, "A"), (1, "B")]);
    assert_eq!(plan.to_file[1].follow_up, &follow_ups[1]);
    assert_eq!((plan.repeated, plan.left_out), (0, 0));
}

#[test]
fn a_run_files_at_most_its_cap_over_its_rounds() {
    let follow_ups: Vec<FollowUp> = ["A", "B", "C", "D", "E"].map(follow_up).to_vec();
    let first = plan(&follow_ups, &[]);
    assert_eq!(first.to_file.len(), CAP);
    assert_eq!(first.left_out, follow_ups.len() - CAP);

    // A later round, with two filed already, files one more.
    let later = plan(&follow_ups[2..], &[filed(0, 10, "A"), filed(1, 11, "B")]);
    assert_eq!(later.to_file.len(), 1);
    assert_eq!(later.to_file[0].index, 2);
    assert_eq!(later.to_file[0].title, "C");
    assert_eq!(later.left_out, 2);
}

#[test]
fn a_follow_up_that_the_run_filed_is_not_filed_again() {
    // A delivery cut off after GitHub took the create of A: the next finds
    // A by its marker, and files B under the next index.
    let follow_ups = [follow_up("A"), follow_up("B")];
    let plan_after_cut = plan(&follow_ups, &[filed(0, 10, "A")]);
    assert_eq!(plan_after_cut.repeated, 1);
    assert_eq!(plan_after_cut.to_file.len(), 1);
    assert_eq!(plan_after_cut.to_file[0].index, 1);
    assert_eq!(plan_after_cut.to_file[0].title, "B");

    // All filed: nothing more.
    let done = plan(&follow_ups, &[filed(0, 10, "A"), filed(1, 11, "B")]);
    assert!(done.to_file.is_empty());
    assert_eq!(done.repeated, 2);

    // A title is compared as it is written, and a result that names one
    // twice files it once.
    let twice = [follow_up("See #1"), follow_up(" See  #1 ")];
    let plan_twice = plan(&twice, &[]);
    assert_eq!(plan_twice.to_file.len(), 1);
    assert_eq!(plan_twice.repeated, 1);
    let found = plan(&twice[..1], &[filed(4, 12, &title("See #1"))]);
    assert!(found.to_file.is_empty());
}

#[test]
fn the_next_index_follows_the_highest_that_was_filed() {
    let follow_ups = [follow_up("C")];
    let plan = plan(&follow_ups, &[filed(1, 11, "B")]);
    assert_eq!(plan.to_file[0].index, 2);
}

#[test]
fn the_body_of_a_follow_up_is_capped_at_32_kib() {
    assert_eq!(BODY_CAP, 32 * 1024);
}

//! The capability probe of a repository (4.3): its labels against those of
//! 5.2 (GH-3a), and the features of 4.3 that GitHub offers there, read as
//! P-54 saw GitHub give them to the scratch App.
//!
//! - **The labels** come from `GET /repos/{o}/{r}/labels`, read to its last
//!   page, as `sf run` read them before the probe (GH-3a).
//! - **The features** come in one GraphQL query of the repository, a
//!   composite read (GH-17), under Metadata and Issues read (5.7). A feature
//!   is found where the query answers so:
//!   - rulesets, where `rulesets` is a connection, whatever its count;
//!   - the native merge queue, where `mergeQueue`, which GitHub's schema
//!     reads for the default branch where no branch is named, is an object;
//!   - issue types and issue fields, where `issueTypes` and `issueFields`
//!     count one or more;
//!   - sub-issues and issue dependencies, where the repository has issues
//!     enabled and its first issue, where it has one, answers
//!     `subIssuesSummary` and `issueDependenciesSummary`.
//!
//!   An error whose `path` begins at the field of a feature leaves that
//!   feature not found. Any other error fails the probe, as a repository
//!   that the answer does not hold does.

use std::collections::BTreeSet;

use factory_core::engine::Timestamp;
use factory_core::labels;
use factory_core::probe::{Feature, Probe};
use serde_json::{Value, json};

use crate::app::{App, Repository};
use crate::gateway::{Error, Request};

/// The query of the features (P-54). It cost one point of the GraphQL rate
/// limit.
pub const FEATURES: &str = "query($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    hasIssuesEnabled
    rulesets(first: 1) { totalCount }
    mergeQueue { id }
    issueTypes(first: 1) { totalCount }
    issueFields(first: 1) { totalCount }
    issues(first: 1) {
      nodes { subIssuesSummary { total } issueDependenciesSummary { totalBlockedBy } }
    }
  }
}
";

/// The field of the query that answers for each feature.
const FIELDS: [(Feature, &str); 6] = [
    (Feature::Rulesets, "rulesets"),
    (Feature::MergeQueue, "mergeQueue"),
    (Feature::IssueTypes, "issueTypes"),
    (Feature::IssueFields, "issueFields"),
    (Feature::SubIssues, "subIssuesSummary"),
    (Feature::IssueDependencies, "issueDependenciesSummary"),
];

impl App {
    /// The capability probe of `repository` (4.3), made at `at`.
    ///
    /// # Errors
    ///
    /// As [`App::token`]; [`Error::Query`] for an error of the query that
    /// names no feature, and [`Error::Invalid`] for an answer that holds no
    /// repository.
    pub async fn probe(&self, repository: &Repository, at: Timestamp) -> Result<Probe, Error> {
        let names = self.labels(repository).await?;
        let variables = json!({ "owner": repository.owner(), "name": repository.name() });
        let auth = self.token(repository).await?.auth();
        let request = Request::query(FEATURES, variables, auth);
        let answer: Value = self.gateway().send(&request).await?.json()?;
        Ok(Probe {
            at,
            missing: labels::missing(&names),
            found: features(&answer)?,
        })
    }
}

/// The features that `answer`, GitHub's answer to [`FEATURES`], finds.
fn features(answer: &Value) -> Result<BTreeSet<Feature>, Error> {
    let mut refused = BTreeSet::new();
    let mut others = Vec::new();
    for error in answer["errors"].as_array().into_iter().flatten() {
        let path: Vec<&str> = error["path"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let feature = FIELDS.iter().find_map(|(feature, field)| {
            let at = match feature {
                Feature::SubIssues | Feature::IssueDependencies => path.get(2..).and_then(|rest| {
                    (path.get(..2) == Some(&["repository", "issues"][..])).then_some(rest)
                }),
                _ => path
                    .get(1..)
                    .filter(|_| path.first() == Some(&"repository")),
            };
            at.and_then(|rest| rest.iter().find(|step| **step != "nodes"))
                .filter(|step| *step == field)
                .map(|_| *feature)
        });
        match feature {
            Some(feature) => {
                refused.insert(feature);
            }
            None => others.push(error["message"].as_str().unwrap_or("an error").to_owned()),
        }
    }
    if !others.is_empty() {
        return Err(Error::Query(others.join("; ")));
    }
    let repository = &answer["data"]["repository"];
    if !repository.is_object() {
        return Err(Error::Invalid(
            "the answer to the query of the features holds no repository".to_owned(),
        ));
    }
    let counts = |field: &str| repository[field]["totalCount"].as_u64().unwrap_or(0) > 0;
    let issues = repository["hasIssuesEnabled"] == Value::Bool(true);
    let nodes = repository["issues"]["nodes"].as_array();
    let every = |field: &str| {
        issues && nodes.is_some_and(|nodes| nodes.iter().all(|node| node[field].is_object()))
    };
    let found = [
        (Feature::Rulesets, repository["rulesets"].is_object()),
        (Feature::MergeQueue, repository["mergeQueue"].is_object()),
        (Feature::IssueTypes, counts("issueTypes")),
        (Feature::IssueFields, counts("issueFields")),
        (Feature::SubIssues, every("subIssuesSummary")),
        (
            Feature::IssueDependencies,
            every("issueDependenciesSummary"),
        ),
    ];
    Ok(found
        .into_iter()
        .filter(|(feature, found)| *found && !refused.contains(feature))
        .map(|(feature, _)| feature)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data that GitHub answered the scratch App for the scratch
    /// repository on 2026-12-17 (P-54), with the issue types listed.
    fn scratch() -> Value {
        json!({ "data": { "repository": {
            "hasIssuesEnabled": true,
            "rulesets": { "totalCount": 0 },
            "mergeQueue": null,
            "issueTypes": { "totalCount": 3 },
            "issueFields": { "totalCount": 0 },
            "issues": { "nodes": [{
                "subIssuesSummary": { "total": 0 },
                "issueDependenciesSummary": { "totalBlockedBy": 0 },
            }] },
        } } })
    }

    fn found(answer: &Value) -> BTreeSet<Feature> {
        features(answer).unwrap()
    }

    #[test]
    fn the_answer_of_p_54_finds_rulesets_issue_types_sub_issues_and_dependencies() {
        assert_eq!(
            found(&scratch()),
            BTreeSet::from([
                Feature::Rulesets,
                Feature::IssueTypes,
                Feature::SubIssues,
                Feature::IssueDependencies,
            ])
        );
    }

    #[test]
    fn a_merge_queue_and_a_count_of_one_are_found() {
        let mut answer = scratch();
        let repository = &mut answer["data"]["repository"];
        repository["mergeQueue"] = json!({ "id": "MQ_1" });
        repository["issueFields"] = json!({ "totalCount": 1 });
        repository["issueTypes"] = json!({ "totalCount": 1 });
        assert_eq!(found(&answer), BTreeSet::from(Feature::ALL));
        answer["data"]["repository"]["issueTypes"] = json!({ "totalCount": 0 });
        assert!(!found(&answer).contains(&Feature::IssueTypes));
    }

    #[test]
    fn issues_switched_off_or_without_a_summary_find_neither_sub_issues_nor_dependencies() {
        let mut answer = scratch();
        answer["data"]["repository"]["hasIssuesEnabled"] = json!(false);
        assert_eq!(
            found(&answer),
            BTreeSet::from([Feature::Rulesets, Feature::IssueTypes])
        );
        let mut answer = scratch();
        answer["data"]["repository"]["issues"]["nodes"][0]["subIssuesSummary"] = Value::Null;
        assert!(!found(&answer).contains(&Feature::SubIssues));
        assert!(found(&answer).contains(&Feature::IssueDependencies));
        // A repository without issues finds both, and an answer without the
        // list finds neither.
        let mut absent = scratch();
        absent["data"]["repository"]["issues"] = Value::Null;
        assert!(!found(&absent).contains(&Feature::SubIssues));
        assert!(!found(&absent).contains(&Feature::IssueDependencies));
        let mut answer = scratch();
        answer["data"]["repository"]["issues"]["nodes"] = json!([]);
        assert!(found(&answer).contains(&Feature::SubIssues));
        assert!(found(&answer).contains(&Feature::IssueDependencies));
    }

    #[test]
    fn an_error_at_the_field_of_a_feature_leaves_it_not_found() {
        for (path, feature) in [
            (json!(["repository", "rulesets"]), Feature::Rulesets),
            (json!(["repository", "mergeQueue"]), Feature::MergeQueue),
            (json!(["repository", "issueTypes"]), Feature::IssueTypes),
            (
                json!(["repository", "issueFields", "totalCount"]),
                Feature::IssueFields,
            ),
            (
                json!(["repository", "issues", "nodes", 0, "subIssuesSummary"]),
                Feature::SubIssues,
            ),
            (
                json!([
                    "repository",
                    "issues",
                    "nodes",
                    0,
                    "issueDependenciesSummary"
                ]),
                Feature::IssueDependencies,
            ),
        ] {
            let mut answer = scratch();
            answer["data"]["repository"]["mergeQueue"] = json!({ "id": "MQ_1" });
            answer["data"]["repository"]["issueFields"] = json!({ "totalCount": 1 });
            answer["errors"] = json!([{ "type": "FORBIDDEN", "path": path, "message": "No" }]);
            let mut every = BTreeSet::from(Feature::ALL);
            every.remove(&feature);
            assert_eq!(found(&answer), every, "{path}");
        }
    }

    #[test]
    fn any_other_error_or_no_repository_fails_the_probe() {
        for path in [
            json!(["repository"]),
            json!(["repository", "issues"]),
            json!(["repository", "subIssuesSummary"]),
            json!(["issues", "nodes", 0, "subIssuesSummary"]),
            json!(["rulesets"]),
            Value::Null,
        ] {
            let mut answer = scratch();
            answer["errors"] = json!([
                { "path": ["repository", "rulesets"], "message": "Forbidden" },
                { "path": path, "message": "Something else" },
            ]);
            let error = features(&answer).unwrap_err();
            assert!(
                matches!(&error, Error::Query(text) if text == "Something else"),
                "{path}: {error:?}"
            );
        }
        let error = features(&json!({ "data": { "repository": null } })).unwrap_err();
        assert!(matches!(error, Error::Invalid(_)), "{error:?}");
        let error = features(&json!({ "errors": [{ "path": [] }] })).unwrap_err();
        assert!(
            matches!(&error, Error::Query(text) if text == "an error"),
            "{error:?}"
        );
    }
}

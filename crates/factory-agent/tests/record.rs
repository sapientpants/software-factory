//! The chained record of a session's raw stream, `events.jsonl` (SPEC AG-6,
//! ORCH-4). The digests were taken with `shasum -a 256` over the entries.

use std::fs;
use std::path::{Path, PathBuf};

use factory_agent::record::{Record, START};
use factory_agent::session::SessionId;

const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const FIRST: &str = "85ad4381c3cbb26692e386cabf6c53743162a17420385e40fcc031bd46aa8b10";
const SECOND: &str = "21f37605d04cf8b5167d534c8fb08893115e768c4e872d8e274fcbdd54d4b881";

/// The entries of the session of the digests.
fn entries() -> String {
    format!(
        "{{\"line\":\"not json\",\"prev\":\"{ZEROS}\",\"session_id\":\"00000000-0000-4000-8000-000000000000\"}}\n\
         {{\"line\":\"{{\\\"type\\\":\\\"x\\\"}}\",\"prev\":\"{FIRST}\",\"session_id\":\"00000000-0000-4000-8000-000000000000\"}}\n"
    )
}

fn file(test: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("record-{}-{test}", std::process::id()));
    let _ = fs::remove_file(&path);
    path
}

/// Appends the two lines of the digests to `path`, as a session of its own.
/// Each is on the disk once its append returns (AG-6).
fn append(path: &Path) -> std::io::Result<Record> {
    let mut record = Record::open(path, SessionId::from_bytes([0; 16]))?;
    assert_eq!(record.digest(), START);
    let entries = entries();
    let digests = [("not json", FIRST), (r#"{"type":"x"}"#, SECOND)];
    for ((line, digest), entry) in digests.into_iter().zip(entries.lines()) {
        record.append(Some(line))?;
        assert_eq!(record.digest(), digest);
        assert!(fs::read_to_string(path)?.ends_with(&format!("{entry}\n")));
    }
    Ok(record)
}

#[test]
fn each_entry_holds_the_digest_of_the_one_before_it() {
    let path = file("chain");

    let record = append(&path).unwrap();

    assert_eq!(START, ZEROS);
    assert_eq!(fs::read_to_string(&path).unwrap(), entries());
    assert_eq!(record.digest(), SECOND);
    fs::remove_file(&path).unwrap();
}

#[test]
fn a_second_session_is_appended_with_a_chain_of_its_own() {
    let path = file("second");

    append(&path).unwrap();
    let record = append(&path).unwrap();

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{}{}", entries(), entries())
    );
    assert_eq!(record.digest(), SECOND);
    fs::remove_file(&path).unwrap();
}

#[test]
fn an_entry_that_was_cut_off_stays_on_a_line_of_its_own() {
    let path = file("torn");
    fs::write(&path, r#"{"line":"cut"#).unwrap();

    append(&path).unwrap();

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{{\"line\":\"cut\n{}", entries())
    );
    fs::remove_file(&path).unwrap();
}

#[test]
fn a_line_that_was_not_kept_has_an_entry() {
    let path = file("gap");

    let mut record = Record::open(&path, SessionId::from_bytes([0; 16])).unwrap();
    record.append(None).unwrap();

    assert_ne!(record.digest(), START);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!(
            "{{\"line\":null,\"prev\":\"{ZEROS}\",\"session_id\":\"00000000-0000-4000-8000-000000000000\"}}\n"
        )
    );
    fs::remove_file(&path).unwrap();
}

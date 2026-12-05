//! The search of the literal-token scan (SEC-13): the table of the row
//! "Literal-token scan" of SPEC 19.4, and its property test.
//!
//! Every value here is made up. None is or was a real token.

use factory_core::literal_scan::{Hit, MIN_VALUE_BYTES, Scan, TooShort};
use proptest::prelude::*;

/// A made-up value of 40 bytes, of the characters that the tokens of probe
/// P-42 held: ASCII letters, digits, `-` and `_`.
const VALUE: &[u8] = b"sk-fake-0123456789_abcdefghijklmnopqrstu";

fn scan() -> Scan {
    Scan::new([VALUE]).unwrap_or_else(|error| panic!("{error}"))
}

/// The bytes `before`, the value, and the bytes `after`.
fn around(before: &[u8], after: &[u8]) -> Vec<u8> {
    [before, VALUE, after].concat()
}

#[test]
fn a_value_at_the_start_is_a_hit() {
    assert_eq!(
        scan().search(&around(b"", b" and more")),
        [Hit { value: 0, at: 0 }]
    );
}

#[test]
fn a_value_in_the_middle_is_a_hit() {
    assert_eq!(
        scan().search(&around(b"export TOKEN=", b"\nnext line")),
        [Hit { value: 0, at: 13 }]
    );
}

#[test]
fn a_value_at_the_end_is_a_hit() {
    assert_eq!(
        scan().search(&around(b"last: ", b"")),
        [Hit { value: 0, at: 6 }]
    );
}

#[test]
fn a_value_behind_a_nul_byte_is_a_hit() {
    // A binary blob is read as any other (SEC-13).
    assert_eq!(
        scan().search(&around(b"\x7fELF\0\0\x01", b"\0\xff")),
        [Hit { value: 0, at: 7 }]
    );
}

#[test]
fn a_value_twice_is_two_hits() {
    let bytes = [VALUE, b" = ", VALUE].concat();
    assert_eq!(
        scan().search(&bytes),
        [
            Hit { value: 0, at: 0 },
            Hit {
                value: 0,
                at: VALUE.len() + 3
            }
        ]
    );
}

#[test]
fn a_value_cut_short_by_one_byte_is_no_hit() {
    let (head, tail) = (&VALUE[..VALUE.len() - 1], &VALUE[1..]);
    assert_eq!(scan().search(head), []);
    assert_eq!(scan().search(tail), []);
    assert_eq!(scan().search(&[b"x ", head, b" x"].concat()), []);
}

#[test]
fn a_value_in_another_letter_case_is_no_hit() {
    assert_eq!(scan().search(&VALUE.to_ascii_uppercase()), []);
    // One letter in the other case is enough.
    let mut one = VALUE.to_vec();
    if let Some(last) = one.last_mut() {
        last.make_ascii_uppercase();
    }
    assert_ne!(one, VALUE);
    assert_eq!(scan().search(&one), []);
}

#[test]
fn an_encoded_value_is_no_hit() {
    // SEC-13 searches for no encoded form (23.3): base64 and hexadecimal of
    // VALUE, and VALUE divided by a line break.
    let base64 = b"c2stZmFrZS0wMTIzNDU2Nzg5X2FiY2RlZmdoaWprbG1ub3BxcnN0dQ==";
    let hex: Vec<u8> = VALUE
        .iter()
        .flat_map(|byte| format!("{byte:02x}").into_bytes())
        .collect();
    let divided = [&VALUE[..20], b"\n", &VALUE[20..]].concat();
    for bytes in [&base64[..], &hex, &divided] {
        assert_eq!(scan().search(bytes), []);
    }
}

#[test]
fn bytes_without_the_value_are_no_hit() {
    assert_eq!(scan().search(b""), []);
    assert_eq!(scan().search(b"no credential here"), []);
}

#[test]
fn copies_that_overlap_are_each_a_hit() {
    let value = [b'a'; MIN_VALUE_BYTES];
    let scan = Scan::new([value]).expect("a value of the least length or more");
    assert_eq!(
        scan.search(&[b'a'; MIN_VALUE_BYTES + 2]),
        [0, 1, 2].map(|at| Hit { value: 0, at })
    );
}

#[test]
fn hits_name_the_value_that_was_found() {
    let other = b"another-made-up-value-of-thirty-two+";
    let scan = Scan::new([VALUE, &other[..]]).expect("a value of the least length or more");
    let bytes = [&other[..], b" ", VALUE].concat();
    assert_eq!(
        scan.search(&bytes),
        [
            Hit { value: 1, at: 0 },
            Hit {
                value: 0,
                at: other.len() + 1
            }
        ]
    );
}

#[test]
fn the_shortest_value_is_accepted_and_one_byte_less_refused() {
    assert!(Scan::new([[b'x'; MIN_VALUE_BYTES]]).is_ok());
    let error = Scan::new([VALUE, &[b'x'; MIN_VALUE_BYTES - 1]]).err();
    assert_eq!(
        error,
        Some(TooShort {
            value: 1,
            bytes: MIN_VALUE_BYTES - 1
        })
    );
    assert_eq!(
        Scan::new([b""]).err(),
        Some(TooShort { value: 0, bytes: 0 })
    );
}

#[test]
fn the_shortest_value_is_thirty_two_bytes() {
    // SEC-13 states the number.
    assert_eq!(MIN_VALUE_BYTES, 32);
}

#[test]
fn neither_the_scan_nor_an_error_shows_the_value() {
    // The debug form gives the length of each value alone.
    assert_eq!(format!("{:?}", scan()), "Scan { lengths: [40] }");
    let error = Scan::new([&VALUE[..MIN_VALUE_BYTES - 1]]).err();
    let shown = format!(
        "{error:?} {}",
        error.map(|e| e.to_string()).unwrap_or_default()
    );
    assert!(!shown.contains("sk-fake"), "{shown}");
}

/// Every offset where `bytes` hold `value`, found by comparing each window.
fn windows(bytes: &[u8], value: &[u8]) -> Vec<usize> {
    bytes
        .windows(value.len())
        .enumerate()
        .filter(|(_, window)| *window == value)
        .map(|(at, _)| at)
        .collect()
}

/// Bytes of few distinct values, cut into pieces with copies of `value`
/// planted between them, so that hits, near misses and overlaps occur.
fn planted(value: Vec<u8>) -> impl Strategy<Value = (Vec<u8>, Vec<u8>)> {
    let piece = prop_oneof![
        proptest::collection::vec(prop_oneof![Just(b'a'), Just(b'b'), Just(0u8)], 0..48),
        Just(value.clone()),
        (1..value.len()).prop_map({
            let value = value.clone();
            move |cut| value[..cut].to_vec()
        }),
    ];
    proptest::collection::vec(piece, 0..8).prop_map(move |pieces| (value.clone(), pieces.concat()))
}

/// A made-up value of the least length or a little more, of the same few
/// bytes as the text around it.
fn value() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(
        prop_oneof![Just(b'a'), Just(b'b'), Just(0u8)],
        MIN_VALUE_BYTES..MIN_VALUE_BYTES + 8,
    )
}

proptest! {
    /// A hit is reported exactly where the bytes hold the value (19.4).
    #[test]
    fn a_hit_is_exactly_where_the_bytes_hold_the_value(
        (value, bytes) in value().prop_flat_map(planted),
    ) {
        let scan = Scan::new([&value]).map_err(|error| TestCaseError::fail(error.to_string()))?;
        let hits: Vec<usize> = scan.search(&bytes).into_iter().map(|hit| hit.at).collect();
        prop_assert_eq!(hits, windows(&bytes, &value));
    }

    /// With two values, the hits of each are those of a scan for it alone.
    #[test]
    fn the_hits_of_two_values_are_those_of_each(
        (first, bytes) in value().prop_flat_map(planted),
        second in value(),
    ) {
        let both = Scan::new([&first, &second]).map_err(|error| TestCaseError::fail(error.to_string()))?;
        let mut expected: Vec<Hit> = windows(&bytes, &first)
            .into_iter()
            .map(|at| Hit { value: 0, at })
            .chain(windows(&bytes, &second).into_iter().map(|at| Hit { value: 1, at }))
            .collect();
        expected.sort_by_key(|hit| (hit.at, hit.value));
        prop_assert_eq!(both.search(&bytes), expected);
    }
}

#[test]
fn a_redacted_text_holds_the_marker_in_the_place_of_each_value() {
    let path = [b"leak-".as_slice(), VALUE, b"/a-", VALUE, b".txt"].concat();
    assert_eq!(
        scan().redact(&path),
        b"leak-[credential]/a-[credential].txt".to_vec()
    );
    assert_eq!(scan().redact(b"src/lib.rs"), b"src/lib.rs".to_vec());
}

#[test]
fn copies_that_overlap_are_redacted_as_one_place() {
    let value = b"abababababababababababababababab";
    let scan = Scan::new([value.as_slice()]).unwrap_or_else(|error| panic!("{error}"));
    let text = [b"x".as_slice(), value, b"ab", b"y"].concat();
    assert_eq!(scan.redact(&text), b"x[credential]y".to_vec());
}

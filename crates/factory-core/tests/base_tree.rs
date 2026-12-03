//! The base tree that the claim refuses (step 1 of 8.2, WS-13): one that
//! holds a submodule entry, or that has the layout of a repository at its
//! root.

use factory_core::base_tree::{Entry, Fault, faults};

fn file(path: &str) -> Entry {
    Entry {
        path: path.to_owned(),
        mode: "100644".to_owned(),
    }
}

fn entry(path: &str, mode: &str) -> Entry {
    Entry {
        path: path.to_owned(),
        mode: mode.to_owned(),
    }
}

#[test]
fn an_ordinary_tree_is_no_fault() {
    let tree = [
        file("README.md"),
        entry("src", "040000"),
        file("src/HEAD"),
        entry("src/objects", "040000"),
        entry("src/refs", "040000"),
        entry("link", "120000"),
    ];
    assert_eq!(faults(&tree), []);
}

#[test]
fn each_submodule_entry_is_named_wherever_it_lies() {
    let tree = [
        entry("vendor", "040000"),
        entry("vendor/lib", "160000"),
        entry("top", "160000"),
    ];
    assert_eq!(
        faults(&tree),
        [
            Fault::Submodule("vendor/lib".to_owned()),
            Fault::Submodule("top".to_owned()),
        ]
    );
}

#[test]
fn the_root_has_the_layout_with_head_objects_and_refs_or_head_and_commondir() {
    for tree in [
        vec![
            file("HEAD"),
            entry("objects", "040000"),
            entry("refs", "040000"),
        ],
        vec![file("HEAD"), file("commondir")],
        // Whatever each entry is, and by the fold of VAL-5d.
        vec![entry("head", "120000"), file("Objects"), file("REFS")],
        vec![entry("HEAD", "040000"), entry("CommonDir", "120000")],
    ] {
        assert_eq!(faults(&tree), [Fault::RootLayout], "{tree:?}");
    }
    for tree in [
        vec![file("HEAD"), entry("objects", "040000")],
        vec![file("HEAD"), file("refs")],
        vec![file("objects"), file("refs"), file("commondir")],
    ] {
        assert_eq!(faults(&tree), [], "{tree:?}");
    }
}

#[test]
fn a_submodule_and_the_layout_are_both_named() {
    let tree = [file("HEAD"), file("commondir"), entry("sub", "160000")];
    assert_eq!(
        faults(&tree),
        [Fault::Submodule("sub".to_owned()), Fault::RootLayout]
    );
}

#[test]
fn each_fault_says_what_it_is() {
    assert_eq!(
        Fault::Submodule("vendor/lib".to_owned()).to_string(),
        "`vendor/lib` is a submodule entry"
    );
    assert_eq!(
        Fault::RootLayout.to_string(),
        "the root has the layout of a git repository: an entry `HEAD` with `objects` and \
         `refs`, or with `commondir` (WS-13)"
    );
}

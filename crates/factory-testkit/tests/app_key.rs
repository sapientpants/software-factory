//! The made-up App key.

use factory_testkit::app_key::MadeUpKey;

#[test]
fn a_generated_key_is_a_pkcs1_pem_file() {
    let start = std::time::Instant::now();
    let key = MadeUpKey::generate();
    eprintln!("generated in {:?}", start.elapsed());
    assert!(
        key.private_pem
            .starts_with("-----BEGIN RSA PRIVATE KEY-----\n")
    );
    assert!(!key.public_der.is_empty());
}

#[test]
fn a_key_prints_nothing_of_itself() {
    let key = MadeUpKey::generate();
    assert_eq!(format!("{key:?}"), "MadeUpKey(<made up>)");
}

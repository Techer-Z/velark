use velark::tls::*;
#[test]
fn invalid_roots() {
    assert!(trust(vec![]).is_err());
    assert!(trust(vec![vec![1, 2].into()]).is_err());
}

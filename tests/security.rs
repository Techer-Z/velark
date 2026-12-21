use velark::tls::*;
#[test]
fn invalid_roots() {
    assert!(trust(vec![]).is_err());
    assert!(trust(vec![vec![1, 2].into()]).is_err());
}
mod common;
use common::identity;
#[test]
fn bad_key() {
    let mut id = identity();
    id.key = identity().key;
    let roots = identity().chain;
    assert!(client(id, roots.clone()).is_err());
    let mut id = identity();
    id.key = identity().key;
    assert!(server(id, roots).is_err());
}

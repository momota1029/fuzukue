#[path = "src/resolve.rs"]
mod scope;

#[test]
fn inner_wins() {
    // Bindings in outer-to-inner order.
    assert_eq!(scope::lookup(&["x", "x"], "x"), Some(1));
    assert_eq!(scope::lookup(&["x", "y"], "x"), Some(0));
    assert_eq!(scope::lookup(&["x"], "y"), None);
}

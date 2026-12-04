//! The marker's name is shared with the fake agents, which cannot import it: a rename must
//! be a conscious edit of both.

#[test]
fn the_marker_is_the_documented_name() {
    assert_eq!(keitora_test_home::MARKER, "keitora-test-home.toml");
}

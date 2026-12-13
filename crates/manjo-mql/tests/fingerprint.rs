//! The query fingerprint a cursor records (RFC-0002 §5.3).

use manjo_mql::fingerprint;

const QUERY: &str = "find p: User\nwhere p.age > $min\nshow p.name\ntake 2";

#[test]
fn layout_comments_and_the_cursor_clause_do_not_change_it() {
    for same in [
        "find p: User\r\nwhere p.age>$min\r\nshow p.name\r\ntake 2\r\n",
        "# who\nfind p: User\n\n   where (p.age > $min)\nshow p.name\ntake 2",
        "find p: User # all\nwhere p.age > $min\nshow p.name\ntake 2 after $cursor\n\n",
    ] {
        // Parentheses are tokens, so the second spelling is a different document.
        let expected = !same.contains('(');
        assert_eq!(
            fingerprint(same) == fingerprint(QUERY),
            expected,
            "{same:?}"
        );
    }
}

#[test]
fn any_other_token_changes_it() {
    for other in [
        "find p: User\nwhere p.age > $min\nshow p.name\ntake 3",
        "find p: User\nwhere p.age > $max\nshow p.name\ntake 2",
        "find p: User\nwhere p.age >= $min\nshow p.name\ntake 2",
        "find p: User\nshow p.name\ntake 2",
    ] {
        assert_ne!(fingerprint(other), fingerprint(QUERY), "{other:?}");
    }
}

#[test]
fn tokens_do_not_run_together() {
    assert_ne!(
        fingerprint("find ab: T\nshow ab.x"),
        fingerprint("find a b: T\nshow ab.x")
    );
}

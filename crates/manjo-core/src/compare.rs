//! Comparisons and three-valued logic (plan §8.5).

use std::cmp::Ordering;

use crate::{EdgeId, Float, NodeId, Value};

/// The result of a predicate. `where` and `require` accept only [`Truth::True`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Truth {
    /// The predicate holds.
    True,
    /// It does not.
    False,
    /// A value is missing, or the two cannot be compared.
    Unknown,
}

impl Truth {
    /// True only for [`Truth::True`].
    pub fn is_true(self) -> bool {
        self == Self::True
    }

    /// Kleene `and`.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    /// Kleene `or`.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }
}

impl std::ops::Not for Truth {
    type Output = Self;

    fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }
}

impl From<bool> for Truth {
    fn from(value: bool) -> Self {
        if value { Self::True } else { Self::False }
    }
}

/// The six comparison operators of MQL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparator {
    /// `=`
    Equal,
    /// `!=`
    NotEqual,
    /// `<`
    Less,
    /// `<=`
    LessOrEqual,
    /// `>`
    Greater,
    /// `>=`
    GreaterOrEqual,
}

/// One side of a comparison. A missing property is `None`.
#[derive(Clone, Copy, Debug)]
pub enum Operand<'a> {
    /// A property, literal, or parameter.
    Value(&'a Value),
    /// The `_id`, `_from`, or `_to` of a node.
    Node(NodeId),
    /// The `_id` of an edge.
    Edge(EdgeId),
}

/// Compares two operands.
///
/// Pairs that plan §8.5 rejects statically are [`Truth::Unknown`] here, because
/// an undeclared property shows its kind only at run time.
pub fn compare(
    comparator: Comparator,
    left: Option<Operand<'_>>,
    right: Option<Operand<'_>>,
) -> Truth {
    use Comparator::{Equal, Greater, GreaterOrEqual, Less, LessOrEqual, NotEqual};

    let (Some(left), Some(right)) = (left, right) else {
        return Truth::Unknown;
    };
    // Booleans have equality but no order.
    let boolean = matches!(left, Operand::Value(Value::Bool(_)));
    if boolean && !matches!(comparator, Equal | NotEqual) {
        return Truth::Unknown;
    }
    let Some(order) = order(left, right) else {
        return Truth::Unknown;
    };
    Truth::from(match comparator {
        Equal => order.is_eq(),
        NotEqual => order.is_ne(),
        Less => order.is_lt(),
        LessOrEqual => order.is_le(),
        Greater => order.is_gt(),
        GreaterOrEqual => order.is_ge(),
    })
}

/// `None` when the two are of incomparable kinds.
fn order(left: Operand<'_>, right: Operand<'_>) -> Option<Ordering> {
    use Operand::{Edge, Node};

    match (left, right) {
        (Node(a), Node(b)) => Some(a.cmp(&b)),
        (Edge(a), Edge(b)) => Some(a.cmp(&b)),
        (Operand::Value(a), Operand::Value(b)) => match (a, b) {
            (Value::Bool(a), Value::Bool(b)) => Some(a.cmp(b)),
            (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
            (Value::Float(a), Value::Float(b)) => Some(a.cmp(b)),
            (Value::Int(a), Value::Float(b)) => Some(int_to_float(*a, *b)),
            (Value::Float(a), Value::Int(b)) => Some(int_to_float(*b, *a).reverse()),
            // Byte order of UTF-8 is code-point order.
            (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
            _ => None,
        },
        _ => None,
    }
}

/// Compares an integer with a float without rounding either.
fn int_to_float(int: i64, float: Float) -> Ordering {
    // 2^63, the first float above every i64. −2^63 is itself an i64.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;

    let float = float.get();
    if float >= LIMIT {
        return Ordering::Less;
    }
    if float < -LIMIT {
        return Ordering::Greater;
    }
    let whole = float.trunc();
    // Exact: `whole` is a whole number inside the i64 range.
    int.cmp(&(whole as i64)).then(if float > whole {
        Ordering::Less
    } else if float < whole {
        Ordering::Greater
    } else {
        Ordering::Equal
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeId, Float, NodeId, Value};
    use Comparator::{Equal, Greater, GreaterOrEqual, Less, LessOrEqual, NotEqual};
    use Truth::{False, True, Unknown};
    use proptest::prelude::*;

    fn int(i: i64) -> Value {
        Value::Int(i)
    }
    fn float(f: f64) -> Value {
        Value::Float(Float::new(f).unwrap())
    }
    fn text(s: &str) -> Value {
        Value::String(s.to_owned())
    }
    fn values(left: &Value, comparator: Comparator, right: &Value) -> Truth {
        compare(
            comparator,
            Some(Operand::Value(left)),
            Some(Operand::Value(right)),
        )
    }

    /// The table of plan §8.5, row by row.
    #[test]
    fn a_missing_property_gives_the_plan_truth_table() {
        let one = int(1);
        let rows = [
            (None, [Unknown, Unknown, Unknown, True, False]),
            (Some(int(1)), [True, False, False, False, True]),
            (Some(int(2)), [False, True, True, False, True]),
        ];
        for (x, expected) in rows {
            let x = x.as_ref().map(Operand::Value);
            let actual = [
                compare(Equal, x, Some(Operand::Value(&one))),
                compare(NotEqual, x, Some(Operand::Value(&one))),
                !compare(Equal, x, Some(Operand::Value(&one))),
                Truth::from(x.is_none()),
                Truth::from(x.is_some()),
            ];
            assert_eq!(actual, expected, "x = {x:?}");
        }
    }

    #[test]
    fn and_or_not_follow_the_kleene_tables() {
        let all = [True, False, Unknown];
        let and = [
            [True, False, Unknown],
            [False, False, False],
            [Unknown, False, Unknown],
        ];
        let or = [
            [True, True, True],
            [True, False, Unknown],
            [True, Unknown, Unknown],
        ];
        for (i, a) in all.into_iter().enumerate() {
            for (j, b) in all.into_iter().enumerate() {
                assert_eq!(a.and(b), and[i][j], "{a:?} and {b:?}");
                assert_eq!(a.or(b), or[i][j], "{a:?} or {b:?}");
            }
        }
        assert_eq!(all.map(|a| !a), [False, True, Unknown]);
        assert_eq!(all.map(Truth::is_true), [true, false, false]);
    }

    #[test]
    fn int_and_float_compare_exactly() {
        // 2^53 + 1 has no f64. Rounding it would make the two equal.
        let exact = 9_007_199_254_740_992.0;
        assert_eq!(
            values(&int(9_007_199_254_740_993), Equal, &float(exact)),
            False
        );
        assert_eq!(
            values(&int(9_007_199_254_740_993), Greater, &float(exact)),
            True
        );
        // i64::MAX is one below 2^63, which is what it would round to.
        assert_eq!(
            values(&int(i64::MAX), Less, &float(9_223_372_036_854_775_808.0)),
            True
        );
        assert_eq!(
            values(&int(i64::MIN), Equal, &float(-9_223_372_036_854_775_808.0)),
            True
        );
        assert_eq!(values(&int(1), Equal, &float(1.0)), True);
        assert_eq!(values(&int(1), Less, &float(1.5)), True);
        assert_eq!(values(&int(-1), Greater, &float(-1.5)), True);
        assert_eq!(values(&float(1e300), Greater, &int(i64::MAX)), True);
        assert_eq!(values(&float(-1e300), Less, &int(i64::MIN)), True);
    }

    #[test]
    fn strings_order_by_code_point_without_normalization() {
        assert_eq!(values(&text("Z"), Less, &text("a")), True);
        assert_eq!(values(&text("\u{ffff}"), Less, &text("\u{10000}")), True);
        assert_eq!(values(&text("\u{e9}"), Equal, &text("e\u{301}")), False);
        assert_eq!(values(&text("a"), LessOrEqual, &text("a")), True);
        assert_eq!(values(&text("a"), GreaterOrEqual, &text("b")), False);
    }

    #[test]
    fn booleans_have_equality_but_no_order() {
        let (t, f) = (Value::Bool(true), Value::Bool(false));
        assert_eq!(values(&t, Equal, &t), True);
        assert_eq!(values(&t, NotEqual, &f), True);
        for comparator in [Less, LessOrEqual, Greater, GreaterOrEqual] {
            assert_eq!(values(&f, comparator, &t), Unknown);
        }
    }

    #[test]
    fn incomparable_kinds_are_unknown() {
        for comparator in [Equal, NotEqual, Less] {
            assert_eq!(values(&int(1), comparator, &text("1")), Unknown);
            assert_eq!(values(&Value::Bool(true), comparator, &int(1)), Unknown);
        }
    }

    #[test]
    fn ids_compare_only_with_the_same_kind_of_id() {
        let node = |n| Operand::Node(NodeId::new(n).unwrap());
        let edge = |n| Operand::Edge(EdgeId::new(n).unwrap());
        let one = int(1);
        assert_eq!(compare(Equal, Some(node(1)), Some(node(1))), True);
        assert_eq!(compare(Less, Some(edge(2)), Some(edge(10))), True);
        assert_eq!(compare(Equal, Some(node(1)), Some(edge(1))), Unknown);
        assert_eq!(
            compare(Equal, Some(node(1)), Some(Operand::Value(&one))),
            Unknown
        );
    }

    fn a_value() -> impl Strategy<Value = Value> {
        // A narrow range as well as the whole one, so that equal pairs are common.
        prop_oneof![
            any::<bool>().prop_map(Value::Bool),
            prop_oneof![-3i64..3, any::<i64>()].prop_map(int),
            prop_oneof![(-3i64..3).prop_map(|i| i as f64 / 2.0), any::<f64>()]
                .prop_filter_map("finite", |f| Float::new(f).map(Value::Float)),
            "[a-c]{0,3}".prop_map(Value::String),
        ]
    }

    proptest! {
        #[test]
        fn comparisons_agree_with_each_other(a in a_value(), b in a_value()) {
            let [eq, ne, lt, le, gt, ge] =
                [Equal, NotEqual, Less, LessOrEqual, Greater, GreaterOrEqual]
                    .map(|c| values(&a, c, &b));
            prop_assert_eq!(ne, !eq);
            prop_assert_eq!(gt, values(&b, Less, &a));
            prop_assert_eq!(eq, values(&b, Equal, &a));
            if lt == Unknown {
                // No order, whether or not the two can be equal (two Booleans can).
                prop_assert_eq!([le, gt, ge], [Unknown; 3]);
            } else {
                prop_assert_eq!(le, lt.or(eq));
                prop_assert_eq!(ge, gt.or(eq));
                let holds = [lt, eq, gt].into_iter().filter(|t| t.is_true()).count();
                prop_assert_eq!(holds, 1);
            }
        }

        /// Checked against integer arithmetic, which is exact for whole floats.
        #[test]
        fn int_with_whole_float_matches_integer_comparison(
            a in any::<i64>(),
            offset in -2048i64..2048,
        ) {
            let f = a.saturating_add(offset) as f64;
            let (left, right) = (i128::from(a), f as i128);
            prop_assert_eq!(values(&int(a), Less, &float(f)).is_true(), left < right);
            prop_assert_eq!(values(&int(a), Equal, &float(f)).is_true(), left == right);
        }
    }
}

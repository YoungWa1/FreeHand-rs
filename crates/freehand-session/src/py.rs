//! Python value semantics, re-exported from [`freehand_core::py`].
//!
//! The implementations live in `freehand-core` so that every crate spells `str(x)`, `bool(x)` and `repr(x)` the
//! same way; this module keeps the crate-local call sites (`crate::py::…`) unchanged.

pub(crate) use freehand_core::py::{first_truthy, py_repr, py_str, py_str_or_empty, truthy};

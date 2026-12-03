//! B5's update transaction must retain this guard through server lock release.
//! Dropping an uncommitted transaction reopens checks without replaying them.

pub(super) use crate::check_slots::Admission;

pub(super) fn close() -> anyhow::Result<Option<Admission>> {
    crate::check_slots::Pool::machine().close_admission()
}

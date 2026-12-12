//! The tab list: which tab becomes active when one closes.

/// The active tab after closing `closed` from `len` tabs whose active one was `active`; `None` when none are left.
#[must_use]
pub fn active_after_close(len: usize, active: Option<usize>, closed: usize) -> Option<usize> {
    let left = len.checked_sub(1)?;
    if left == 0 {
        return None;
    }
    let current = active.unwrap_or(0);
    let shifted = if closed < current {
        current - 1
    } else {
        current
    };
    Some(shifted.min(left - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_sensible_tab_active() {
        assert_eq!(active_after_close(1, Some(0), 0), None);
        assert_eq!(active_after_close(3, Some(2), 2), Some(1));
        assert_eq!(active_after_close(3, Some(2), 0), Some(1));
        assert_eq!(active_after_close(3, Some(0), 1), Some(0));
        assert_eq!(active_after_close(3, Some(1), 1), Some(1));
    }
}

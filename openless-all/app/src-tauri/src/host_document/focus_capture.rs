//! Query alternatives provide candidates only. Native callers must still validate
//! ownership, privacy, role, foreground identity and window before any text read.
/// The foreground owner must be verified. Application names do not determine
/// compatibility; supported attributes are negotiated with the OS separately.
pub(crate) fn allows_accessibility_initialization(
    front: Option<&str>,
    owner: Option<&str>,
) -> bool {
    front.is_some_and(|identity| !identity.trim().is_empty()) && front == owner
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureStop {
    TimedOut,
    ForegroundChanged,
    SecureInput,
    PrivacyBlocked,
    SecureTextField,
    AccessibilityDenied,
    OwnerUnavailable,
}

/// A candidate is usable only after its owner, privacy and control metadata
/// have been checked. Rejected containers must not hide another focus endpoint.
pub(crate) fn checked_focused_candidate<T>(
    mut primary: impl FnMut() -> Result<Option<T>, CaptureStop>,
    mut fallback: impl FnMut() -> Result<Option<T>, CaptureStop>,
    mut accept: impl FnMut(&T) -> Result<bool, CaptureStop>,
    still_current: impl Fn() -> Result<(), CaptureStop>,
) -> Result<Option<T>, CaptureStop> {
    still_current()?;
    let candidate = primary()?;
    still_current()?;
    if let Some(candidate) = candidate {
        let accepted = accept(&candidate)?;
        still_current()?;
        if accepted {
            return Ok(Some(candidate));
        }
    }
    let candidate = fallback()?;
    still_current()?;
    if let Some(candidate) = candidate {
        let accepted = accept(&candidate)?;
        still_current()?;
        if accepted {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusInitialization {
    Applied,
    /// No app mutation was attempted; safe queries can retry within their budget.
    NotNeeded,
    Failed,
}

/// Negotiate supported assistive-technology capabilities, not app identities.
/// Unsupported framework attributes are not permission failures.
pub(crate) fn negotiate_accessibility_mode(
    already_enabled: impl FnOnce() -> Result<bool, CaptureStop>,
    manual: impl FnOnce() -> Result<i32, CaptureStop>,
    enhanced: impl FnOnce() -> Result<(i32, bool), CaptureStop>,
) -> Result<FocusInitialization, CaptureStop> {
    if already_enabled()? {
        return Ok(FocusInitialization::Applied);
    }
    match manual()? {
        0 => Ok(FocusInitialization::Applied),
        // Only AttributeUnsupported permits trying another framework mode.
        -25205 => match enhanced()? {
            (0, true) => Ok(FocusInitialization::Applied),
            (-25205 | -25208, _) => Ok(FocusInitialization::NotNeeded),
            _ => Ok(FocusInitialization::Failed),
        },
        // Native controls may implement no framework-specific mode at all.
        -25208 => Ok(FocusInitialization::NotNeeded),
        _ => Ok(FocusInitialization::Failed),
    }
}

pub(crate) fn resolve_focused_candidate<T>(
    mut primary: impl FnMut() -> Result<Option<T>, CaptureStop>,
    mut fallback: impl FnMut() -> Result<Option<T>, CaptureStop>,
    mut accept: impl FnMut(&T) -> Result<bool, CaptureStop>,
    initialize: impl FnOnce() -> Result<FocusInitialization, CaptureStop>,
    still_current: impl Fn() -> Result<(), CaptureStop>,
    restart_query_budget: impl FnOnce(),
    mut pause: impl FnMut(),
) -> Result<Option<T>, CaptureStop> {
    if let Some(value) =
        checked_focused_candidate(&mut primary, &mut fallback, &mut accept, &still_current)?
    {
        return Ok(Some(value));
    }
    still_current()?;
    match initialize()? {
        FocusInitialization::Applied => restart_query_budget(),
        FocusInitialization::NotNeeded => {}
        FocusInitialization::Failed => return Ok(None),
    }
    still_current()?;
    for attempt in 0..6 {
        if attempt > 0 {
            pause();
        }
        if let Some(value) =
            checked_focused_candidate(&mut primary, &mut fallback, &mut accept, &still_current)?
        {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

pub(crate) fn message_timeout(
    deadline: std::time::Instant,
    now: std::time::Instant,
    maximum: std::time::Duration,
) -> Result<std::time::Duration, CaptureStop> {
    deadline
        .checked_duration_since(now)
        .filter(|remaining| !remaining.is_zero())
        .map(|remaining| remaining.min(maximum))
        .ok_or(CaptureStop::TimedOut)
}

#[cfg(test)]
pub(crate) fn focused_candidate<T>(
    mut primary: impl FnMut() -> Option<T>,
    mut fallback: impl FnMut() -> Option<T>,
    still_current: impl Fn() -> Result<(), CaptureStop>,
) -> Result<Option<T>, CaptureStop> {
    checked_focused_candidate(
        || Ok(primary()),
        || Ok(fallback()),
        |_| Ok(true),
        still_current,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn available_application_focus_never_queries_proxy() {
        assert_eq!(
            focused_candidate(|| Some(1), || panic!("unused proxy"), || Ok(())),
            Ok(Some(1))
        );
    }
    #[test]
    fn unavailable_application_focus_can_use_same_foreground_proxy() {
        assert_eq!(
            focused_candidate(|| None, || Some(2), || Ok(())),
            Ok(Some(2))
        );
    }
    #[test]
    fn changing_app_or_security_gate_prevents_fallback() {
        let live = Cell::new(true);
        assert_eq!(
            focused_candidate(
                || {
                    live.set(false);
                    None::<i32>
                },
                || panic!("stale app"),
                || live.get().then_some(()).ok_or(CaptureStop::SecureInput)
            ),
            Err(CaptureStop::SecureInput)
        );
    }
    #[test]
    fn changed_owner_after_proxy_query_discards_candidate() {
        let live = Cell::new(true);
        assert_eq!(
            focused_candidate(
                || None,
                || {
                    live.set(false);
                    Some(2)
                },
                || live
                    .get()
                    .then_some(())
                    .ok_or(CaptureStop::ForegroundChanged)
            ),
            Err(CaptureStop::ForegroundChanged)
        );
    }
    #[test]
    fn foreground_change_is_reported_instead_of_missing_focus() {
        let current = Cell::new(true);
        let outcome = focused_candidate(
            || {
                current.set(false);
                None::<u8>
            },
            || panic!("must not query a changed target"),
            || {
                current
                    .get()
                    .then_some(())
                    .ok_or(CaptureStop::ForegroundChanged)
            },
        );
        assert_eq!(outcome, Err(CaptureStop::ForegroundChanged));
    }
    #[test]
    fn unsafe_initial_state_never_queries_either_endpoint() {
        assert_eq!(
            focused_candidate(
                || panic!("unsafe"),
                || Some(1),
                || Err(CaptureStop::PrivacyBlocked)
            ),
            Err(CaptureStop::PrivacyBlocked)
        );
    }
}

#[cfg(test)]
pub(crate) fn initialized_candidate<T>(
    mut primary: impl FnMut() -> Option<T>,
    mut fallback: impl FnMut() -> Option<T>,
    initialize: impl FnOnce() -> Result<bool, CaptureStop>,
    still_current: impl Fn() -> Result<(), CaptureStop>,
    restart_query_budget: impl FnOnce(),
    pause: impl FnMut(),
) -> Result<Option<T>, CaptureStop> {
    resolve_focused_candidate(
        || Ok(primary()),
        || Ok(fallback()),
        |_| Ok(true),
        || {
            initialize().map(|ready| {
                if ready {
                    FocusInitialization::Applied
                } else {
                    FocusInitialization::Failed
                }
            })
        },
        still_current,
        restart_query_budget,
        pause,
    )
}
#[cfg(test)]
mod initialization_tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn cold_accessibility_tree_is_initialized_then_focus_is_queried_again() {
        let ready = Cell::new(false);
        assert_eq!(
            initialized_candidate(
                || ready.get().then_some(7),
                || None,
                || {
                    ready.set(true);
                    Ok(true)
                },
                || Ok(()),
                || {},
                || {}
            ),
            Ok(Some(7))
        );
    }
    #[test]
    fn existing_focus_never_initializes_or_sleeps() {
        assert_eq!(
            initialized_candidate(
                || Some(3),
                || None,
                || panic!("already ready"),
                || Ok(()),
                || panic!("already ready"),
                || panic!("no sleep")
            ),
            Ok(Some(3))
        );
    }
    #[test]
    fn unsafe_or_changed_state_never_initializes() {
        assert_eq!(
            initialized_candidate(
                || None::<u8>,
                || None,
                || panic!("unsafe"),
                || Err(CaptureStop::PrivacyBlocked),
                || {},
                || {}
            ),
            Err(CaptureStop::PrivacyBlocked)
        );
    }
    #[test]
    fn asynchronous_initialization_is_bounded_and_rechecks_identity() {
        let attempts = Cell::new(0);
        let ready = Cell::new(false);
        assert_eq!(
            initialized_candidate(
                || {
                    attempts.set(attempts.get() + 1);
                    ready.get().then_some(4)
                },
                || None,
                || Ok(true),
                || Ok(()),
                || {},
                || ready.set(true)
            ),
            Ok(Some(4))
        );
        assert_eq!(attempts.get(), 3);
    }
    #[test]
    fn failed_initialization_never_retries_focus_queries() {
        let n = Cell::new(0);
        assert_eq!(
            initialized_candidate(
                || {
                    n.set(n.get() + 1);
                    None::<u8>
                },
                || None,
                || Ok(false),
                || Ok(()),
                || panic!("failed initialization"),
                || panic!("no retry")
            ),
            Ok(None)
        );
        assert_eq!(n.get(), 1);
    }
    #[test]
    fn security_change_during_initialization_remains_a_security_stop() {
        let secure_input = Cell::new(false);
        assert_eq!(
            initialized_candidate(
                || None::<u8>,
                || None,
                || {
                    secure_input.set(true);
                    Ok(true)
                },
                || if secure_input.get() {
                    Err(CaptureStop::SecureInput)
                } else {
                    Ok(())
                },
                || {},
                || panic!("must not wait or query after a security change"),
            ),
            Err(CaptureStop::SecureInput)
        );
    }
}

/// No repeated pokes, and no treating permission/transport errors as lack of
/// support. Only AXAttributeUnsupported allows the Chromium alternative.
#[cfg(test)]
pub(crate) fn initialize_accessibility(
    already_enabled: impl FnOnce() -> Result<bool, CaptureStop>,
    manual: impl FnOnce() -> Result<i32, CaptureStop>,
    chromium: impl FnOnce() -> Result<bool, CaptureStop>,
) -> Result<bool, CaptureStop> {
    negotiate_accessibility_mode(already_enabled, manual, || {
        chromium().map(|ready| (0, ready))
    })
    .map(|result| result == FocusInitialization::Applied)
}
#[cfg(test)]
mod initializer_policy_tests {
    use super::*;
    #[test]
    fn existing_mode_is_not_written_again() {
        assert_eq!(
            initialize_accessibility(
                || Ok(true),
                || panic!("no repeated poke"),
                || panic!("no repeated poke")
            ),
            Ok(true)
        );
    }
    #[test]
    fn electron_supported_mode_does_not_enable_chromium_alternative() {
        assert_eq!(
            initialize_accessibility(|| Ok(false), || Ok(0), || panic!("not needed")),
            Ok(true)
        );
    }
    #[test]
    fn unsupported_manual_mode_can_use_chromium_mode() {
        assert_eq!(
            initialize_accessibility(|| Ok(false), || Ok(-25205), || Ok(true)),
            Ok(true)
        );
    }
    #[test]
    fn denied_or_failed_requests_do_not_enable_another_mode() {
        for e in [-25211, -25204, -25202] {
            assert_eq!(
                initialize_accessibility(|| Ok(false), || Ok(e), || panic!("not unsupported")),
                Ok(false)
            );
        }
    }
    #[test]
    fn initialization_timeout_does_not_try_another_accessibility_mode() {
        assert_eq!(
            initialize_accessibility(
                || Ok(false),
                || Err(CaptureStop::TimedOut),
                || panic!("initialization budget is exhausted"),
            ),
            Err(CaptureStop::TimedOut)
        );
    }
}

#[cfg(test)]
mod retry_budget_tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn native_message_timeout_is_capped_by_the_remaining_phase_budget() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        assert_eq!(
            message_timeout(
                now + Duration::from_millis(50),
                now,
                Duration::from_millis(200)
            ),
            Ok(Duration::from_millis(50))
        );
        assert_eq!(
            message_timeout(
                now + Duration::from_millis(900),
                now,
                Duration::from_millis(200)
            ),
            Ok(Duration::from_millis(200))
        );
        assert_eq!(
            message_timeout(now, now, Duration::from_millis(200)),
            Err(CaptureStop::TimedOut)
        );
    }
    #[test]
    fn successful_initialization_keeps_a_fresh_focus_query_budget() {
        let elapsed_ms = Cell::new(0);
        let deadline_ms = Cell::new(900);
        let ready = Cell::new(false);
        assert_eq!(
            initialized_candidate(
                || ready.get().then_some(7),
                || None,
                || {
                    // Initial focus queries plus initialization can outlast a
                    // query budget even though initialization itself succeeds.
                    elapsed_ms.set(950);
                    ready.set(true);
                    Ok(true)
                },
                || (elapsed_ms.get() < deadline_ms.get())
                    .then_some(())
                    .ok_or(CaptureStop::TimedOut),
                || deadline_ms.set(elapsed_ms.get() + 900),
                || {},
            ),
            Ok(Some(7))
        );
    }
    #[test]
    fn persistent_unavailability_has_a_fixed_query_limit() {
        let n = Cell::new(0);
        assert_eq!(
            initialized_candidate(
                || {
                    n.set(n.get() + 1);
                    None::<u8>
                },
                || None,
                || Ok(true),
                || Ok(()),
                || {},
                || {}
            ),
            Ok(None)
        );
        assert_eq!(n.get(), 7);
    }
    #[test]
    fn expired_capture_never_runs_another_query() {
        let live = Cell::new(true);
        let n = Cell::new(0);
        assert_eq!(
            initialized_candidate(
                || {
                    n.set(n.get() + 1);
                    None::<u8>
                },
                || None,
                || Ok(true),
                || live.get().then_some(()).ok_or(CaptureStop::TimedOut),
                || {},
                || live.set(false)
            ),
            Err(CaptureStop::TimedOut)
        );
        assert_eq!(n.get(), 2);
    }
}

//! Upgrade one already frozen native anchor without capturing a different control.
pub(crate) enum BoundTarget<S, F> {
    Strict(S),
    Focus(F),
}

pub(crate) fn capture_on_anchor<A, S, F>(
    anchor: A,
    strict: impl FnOnce(&A) -> Result<S, String>,
    focus: impl FnOnce(A) -> Result<F, String>,
    validate: impl Fn(&A) -> Result<(), String>,
) -> Result<BoundTarget<S, F>, String> {
    validate(&anchor)?;
    match strict(&anchor) {
        Ok(target) => {
            validate(&anchor)?;
            Ok(BoundTarget::Strict(target))
        }
        Err(reason) => {
            validate(&anchor)?;
            if !matches!(
                reason.as_str(),
                "voiceEditDocumentLengthUnknown"
                    | "voiceEditDocumentTooLarge"
                    | "voiceEditValueUnavailable"
                    | "voiceEditValueLengthMismatch"
                    | "voiceEditRangeUnavailable"
                    | "dictationTargetNotEditable"
                    | "dictationTargetUnobservable"
                    | "dictationTargetObserverTimeout"
            ) {
                return Err(reason);
            }
            focus(anchor).map(BoundTarget::Focus)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn switching_within_the_same_app_during_strict_capture_never_falls_back_to_another_field() {
        let current = Cell::new(2);
        let result = capture_on_anchor(
            2,
            |_| {
                current.set(3);
                Err::<(), _>("voiceEditValueUnavailable".into())
            },
            |_| -> Result<(), String> { panic!("a changed stop target must not fall back") },
            |anchor| {
                (current.get() == *anchor)
                    .then_some(())
                    .ok_or("dictationTargetElementChanged".into())
            },
        );
        assert!(matches!(result, Err(reason) if reason == "dictationTargetElementChanged"));
    }

    #[test]
    fn capability_fallback_uses_the_same_frozen_field() {
        let result = capture_on_anchor(
            2,
            |_| Err::<(), _>("voiceEditValueUnavailable".into()),
            |anchor| Ok(anchor),
            |_| Ok(()),
        );
        assert!(matches!(result, Ok(BoundTarget::Focus(2))));
    }

    #[test]
    fn privacy_or_guard_failures_do_not_become_capability_fallbacks() {
        for reason in [
            "secureInputActive",
            "secureTextField",
            "blockedApp",
            "dictationTargetTextChanged",
            "dictationTargetElementChanged",
        ] {
            let result = capture_on_anchor(
                2,
                |_| Err::<(), _>(reason.into()),
                |_| -> Result<(), String> { panic!("a safety rejection must not fall back") },
                |_| Ok(()),
            );
            assert!(matches!(result, Err(error) if error == reason));
        }
    }
}

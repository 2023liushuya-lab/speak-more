//! Restart preparation owns only explicitly requested security recovery.
//! Ordinary restarts must preserve the user's permissions and quarantine state.

#[derive(Clone, Copy)]
pub(crate) enum RestartIntent {
    Ordinary,
    AccessibilityRecovery,
}

pub(crate) fn prepare(
    intent: RestartIntent,
    bundle_id: &str,
    mut command: impl FnMut(&str, &[&str]),
) {
    match intent {
        RestartIntent::Ordinary => {}
        RestartIntent::AccessibilityRecovery => {
            command("/usr/bin/tccutil", &["reset", "Accessibility", bundle_id]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(intent: RestartIntent, bundle_id: &str) -> Vec<(String, Vec<String>)> {
        let mut commands = Vec::new();
        prepare(intent, bundle_id, |program, arguments| {
            commands.push((
                program.to_owned(),
                arguments.iter().map(|value| (*value).to_owned()).collect(),
            ));
        });
        commands
    }

    #[test]
    fn ordinary_restart_runs_no_permission_or_quarantine_commands() {
        assert!(commands(RestartIntent::Ordinary, "com.example.fixture").is_empty());
    }

    #[test]
    fn explicit_recovery_only_resets_accessibility_for_the_requested_bundle() {
        assert_eq!(
            commands(RestartIntent::AccessibilityRecovery, "com.example.fixture"),
            vec![(
                "/usr/bin/tccutil".to_owned(),
                vec![
                    "reset".to_owned(),
                    "Accessibility".to_owned(),
                    "com.example.fixture".to_owned(),
                ],
            )]
        );
    }
}

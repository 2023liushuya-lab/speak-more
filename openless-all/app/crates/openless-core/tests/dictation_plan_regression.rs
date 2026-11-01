//! Captured synthetic provider responses, replayed without credentials or API calls.
use openless_core::dictation_plan::render_for_transcript;
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    id: String,
    transcript: String,
    provider_response: String,
    expected: String,
}

#[test]
fn synthetic_provider_regressions_preserve_final_intent_and_language() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures/dictation_plans.json")).unwrap();
    for case in cases {
        assert_eq!(
            render_for_transcript(&case.provider_response, &case.transcript).unwrap(),
            case.expected,
            "{}",
            case.id,
        );
    }
}

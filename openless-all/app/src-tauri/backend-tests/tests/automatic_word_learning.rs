use openless_core::host_document::{
    automatic_learning_is_safe, learned_rules_with_max_chars, ObservedInsertion,
};

#[test]
fn confirmed_zip_to_vip_edit_recovers_the_full_word_and_passes_learning_policy() {
    let inserted = "项目代号是 ZIP，明天继续处理。";
    let edited = "项目代号是 VIP，明天继续处理。";
    assert!(ObservedInsertion::delivered("", inserted, inserted));
    let mut observed = ObservedInsertion::new(inserted.into(), inserted).unwrap();
    let mut saved = Vec::new();
    assert!(observed.observe(edited, |edit| {
        let rules = learned_rules_with_max_chars(&edit, 12);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].pattern, "ZIP");
        assert_eq!(rules[0].replacement, "VIP");
        assert!(automatic_learning_is_safe(&edit, &rules[0]));
        saved.push(rules[0].replacement.clone());
        true
    }));
    assert_eq!(saved, ["VIP"]);
}

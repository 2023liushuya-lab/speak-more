//! Fail closed until this fork owns its update feed and three-document sync schema.
//! Deliberately not a preference: user/imported settings cannot enable upstream services.
pub(crate) const ISOLATED_ACCEPTANCE_BUILD: bool = true;

pub(crate) fn require_updater() -> Result<(), String> {
    if ISOLATED_ACCEPTANCE_BUILD {
        return Err(
            "Voice Input Dev: updates unavailable until an independent feed is configured".into(),
        );
    }
    Ok(())
}

pub(crate) fn require_cloud_sync() -> Result<(), openless_core::BackendError> {
    if ISOLATED_ACCEPTANCE_BUILD {
        return Err(openless_core::BackendError::new(
            openless_core::BackendErrorCode::Unsupported,
            "Voice Input Dev: cloud sync unavailable until the three-document schema is configured",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn acceptance_services_fail_closed() {
        assert!(super::require_updater().is_err());
        assert_eq!(
            super::require_cloud_sync().unwrap_err().code,
            openless_core::BackendErrorCode::Unsupported
        );
    }
}

//! The helper's notifier outside the helper's bundle. Every test process is a bare executable,
//! so the platform's notifier must be the silent one and nothing may reach the notification
//! framework, which ends a process without a bundle with an Objective-C exception
//! (decision 0009), and that notifier opens, withdraws and lists nothing. No test here posts a
//! notification, withdraws one, asks for permission, opens the app or shows anything; posting, the permission dialog, a click and
//! `app.open` reaching the app are the owner's runs on a signed build.

#[cfg(target_os = "macos")]
mod macos {
    use overcoil_platform_macos::notify::{Notifications, NotifyError, main_bundle_identifier};
    use overcoil_runtime::notifications::{ITEM_URL_PREFIX, waiting_run};
    use overcoil_runtime::platform::{RUNTIME_IDENTIFIER, notifications};

    #[test]
    #[ignore]
    fn outside_the_helpers_bundle_nothing_reaches_the_notification_framework() {
        assert_eq!(
            main_bundle_identifier(),
            None,
            "a test binary is not a bundle"
        );
        assert!(matches!(
            Notifications::for_bundle(RUNTIME_IDENTIFIER, ITEM_URL_PREFIX),
            Err(NotifyError::NotBundled)
        ));
        let platform = notifications();
        assert!(
            !platform.needs_main_thread,
            "only the helper serves the main thread"
        );
        // The silent notifier says this process is no helper.
        assert_eq!(
            platform.notifier.state(),
            Some(overcoil_runtime::notifications::NotificationState::Unavailable)
        );
        // The silent notifier takes a notice and does nothing with it.
        platform.notifier.post(&waiting_run(
            "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "Greet",
            None,
        ));
        // Nor does it open the app at an item, so `app.open` answers `app_unavailable`.
        assert!(!platform.notifier.open("run_01j8x4a0b2c4d6e8f0g2h4j6k8"));
        // It takes nothing back, since it posted nothing, and lists nothing delivered, so a start
        // withdraws nothing.
        platform
            .notifier
            .withdraw(&["run_01j8x4a0b2c4d6e8f0g2h4j6k8".to_owned()]);
        assert_eq!(platform.notifier.delivered(), None);
    }
}

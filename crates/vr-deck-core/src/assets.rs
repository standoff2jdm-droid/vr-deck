//! Compile-time embedded assets (app SVG icon, WayVR default config, and all bundled WiVRn/WayVR patches).

pub const APP_ICON_SVG: &str = include_str!("../../../assets/vr-deck.svg");
pub const WAYVR_DEFAULT_CONFIG_JSON5: &str =
    include_str!("../../../assets/wayvr-default-config.json5");

pub struct BundledPatch {
    pub name: &'static str,
    pub content: &'static str,
}

pub const WAYVR_PATCHES: &[BundledPatch] = &[
    BundledPatch {
        name: "0001-fix-openxr-refresh-watch_id-and-freeze-game-input-po.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0001-fix-openxr-refresh-watch_id-and-freeze-game-input-po.patch"
        ),
    },
    BundledPatch {
        name: "0002-feat-keyboard-sync-VR-keyboard-layouts-with-KDE-org..patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0002-feat-keyboard-sync-VR-keyboard-layouts-with-KDE-org..patch"
        ),
    },
    BundledPatch {
        name: "0003-feat-quest-default-Quest-2-3-bindings-all-monitors-i.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0003-feat-quest-default-Quest-2-3-bindings-all-monitors-i.patch"
        ),
    },
    BundledPatch {
        name: "0004-feat-wayvr-disable-gaze-follow-by-default-label-EN-R.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0004-feat-wayvr-disable-gaze-follow-by-default-label-EN-R.patch"
        ),
    },
    BundledPatch {
        name: "0005-feat-i18n-register-Russian-ru-in-wlx-common-Language.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0005-feat-i18n-register-Russian-ru-in-wlx-common-Language.patch"
        ),
    },
    BundledPatch {
        name: "0006-fix-wayvr-save-timezones-map-ru-to-ru_RU-locale-and-.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0006-fix-wayvr-save-timezones-map-ru-to-ru_RU-locale-and-.patch"
        ),
    },
    BundledPatch {
        name: "0007-fix-wayvr-use-exec-on-restart-to-preserve-systemd-cg.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0007-fix-wayvr-use-exec-on-restart-to-preserve-systemd-cg.patch"
        ),
    },
    BundledPatch {
        name: "0008-feat-wayvr-send-apps-to-host-desktop-from-menu-and-o.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0008-feat-wayvr-send-apps-to-host-desktop-from-menu-and-o.patch"
        ),
    },
    BundledPatch {
        name: "0009-feat-wayvr-auto-detect-RU-locale-smart-RU-timezones-.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0009-feat-wayvr-auto-detect-RU-locale-smart-RU-timezones-.patch"
        ),
    },
    BundledPatch {
        name: "0010-fix-dash-frontend-prevent-empty-range-panic-in-get_s.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0010-fix-dash-frontend-prevent-empty-range-panic-in-get_s.patch"
        ),
    },
    BundledPatch {
        name: "0011-fix-wayvr-fix-mouse-after-minimize-watch-alignment-h.patch",
        content: include_str!(
            "../../../assets/patches/wayvr/0011-fix-wayvr-fix-mouse-after-minimize-watch-alignment-h.patch"
        ),
    },
];

pub const WIVRN_PATCHES: &[BundledPatch] = &[
    BundledPatch {
        name: "0001-perf-nvenc-fast-single-pass-default-and-env-override.patch",
        content: include_str!(
            "../../../assets/patches/wivrn/0001-perf-nvenc-fast-single-pass-default-and-env-override.patch"
        ),
    },
    BundledPatch {
        name: "0002-perf-compositor-encode-left-and-right-eyes-in-parall.patch",
        content: include_str!(
            "../../../assets/patches/wivrn/0002-perf-compositor-encode-left-and-right-eyes-in-parall.patch"
        ),
    },
];

pub fn bundled_patches(component: &str) -> &'static [BundledPatch] {
    match component {
        "wayvr" => WAYVR_PATCHES,
        "wivrn" => WIVRN_PATCHES,
        _ => &[],
    }
}

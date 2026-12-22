//! Automatic installer/builder orchestration for WiVRn, WayVR, SlimeVR, VRCX-0, xrizer, and Steam VDF.

use crate::assets::{bundled_patches, BundledPatch};
use crate::config::{quote_desktop_exec_arg, AppConfig};
use crate::games::{
    apply_game_steam_launch_options, ensure_isolated_vrpath, isolate_global_openvr, load_games,
    save_games, sync_discovered_vr_games,
};
use crate::headset::install_scrcpy;
use crate::paths::{atomic_write_text, expand_tilde, find_xrizer_dir, home_dir, openvr_paths_file, which};
use crate::performance::{apply_wivrn_performance_config, has_wivrn_cap_sys_nice};
use crate::preflight::{
    check_firewall, detect_distro_id, detect_gpu_vendor, is_rapl_readable, pkg_hint, resolve_bin,
    systemd_unit_active, ufw_allows_wivrn,
};
use crate::vr_session::{ensure_wayvr_default_settings, write_compact_wivrn_session_sh};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

// (check_kind, probe_key, arch_pkg, debian_pkg)
const WIVRN_BUILD_DEPS: &[(&str, &str, &str, &str)] = &[
    ("tool", "git", "git", "git"),
    ("tool", "cmake", "cmake", "cmake"),
    ("tool", "ninja", "ninja", "ninja-build"),
    ("tool", "pkg-config", "pkgconf", "pkg-config"),
    ("tool", "glslangValidator", "glslang", "glslang-tools"),
    ("tool", "gdbus-codegen", "glib2-devel", "libglib2.0-dev-bin"),
    ("tool", "msgfmt", "gettext", "gettext"),
    ("tool", "adb", "android-tools", "adb"),
    ("path", "/usr/include/vulkan/vulkan.h", "vulkan-headers", "libvulkan-dev"),
    ("pc", "vulkan", "vulkan-icd-loader", "libvulkan-dev"),
    ("pc", "openssl", "openssl", "libssl-dev"),
    ("pc", "libavcodec", "ffmpeg", "libavcodec-dev"),
    ("pc", "libdrm", "libdrm", "libdrm-dev"),
    ("pc", "x264", "x264", "libx264-dev"),
    ("pc", "avahi-client", "avahi", "libavahi-client-dev"),
    ("pc", "avahi-glib", "avahi", "libavahi-glib-dev"),
    ("pc", "libnotify", "libnotify", "libnotify-dev"),
    ("pc", "librsvg-2.0", "librsvg", "librsvg2-dev"),
    ("pc", "libarchive", "libarchive", "libarchive-dev"),
    ("pc", "libpng", "libpng", "libpng-dev"),
    ("pc", "libpipewire-0.3", "libpipewire", "libpipewire-0.3-dev"),
    ("pc", "libsystemd", "systemd-libs", "libsystemd-dev"),
    ("pc", "hidapi-libusb", "hidapi", "libhidapi-dev"),
    ("pc", "libusb-1.0", "libusb", "libusb-1.0-0-dev"),
    ("pc", "libva", "libva", "libva-dev"),
    ("pc", "xcb-randr", "libxcb", "libxcb-randr0-dev"),
    ("pc", "x11-xcb", "libx11", "libx11-xcb-dev"),
    ("pc", "egl", "libglvnd", "libegl-dev"),
    ("path", "/usr/include/boost/version.hpp", "boost", "libboost-all-dev"),
    ("path", "/usr/include/eigen3/Eigen/Core", "eigen", "libeigen3-dev"),
    ("path", "/usr/include/nlohmann/json.hpp", "nlohmann-json", "nlohmann-json3-dev"),
    ("path", "/usr/include/CLI/CLI.hpp", "cli11", "libcli11-dev"),
    ("cmake", "ECM", "extra-cmake-modules", "extra-cmake-modules"),
    ("cmake", "QCoro6", "qcoro", "qcoro-qt6-dev"),
    ("cmake", "KF6Kirigami", "kirigami", "libkirigami-dev"),
    ("cmake", "KF6I18n", "ki18n", "libkf6i18n-dev"),
    ("cmake", "KF6CoreAddons", "kcoreaddons", "libkf6coreaddons-dev"),
    ("cmake", "KF6QQC2DesktopStyle", "qqc2-desktop-style", "libkf6qqc2desktopstyle-dev"),
    ("cmake", "KF6IconThemes", "kiconthemes", "libkf6iconthemes-dev"),
    ("cmake", "Qt6Core", "qt6-base", "qt6-base-dev"),
    ("cmake", "Qt6QuickControls2", "qt6-declarative", "qt6-declarative-dev"),
    ("qml", "org/kde/kirigamiaddons/formcard/qmldir", "kirigami-addons", "qml6-module-org-kde-kirigamiaddons-formcard"),
];

const WAYVR_BUILD_DEPS: &[(&str, &str, &str, &str)] = &[
    ("tool", "git", "git", "git"),
    ("tool", "cargo", "rust", "cargo"),
    ("tool", "clang", "clang", "clang"),
    ("tool", "cmake", "cmake", "cmake"),
    ("tool", "pkg-config", "pkgconf", "pkg-config"),
    ("tool", "glslc", "shaderc", "glslc"),
    ("path", "/usr/include/vulkan/vulkan.h", "vulkan-headers", "libvulkan-dev"),
    ("pc", "xkbcommon", "libxkbcommon", "libxkbcommon-dev"),
    ("pc", "xkbcommon-x11", "libxkbcommon-x11", "libxkbcommon-x11-dev"),
    ("pc", "libpipewire-0.3", "libpipewire", "libpipewire-0.3-dev"),
    ("pc", "dbus-1", "dbus", "libdbus-1-dev"),
    ("pc", "openxr", "openxr", "libopenxr-dev"),
    ("pc", "openvr", "openvr", "libopenvr-dev"),
    ("pc", "dav1d", "dav1d", "libdav1d-dev"),
    ("pc", "alsa", "alsa-lib", "libasound2-dev"),
    ("pc", "fontconfig", "fontconfig", "libfontconfig-dev"),
    ("pc", "libinput", "libinput", "libinput-dev"),
    ("pc", "libudev", "systemd-libs", "libudev-dev"),
    ("pc", "xrandr", "libxrandr", "libxrandr-dev"),
    ("pc", "xcb", "libxcb", "libxcb-glx0-dev"),
    ("pc", "x11", "libx11", "libx11-dev"),
    ("pc", "xext", "libxext", "libxext-dev"),
    ("pc", "wayland-client", "wayland", "libwayland-dev"),
    ("pc", "egl", "libglvnd", "libegl-dev"),
    ("tool", "xwayland-satellite", "xwayland-satellite", "xwayland-satellite"),
];

const VRCX0_BUILD_DEPS: &[(&str, &str, &str, &str)] = &[
    ("tool", "git", "git", "git"),
    ("tool", "node", "nodejs", "nodejs"),
    ("tool", "npm", "npm", "npm"),
    ("tool", "cargo", "rust", "cargo"),
    ("tool", "clang", "clang", "clang"),
    ("pc", "webkit2gtk-4.1", "webkit2gtk-4.1", "libwebkit2gtk-4.1-dev"),
    ("pc", "gtk+-3.0", "gtk3", "libgtk-3-dev"),
    ("pc", "ayatana-appindicator3-0.1", "libayatana-appindicator", "libayatana-appindicator3-dev"),
    ("pc", "librsvg-2.0", "librsvg", "librsvg2-dev"),
    ("pc", "openssl", "openssl", "libssl-dev"),
];

const RUNTIME_DEPS: &[(&str, &str, &str, &str)] = &[
    ("tool", "adb", "android-tools", "adb"),
    ("tool", "setcap", "libcap", "libcap2-bin"),
    ("tool", "pactl", "libpulse", "pulseaudio-utils"),
];

const BLE_RUNTIME_DEPS: &[(&str, &str, &str, &str)] = &[("tool", "bluetoothctl", "bluez-utils", "bluez")];

fn deps_table(name: &str) -> &'static [(&'static str, &'static str, &'static str, &'static str)] {
    match name {
        "wivrn" => WIVRN_BUILD_DEPS,
        "wayvr" => WAYVR_BUILD_DEPS,
        "vrcx0" => VRCX0_BUILD_DEPS,
        "runtime" => RUNTIME_DEPS,
        "ble" => BLE_RUNTIME_DEPS,
        _ => &[],
    }
}

fn fedora_pkg_override(arch_pkg: &str) -> &str {
    match arch_pkg {
        "ninja" => "ninja-build",
        "pkgconf" => "pkgconf-pkg-config",
        "vulkan-icd-loader" => "vulkan-loader-devel",
        "openssl" => "openssl-devel",
        "ffmpeg" => "ffmpeg-free-devel",
        "libdrm" => "libdrm-devel",
        "x264" => "x264-devel",
        "avahi" => "avahi-devel",
        "libnotify" => "libnotify-devel",
        "librsvg" => "librsvg2-devel",
        "libarchive" => "libarchive-devel",
        "libpng" => "libpng-devel",
        "libpipewire" => "pipewire-devel",
        "systemd-libs" => "systemd-devel",
        "hidapi" => "hidapi-devel",
        "libusb" => "libusbx-devel",
        "libva" => "libva-devel",
        "libxcb" => "libxcb-devel",
        "libx11" => "libX11-devel",
        "libglvnd" => "mesa-libEGL-devel",
        "boost" => "boost-devel",
        "eigen" => "eigen3-devel",
        "nlohmann-json" => "nlohmann-json-devel",
        "cli11" => "cli11-devel",
        "qcoro" => "qcoro-qt6-devel",
        "kirigami" => "kf6-kirigami-devel",
        "ki18n" => "kf6-ki18n-devel",
        "kcoreaddons" => "kf6-kcoreaddons-devel",
        "qqc2-desktop-style" => "kf6-qqc2-desktop-style",
        "kiconthemes" => "kf6-kiconthemes-devel",
        "qt6-base" => "qt6-qtbase-devel",
        "qt6-declarative" => "qt6-qtdeclarative-devel",
        "kirigami-addons" => "kf6-kirigami-addons",
        "shaderc" => "glslc",
        "libxkbcommon" => "libxkbcommon-devel",
        "libxkbcommon-x11" => "libxkbcommon-x11-devel",
        "dbus" => "dbus-devel",
        "openxr" => "openxr-devel",
        "openvr" => "openvr-devel",
        "dav1d" => "dav1d-devel",
        "alsa-lib" => "alsa-lib-devel",
        "fontconfig" => "fontconfig-devel",
        "libinput" => "libinput-devel",
        "libxrandr" => "libXrandr-devel",
        "libxext" => "libXext-devel",
        "wayland" => "wayland-devel",
        "webkit2gtk-4.1" => "webkit2gtk4.1-devel",
        "libpulse" => "pulseaudio-utils",
        "bluez-utils" => "bluez",
        "gtk3" => "gtk3-devel",
        "libayatana-appindicator" => "libayatana-appindicator-gtk3-devel",
        other => other,
    }
}

pub fn is_immutable_distro() -> bool {
    Path::new("/run/ostree-booted").exists()
}

pub fn build_deps_supported(distro: Option<&str>) -> bool {
    let d = distro
        .map(str::to_string)
        .unwrap_or_else(detect_distro_id);
    matches!(d.as_str(), "arch" | "debian" | "fedora")
}

fn pkg_for_distro<'a>(distro: &str, arch_pkg: &'a str, deb_pkg: &'a str) -> &'a str {
    match distro {
        "arch" => arch_pkg,
        "debian" => deb_pkg,
        _ => fedora_pkg_override(arch_pkg),
    }
}

fn dep_present(kind: &str, key: &str) -> bool {
    match kind {
        "tool" => which(key).is_some(),
        "path" => Path::new(key).exists(),
        "pc" => which("pkg-config").is_some_and(|pc| {
            Command::new(pc)
                .args(["--exists", key])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        }),
        "cmake" => [
            "/usr/lib/cmake",
            "/usr/lib64/cmake",
            "/usr/share/cmake",
            "/usr/share",
            "/usr/lib/x86_64-linux-gnu/cmake",
            "/usr/lib/aarch64-linux-gnu/cmake",
        ]
        .iter()
        .any(|r| Path::new(r).join(key).exists()),
        "qml" => [
            "/usr/lib/qt6/qml",
            "/usr/lib64/qt6/qml",
            "/usr/lib/x86_64-linux-gnu/qt6/qml",
            "/usr/lib/aarch64-linux-gnu/qt6/qml",
        ]
        .iter()
        .any(|r| Path::new(r).join(key).exists()),
        _ => true,
    }
}

pub fn find_missing_build_deps(
    components: &[&str],
    distro: Option<&str>,
) -> (Vec<String>, String) {
    let dist = distro
        .map(str::to_string)
        .unwrap_or_else(detect_distro_id);
    if !build_deps_supported(Some(&dist))
        || std::env::var_os("CMAKE_PREFIX_PATH").is_some_and(|v| !v.is_empty())
    {
        return (Vec::new(), String::new());
    }
    let mut missing = Vec::new();
    for &name in components {
        for &(kind, key, arch_pkg, deb_pkg) in deps_table(name) {
            if !dep_present(kind, key) {
                let pkg = pkg_for_distro(&dist, arch_pkg, deb_pkg).to_string();
                if !missing.contains(&pkg) {
                    missing.push(pkg);
                }
            }
        }
    }
    if missing.is_empty() {
        return (Vec::new(), String::new());
    }
    let joined = missing.join(" ");
    let hint = if dist == "fedora" && is_immutable_distro() {
        format!("sudo rpm-ostree install {joined} && sudo systemctl reboot")
    } else {
        pkg_hint(&dist, &joined, &joined, &joined)
    };
    (missing, hint)
}

fn tail_hint(tail: &VecDeque<String>) -> String {
    let picked: Vec<&str> = tail
        .iter()
        .rev()
        .take(8)
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect();
    if picked.is_empty() {
        return String::new();
    }
    let ordered: Vec<&str> = picked.into_iter().rev().collect();
    format!("\nLast output:\n  {}", ordered.join("\n  "))
}

fn run_stream(
    cmd_args: &[String],
    cwd: Option<&Path>,
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
    mut tail: Option<&mut VecDeque<String>>,
) -> i32 {
    if cmd_args.is_empty() {
        return 1;
    }
    log_cb(&format!("$ {}", cmd_args.join(" ")));
    let mut cmd = Command::new(&cmd_args[0]);
    cmd.args(&cmd_args[1..]);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.env("CARGO_NET_GIT_FETCH_WITH_CLI", "true")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("CMAKE_POLICY_VERSION_MINIMUM", "3.5")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if Path::new("/usr/lib/libshaderc_combined.a").exists()
        || Path::new("/usr/lib/libshaderc_shared.so").exists()
    {
        if std::env::var_os("SHADERC_LIB_DIR").is_none() {
            cmd.env("SHADERC_LIB_DIR", "/usr/lib");
        }
    }
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("cannot execute {}: {e}", cmd_args[0]);
            log_cb(&format!("[error] {msg}"));
            if let Some(t) = tail.as_deref_mut() {
                t.push_back(msg);
            }
            return 127;
        }
    };

    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let out_reader = child.stdout.take().map(|out| {
        let tx_c = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx_c.send(line);
            }
        })
    });
    let err_reader = child.stderr.take().map(|err| {
        let tx_c = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx_c.send(line);
            }
        })
    });
    drop(tx);

    let pid = child.id() as libc::pid_t;
    let mut cancelled = false;
    loop {
        if stop_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
            cancelled = true;
            unsafe {
                libc::killpg(pid, libc::SIGTERM);
            }
            std::thread::sleep(Duration::from_millis(300));
            let _ = child.kill();
            break;
        }
        match rx.recv_timeout(Duration::from_millis(120)) {
            Ok(line) => {
                log_cb(&line);
                if let Some(t) = tail.as_deref_mut() {
                    if t.len() >= 60 {
                        t.pop_front();
                    }
                    t.push_back(line);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    while let Ok(line) = rx.try_recv() {
                        log_cb(&line);
                        if let Some(t) = tail.as_deref_mut() {
                            if t.len() >= 60 {
                                t.pop_front();
                            }
                            t.push_back(line);
                        }
                    }
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let status = child.wait();
    if let Some(h) = out_reader {
        let _ = h.join();
    }
    if let Some(h) = err_reader {
        let _ = h.join();
    }
    if cancelled {
        return -1;
    }
    status.ok().and_then(|s| s.code()).unwrap_or(-1)
}

pub fn install_build_deps(
    components: &[&str],
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> (bool, String) {
    let dist = detect_distro_id();
    let (missing, hint) = find_missing_build_deps(components, Some(&dist));
    if missing.is_empty() {
        return if !build_deps_supported(Some(&dist)) {
            (
                true,
                "Automatic package checks are not available on this distribution; see the README for build packages.".into(),
            )
        } else {
            (true, "All build dependencies are already installed.".into())
        };
    }
    if is_immutable_distro() {
        return (
            false,
            format!("Immutable system detected. Install the packages, then reboot:\n{hint}"),
        );
    }
    if !build_deps_supported(Some(&dist)) {
        return (
            false,
            format!("Automatic installation is not available on {dist}. Install manually:\n{hint}"),
        );
    }
    if which("pkexec").is_none() {
        return (
            false,
            format!("pkexec is not installed. Run this command manually:\n{hint}"),
        );
    }
    let mut cmd: Vec<String> = match dist.as_str() {
        "arch" => vec!["pkexec", "pacman", "-S", "--needed", "--noconfirm"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        "debian" => vec![
            "pkexec",
            "env",
            "DEBIAN_FRONTEND=noninteractive",
            "apt-get",
            "install",
            "-y",
            "--no-install-recommends",
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
        _ => vec!["pkexec", "dnf", "install", "-y"]
            .into_iter()
            .map(str::to_string)
            .collect(),
    };
    cmd.extend(missing.iter().cloned());

    log_cb(&format!(
        "[deps] installing {} package(s): {}",
        missing.len(),
        missing.join(" ")
    ));
    let mut tail = VecDeque::new();
    let rc = run_stream(&cmd, None, log_cb, stop_flag, Some(&mut tail));
    if rc != 0 {
        return (
            false,
            format!(
                "Package installation failed (exit {rc}).{}\nRun this command manually:\n{hint}",
                tail_hint(&tail)
            ),
        );
    }
    let (remaining, _) = find_missing_build_deps(components, Some(&dist));
    if !remaining.is_empty() {
        return (
            false,
            format!("Still missing after installation: {}", remaining.join(", ")),
        );
    }
    (true, "Build dependencies installed.".into())
}

fn require_build_deps(components: &[&str], log_cb: &dyn Fn(&str)) -> (bool, String) {
    let (missing, hint) = find_missing_build_deps(components, None);
    if missing.is_empty() {
        return (true, String::new());
    }
    let label = components.join("+");
    log_cb(&format!(
        "[deps] missing {label} build packages: {}",
        missing.join(", ")
    ));
    log_cb(&format!("[deps] install command: {hint}"));
    (
        false,
        format!("Missing build packages ({}). Run:\n{hint}", missing.join(", ")),
    )
}

fn patches_digest(patches: &[BundledPatch]) -> String {
    let mut hasher = Sha256::new();
    for p in patches {
        hasher.update(p.name.as_bytes());
        hasher.update([0u8]);
        hasher.update(p.content.as_bytes());
        hasher.update([0u8]);
    }
    hex::encode(hasher.finalize())
}

fn clone_or_update(
    url: &str,
    branch_or_tag: &str,
    dest: &Path,
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> bool {
    if let Some(p) = dest.parent() {
        let _ = fs::create_dir_all(p);
    }
    if !dest.join(".git").exists() {
        let cmd: Vec<String> = [
            "git",
            "clone",
            "--depth",
            "50",
            "--branch",
            branch_or_tag,
            url,
            &dest.to_string_lossy(),
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        return run_stream(&cmd, None, log_cb, stop_flag, None) == 0;
    }
    let silent = |_: &str| {};
    let _ = run_stream(
        &["git".into(), "am".into(), "--abort".into()],
        Some(dest),
        &silent,
        None,
        None,
    );
    let _ = run_stream(
        &["git".into(), "reset".into(), "--hard".into()],
        Some(dest),
        &silent,
        None,
        None,
    );
    let _ = run_stream(
        &["git".into(), "clean".into(), "-fd".into()],
        Some(dest),
        &silent,
        None,
        None,
    );
    let fetch_cmd: Vec<String> = ["git", "fetch", "--depth", "50", "origin", branch_or_tag]
        .into_iter()
        .map(str::to_string)
        .collect();
    if run_stream(&fetch_cmd, Some(dest), log_cb, stop_flag, None) != 0 {
        return false;
    }
    let co_cmd: Vec<String> = ["git", "checkout", "-B", "main", "FETCH_HEAD"]
        .into_iter()
        .map(str::to_string)
        .collect();
    run_stream(&co_cmd, Some(dest), log_cb, stop_flag, None) == 0
}

fn apply_embedded_patches(
    repo_dir: &Path,
    patches: &[BundledPatch],
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> bool {
    let tmp_dir = repo_dir.join(".vr-deck-patches");
    let _ = fs::create_dir_all(&tmp_dir);
    let mut ok = true;
    for patch in patches {
        let pfile = tmp_dir.join(patch.name);
        if fs::write(&pfile, patch.content).is_err() {
            ok = false;
            break;
        }
        let cmd: Vec<String> = [
            "git",
            "-c",
            "user.name=vr-deck",
            "-c",
            "user.email=vr-deck@users.noreply.github.com",
            "am",
            "--3way",
            &pfile.to_string_lossy(),
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let rc = run_stream(&cmd, Some(repo_dir), log_cb, stop_flag, None);
        if rc != 0 {
            let silent = |_: &str| {};
            let _ = run_stream(
                &["git".into(), "am".into(), "--abort".into()],
                Some(repo_dir),
                &silent,
                None,
                None,
            );
            log_cb(&format!("[error] patch failed: {}", patch.name));
            ok = false;
            break;
        }
    }
    let _ = fs::remove_dir_all(&tmp_dir);
    ok
}

fn ensure_rust_toolchain(log_cb: &dyn Fn(&str), stop_flag: Option<&AtomicBool>) -> (bool, String) {
    if which("cargo").is_none() {
        return (false, "Missing build tool: cargo (install rust or rustup)".into());
    }
    let ok = Command::new("cargo")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        return (true, String::new());
    }
    if which("rustup").is_some() {
        log_cb("[rust] no default toolchain configured; running: rustup default stable");
        if run_stream(
            &["rustup".into(), "default".into(), "stable".into()],
            None,
            log_cb,
            stop_flag,
            None,
        ) == 0
        {
            return (true, String::new());
        }
        return (
            false,
            "Failed to initialize rustup toolchain (run: rustup default stable)".into(),
        );
    }
    (false, "cargo is present but not runnable (run: rustup default stable)".into())
}

pub fn find_aur_helper() -> Option<String> {
    for helper in ["yay", "paru", "trizen", "pikaur", "aura"] {
        if which(helper).is_some() {
            return Some(helper.to_string());
        }
    }
    None
}

pub fn check_aur_package(pkg_name: &str) -> (bool, String) {
    let url = format!("https://aur.archlinux.org/rpc/v5/info?arg[]={pkg_name}");
    match ureq::get(&url)
        .set("User-Agent", "vr-deck")
        .timeout(Duration::from_secs(6))
        .call()
    {
        Ok(resp) => match resp.into_json::<serde_json::Value>() {
            Ok(data) => {
                let count = data.get("resultcount").and_then(|v| v.as_u64()).unwrap_or(0);
                let ver = data
                    .get("results")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|r| r.get("Version"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("available");
                if count > 0 {
                    (true, ver.to_string())
                } else {
                    (false, format!("AUR package '{pkg_name}' not found"))
                }
            }
            Err(e) => (false, format!("AUR check failed for '{pkg_name}': {e}")),
        },
        Err(e) => (false, format!("AUR check failed for '{pkg_name}': {e}")),
    }
}

pub fn install_wayvr(
    mode: &str,
    cfg: &AppConfig,
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> (bool, String) {
    let (ok_d, msg_d) = require_build_deps(&["wayvr"], log_cb);
    if !ok_d {
        return (false, msg_d);
    }
    if which("git").is_none() {
        return (false, "Missing build tool: git".into());
    }
    let (ok_r, msg_r) = ensure_rust_toolchain(log_cb, stop_flag);
    if !ok_r {
        return (false, msg_r);
    }

    let local_repo = home_dir().join(".local/src/wayvr");
    let repo_dir = if mode == "patched" && local_repo.join("Cargo.toml").exists() {
        log_cb(&format!("[wayvr] building patched local repo {}...", local_repo.display()));
        local_repo
    } else {
        let dir = home_dir().join(".local/src").join(if mode == "patched" {
            "wayvr-patched"
        } else {
            "wayvr-stock"
        });
        if mode == "patched" {
            let patches = bundled_patches("wayvr");
            let digest = patches_digest(patches);
            let marker = dir.join(".vr-deck-patched");
            let marker_ok = marker.is_file()
                && fs::read_to_string(&marker)
                    .map(|s| s.trim() == digest)
                    .unwrap_or(false);
            if !dir.join("Cargo.toml").exists() || !marker_ok {
                if !clone_or_update(
                    "https://github.com/wayvr-org/wayvr.git",
                    "main",
                    &dir,
                    log_cb,
                    stop_flag,
                ) {
                    return (false, "Failed to clone WayVR upstream".into());
                }
                if !apply_embedded_patches(&dir, patches, log_cb, stop_flag) {
                    log_cb("[wayvr] upstream moved past bundled patches; falling back to standoff2jdm-droid/wayvr fork...");
                    if !clone_or_update(
                        "https://github.com/standoff2jdm-droid/wayvr.git",
                        "main",
                        &dir,
                        log_cb,
                        stop_flag,
                    ) {
                        return (
                            false,
                            "Failed to apply WayVR patches or clone patched WayVR fork".into(),
                        );
                    }
                }
                let _ = atomic_write_text(&marker, &format!("{digest}\n"), 0o644, None);
            } else {
                log_cb(&format!("[wayvr] using prepared patched repo {}", dir.display()));
            }
        } else if !clone_or_update(
            "https://github.com/wayvr-org/wayvr.git",
            "main",
            &dir,
            log_cb,
            stop_flag,
        ) {
            return (false, "Failed to clone WayVR upstream".into());
        }
        dir
    };

    log_cb("[wayvr] Cargo fetching & compiling (first build fetches OpenVR headers; wait a few minutes)...");
    let mut tail = VecDeque::new();
    let mut rc = run_stream(
        &[
            "cargo".into(),
            "build".into(),
            "--release".into(),
            "--all-features".into(),
        ],
        Some(&repo_dir),
        log_cb,
        stop_flag,
        Some(&mut tail),
    );
    if rc != 0 && !stop_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
        log_cb("[wayvr] --all-features failed (likely whisper-rs Vulkan shaders); retrying core WayVR features...");
        tail.clear();
        rc = run_stream(
            &[
                "cargo".into(),
                "build".into(),
                "--release".into(),
                "--bin".into(),
                "wayvr".into(),
                "--no-default-features".into(),
                "--features".into(),
                "openvr,openxr,osc,wayland,x11".into(),
            ],
            Some(&repo_dir),
            log_cb,
            stop_flag,
            Some(&mut tail),
        );
    }
    if rc != 0 {
        return (false, format!("WayVR cargo build failed.{}", tail_hint(&tail)));
    }

    let built = repo_dir.join("target/release/wayvr");
    if !built.is_file() {
        return (
            false,
            format!("WayVR build finished but the binary is missing at {}", built.display()),
        );
    }
    let dest = expand_tilde(&cfg.wayvr_bin);
    if let Some(p) = dest.parent() {
        let _ = fs::create_dir_all(p);
    }
    let tmp = dest.with_extension("tmp");
    if let Err(e) = fs::copy(&built, &tmp)
        .and_then(|_| fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)))
        .and_then(|_| fs::rename(&tmp, &dest))
    {
        let _ = fs::remove_file(&tmp);
        return (false, format!("Cannot install WayVR to {}: {e}", dest.display()));
    }
    log_cb(&format!("[wayvr] installed -> {}", dest.display()));
    let (_ok, msg_def) = ensure_wayvr_default_settings(cfg, false);
    if !msg_def.is_empty() {
        log_cb(&format!("[wayvr] {msg_def}"));
    }
    (true, dest.to_string_lossy().to_string())
}

pub fn install_wivrn(
    mode: &str,
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> (bool, String) {
    let distro = detect_distro_id();
    if mode == "stock" {
        if resolve_bin("wivrn-server").is_some() && resolve_bin("wivrn-dashboard").is_some() {
            log_cb("[wivrn] WiVRn already installed");
            return (true, "wivrn already present".into());
        }
        if distro == "arch" {
            if let Some(helper) = find_aur_helper() {
                let rc = run_stream(
                    &[
                        helper.clone(),
                        "-S".into(),
                        "--needed".into(),
                        "--noconfirm".into(),
                        "wivrn-server".into(),
                        "wivrn-dashboard".into(),
                    ],
                    None,
                    log_cb,
                    stop_flag,
                    None,
                );
                return if rc == 0 {
                    (true, format!("Installed stock WiVRn via {helper}"))
                } else {
                    (false, format!("{helper} failed"))
                };
            }
        }
        return (
            false,
            "Install wivrn-server & wivrn-dashboard via your distro package manager or switch to Patched build.".into(),
        );
    }

    let (ok_d, msg_d) = require_build_deps(&["wivrn"], log_cb);
    if !ok_d {
        return (false, msg_d);
    }
    for tool in ["git", "cmake", "ninja"] {
        if which(tool).is_none() {
            return (false, format!("Missing build tool: {tool}"));
        }
    }

    let repo_dir = home_dir().join(".local/src/wivrn");
    let patched_marker = repo_dir.join(".vr-deck-patched");
    let patches = bundled_patches("wivrn");
    let digest = patches_digest(patches);
    let marker_ok = patched_marker.is_file()
        && fs::read_to_string(&patched_marker)
            .map(|s| matches!(s.trim(), "ok") || s.trim() == digest)
            .unwrap_or(false);

    if !repo_dir.join("CMakeLists.txt").exists() || !marker_ok {
        if !clone_or_update(
            "https://github.com/WiVRn/WiVRn.git",
            "v26.11",
            &repo_dir,
            log_cb,
            stop_flag,
        ) {
            return (false, "Failed to clone WiVRn".into());
        }
        if !apply_embedded_patches(&repo_dir, patches, log_cb, stop_flag) {
            return (false, "Failed to apply WiVRn patches".into());
        }
        let _ = atomic_write_text(&patched_marker, &format!("{digest}\n"), 0o644, None);
    } else {
        log_cb(&format!("[wivrn] using prepared patched repo {}", repo_dir.display()));
    }

    let gpu_vendor = detect_gpu_vendor();
    let nvenc_flag = if gpu_vendor == "nvidia" || gpu_vendor == "unknown" {
        "ON"
    } else {
        "OFF"
    };
    let build_dir = repo_dir.join("build");
    if build_dir.join("CMakeCache.txt").exists() && !build_dir.join("build.ninja").exists() {
        let _ = fs::remove_file(build_dir.join("CMakeCache.txt"));
        let _ = fs::remove_dir_all(build_dir.join("CMakeFiles"));
    }
    let prefix = home_dir().join(".local");
    let ovr_compat = format!(
        "{}:/opt/xrizer:/usr/local/lib/OpenComposite:/usr/lib/OpenComposite:/opt/OpenComposite:/opt/opencomposite:/opt/VapoR:/usr/local/lib/VapoR",
        home_dir().join(".local/share/xrizer").display()
    );

    let mut tail = VecDeque::new();
    let cfg_cmd: Vec<String> = vec![
        "cmake".into(),
        "-B".into(),
        build_dir.to_string_lossy().to_string(),
        "-G".into(),
        "Ninja".into(),
        "-DCMAKE_BUILD_TYPE=RelWithDebInfo".into(),
        "-DGIT_TAG=v26.11".into(),
        "-DWIVRN_BUILD_CLIENT=OFF".into(),
        "-DWIVRN_BUILD_SERVER=ON".into(),
        "-DWIVRN_BUILD_WIVRNCTL=ON".into(),
        "-DWIVRN_BUILD_DASHBOARD=ON".into(),
        "-DWIVRN_USE_VAAPI=ON".into(),
        "-DWIVRN_USE_X264=ON".into(),
        format!("-DWIVRN_USE_NVENC={nvenc_flag}"),
        "-DWIVRN_USE_VULKAN_ENCODE=ON".into(),
        "-DWIVRN_FEATURE_SOLARXR=ON".into(),
        format!("-DOVR_COMPAT_SEARCH_PATH={ovr_compat}"),
        format!("-DCMAKE_INSTALL_PREFIX={}", prefix.display()),
    ];
    if run_stream(&cfg_cmd, Some(&repo_dir), log_cb, stop_flag, Some(&mut tail)) != 0 {
        return (false, format!("WiVRn cmake configure failed.{}", tail_hint(&tail)));
    }
    tail.clear();
    if run_stream(
        &[
            "cmake".into(),
            "--build".into(),
            build_dir.to_string_lossy().to_string(),
        ],
        Some(&repo_dir),
        log_cb,
        stop_flag,
        Some(&mut tail),
    ) != 0
    {
        return (false, format!("WiVRn cmake build failed.{}", tail_hint(&tail)));
    }
    tail.clear();
    if run_stream(
        &[
            "cmake".into(),
            "--install".into(),
            build_dir.to_string_lossy().to_string(),
        ],
        Some(&repo_dir),
        log_cb,
        stop_flag,
        Some(&mut tail),
    ) != 0
    {
        return (false, format!("WiVRn cmake install failed.{}", tail_hint(&tail)));
    }
    (true, format!("Installed patched WiVRn into {}", prefix.display()))
}

fn download_github_asset(
    repo: &str,
    asset_match: &dyn Fn(&str) -> bool,
    dest: &Path,
    tag_label: &str,
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
    executable: bool,
) -> (bool, String) {
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    log_cb(&format!("[{tag_label}] checking latest GitHub release..."));
    let fname = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("asset");
    let tmp = dest.with_file_name(format!(".{fname}.tmp"));

    let res: anyhow::Result<String> = (|| {
        let resp = ureq::get(&api_url)
            .set("User-Agent", "vr-deck")
            .timeout(Duration::from_secs(15))
            .call()?;
        let release: serde_json::Value = resp.into_json()?;
        let dl_url = release
            .get("assets")
            .and_then(|v| v.as_array())
            .and_then(|assets| {
                assets.iter().find_map(|a| {
                    let name = a.get("name")?.as_str()?;
                    if asset_match(name) {
                        a.get("browser_download_url")?.as_str().map(str::to_string)
                    } else {
                        None
                    }
                })
            })
            .ok_or_else(|| anyhow::anyhow!("Matching asset not found in latest {repo} release"))?;

        if let Some(p) = dest.parent() {
            fs::create_dir_all(p)?;
        }
        log_cb(&format!("[{tag_label}] downloading {dl_url}..."));
        let dl_resp = ureq::get(&dl_url)
            .set("User-Agent", "vr-deck")
            .timeout(Duration::from_secs(120))
            .call()?;
        let total: u64 = dl_resp
            .header("Content-Length")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mut reader = dl_resp.into_reader();
        let mut dst = fs::File::create(&tmp)?;
        let mut buf = vec![0u8; 262_144];
        let mut read_bytes = 0u64;
        let mut last_bucket = -1i64;
        loop {
            if stop_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
                anyhow::bail!("Download cancelled");
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])?;
            read_bytes += n as u64;
            if total > 0 {
                let pct = (read_bytes * 100 / total) as i64;
                if pct / 10 != last_bucket {
                    last_bucket = pct / 10;
                    log_cb(&format!(
                        "[{tag_label}] downloaded {pct}% ({} MB)",
                        read_bytes / (1024 * 1024)
                    ));
                }
            }
        }
        dst.flush()?;
        drop(dst);
        if read_bytes == 0 {
            anyhow::bail!("{tag_label} download returned 0 bytes");
        }
        if executable {
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&tmp, dest)?;
        Ok(dest.to_string_lossy().to_string())
    })();

    match res {
        Ok(p) => (true, p),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            (false, format!("{tag_label} download failed: {e}"))
        }
    }
}

pub fn install_vrcx0(
    mode: &str,
    cfg: &mut AppConfig,
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> (bool, String) {
    if mode == "skip" {
        return (true, "Skipped VRCX-0".into());
    }
    if mode == "aur" {
        if detect_distro_id() != "arch" {
            return (
                false,
                "AUR package vrcx-0-bin is only supported on Arch-based distros".into(),
            );
        }
        let Some(helper) = find_aur_helper() else {
            return (false, "No AUR helper (yay/paru) found".into());
        };
        let (ok_aur, aur_info) = check_aur_package("vrcx-0-bin");
        if !ok_aur {
            return (false, aur_info);
        }
        log_cb(&format!(
            "[vrcx-0] installing vrcx-0-bin ({aur_info}) via {helper}..."
        ));
        let rc = run_stream(
            &[
                helper.clone(),
                "-S".into(),
                "--needed".into(),
                "--noconfirm".into(),
                "vrcx-0-bin".into(),
            ],
            None,
            log_cb,
            stop_flag,
            None,
        );
        if rc != 0 {
            return (false, format!("{helper} failed to install vrcx-0-bin (exit {rc})"));
        }
        cfg.companion_cmd = resolve_bin("vrcx-0").unwrap_or_else(|| "vrcx-0".into());
        return (true, cfg.companion_cmd.clone());
    }
    if mode == "appimage" {
        if let Some(found) = resolve_bin("vrcx-0") {
            cfg.companion_cmd = found.clone();
            return (true, found);
        }
        let dest = home_dir().join(".local/bin/vrcx-0");
        let arch_tag = if std::env::consts::ARCH == "aarch64" {
            "aarch64"
        } else {
            "x86_64"
        };
        let (ok_dl, res_dl) = download_github_asset(
            "Map1en/VRCX-0",
            &|n| n.ends_with(".AppImage") && n.contains(arch_tag),
            &dest,
            "vrcx-0",
            log_cb,
            stop_flag,
            true,
        );
        if !ok_dl {
            return (false, res_dl);
        }
        let desktop = home_dir().join(".local/share/applications/vrcx-0.desktop");
        let _ = atomic_write_text(
            &desktop,
            &format!(
                "[Desktop Entry]\nType=Application\nName=VRCX-0\nComment=VRChat Companion (Tauri)\nExec={}\nTerminal=false\nCategories=Game;Utility;\n",
                quote_desktop_exec_arg(&dest.to_string_lossy())
            ),
            0o644,
            None,
        );
        cfg.companion_cmd = dest.to_string_lossy().to_string();
        return (true, cfg.companion_cmd.clone());
    }

    let (ok_d, msg_d) = require_build_deps(&["vrcx0"], log_cb);
    if !ok_d {
        return (false, msg_d);
    }
    let src_dir = home_dir().join(".local/src/vrcx-0");
    if !src_dir.join("package.json").exists() {
        if !clone_or_update(
            "https://github.com/Map1en/VRCX-0.git",
            "v2.36.0",
            &src_dir,
            log_cb,
            stop_flag,
        ) {
            return (false, "Failed to clone VRCX-0".into());
        }
    }
    let (ok_r, msg_r) = ensure_rust_toolchain(log_cb, stop_flag);
    if !ok_r {
        return (false, msg_r);
    }
    let mut tail = VecDeque::new();
    if !src_dir.join("node_modules").exists()
        && run_stream(
            &["npm".into(), "ci".into()],
            Some(&src_dir),
            log_cb,
            stop_flag,
            Some(&mut tail),
        ) != 0
    {
        return (false, format!("VRCX-0 npm ci failed.{}", tail_hint(&tail)));
    }
    tail.clear();
    let env_cmd: Vec<String> = [
        "env",
        "VRCX_0_DISABLE_UPDATE_CHECK=1",
        "VRCX_0_WEBKIT_BUILD_TARGET=safari18.2",
        "npm",
        "run",
        "tauri:build",
        "--",
        "--ci",
        "--no-bundle",
        "--config",
        "src-tauri/tauri.linux.conf.json",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    if run_stream(&env_cmd, Some(&src_dir), log_cb, stop_flag, Some(&mut tail)) != 0 {
        return (
            false,
            format!("VRCX-0 tauri:build failed.{}", tail_hint(&tail)),
        );
    }
    let built = src_dir.join("target/release/vrcx-0");
    if !built.is_file() {
        return (false, format!("Built vrcx-0 binary not found at {}", built.display()));
    }
    let dest = home_dir().join(".local/bin/vrcx-0");
    if let Some(p) = dest.parent() {
        let _ = fs::create_dir_all(p);
    }
    let tmp = dest.with_extension("tmp");
    if let Err(e) = fs::copy(&built, &tmp)
        .and_then(|_| fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)))
        .and_then(|_| fs::rename(&tmp, &dest))
    {
        let _ = fs::remove_file(&tmp);
        return (false, format!("Cannot install VRCX-0 to {}: {e}", dest.display()));
    }
    cfg.companion_cmd = dest.to_string_lossy().to_string();
    (true, cfg.companion_cmd.clone())
}

pub fn install_slimevr(
    mode: &str,
    cfg: &mut AppConfig,
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> (bool, String) {
    if mode == "skip" {
        return (true, "Skipped SlimeVR".into());
    }
    if mode == "flatpak" {
        if which("flatpak").is_none() {
            return (false, "flatpak is not installed".into());
        }
        let rc = run_stream(
            &[
                "flatpak".into(),
                "install".into(),
                "-y".into(),
                "flathub".into(),
                "dev.slimevr.SlimeVR".into(),
            ],
            None,
            log_cb,
            stop_flag,
            None,
        );
        if rc != 0 {
            return (false, format!("flatpak install failed (exit {rc})"));
        }
        cfg.slimevr_cmd = "flatpak run dev.slimevr.SlimeVR".into();
        return (true, cfg.slimevr_cmd.clone());
    }
    if mode == "aur" {
        if detect_distro_id() != "arch" {
            return (
                false,
                "AUR package slimevr-bin is only supported on Arch-based distros".into(),
            );
        }
        let Some(helper) = find_aur_helper() else {
            return (
                false,
                "No AUR helper (yay/paru) found; choose AppImage or Flatpak instead.".into(),
            );
        };
        let rc = run_stream(
            &[
                helper.clone(),
                "-S".into(),
                "--needed".into(),
                "--noconfirm".into(),
                "slimevr-bin".into(),
            ],
            None,
            log_cb,
            stop_flag,
            None,
        );
        if rc != 0 {
            return (false, format!("{helper} install slimevr-bin failed (exit {rc})"));
        }
        let found = resolve_bin("slimevr")
            .or_else(|| resolve_bin("slimevr-server"))
            .unwrap_or_else(|| {
                if Path::new("/opt/slimevr/slimevr").is_file() {
                    "/opt/slimevr/slimevr".into()
                } else {
                    "slimevr".into()
                }
            });
        cfg.slimevr_cmd = found.clone();
        return (true, found);
    }

    let asset_name = if std::env::consts::ARCH == "aarch64" {
        "SlimeVR-aarch64.AppImage"
    } else {
        "SlimeVR-amd64.AppImage"
    };
    let dest = home_dir().join(".local/bin/slimevr");
    let (ok_dl, res_dl) = download_github_asset(
        "SlimeVR/SlimeVR-Server",
        &|n| n == asset_name,
        &dest,
        "slimevr",
        log_cb,
        stop_flag,
        true,
    );
    if !ok_dl {
        return (false, res_dl);
    }
    let desktop = home_dir().join(".local/share/applications/slimevr.desktop");
    let _ = atomic_write_text(
        &desktop,
        &format!(
            "[Desktop Entry]\nType=Application\nName=SlimeVR\nComment=SlimeVR Full-Body Tracking Server\nExec={}\nTerminal=false\nCategories=Game;Utility;\n",
            quote_desktop_exec_arg(&dest.to_string_lossy())
        ),
        0o644,
        None,
    );
    cfg.slimevr_cmd = dest.to_string_lossy().to_string();
    log_cb(&format!("[slimevr] installed AppImage -> {}", dest.display()));
    (true, cfg.slimevr_cmd.clone())
}

pub fn register_openvr_runtime(runtime_dir: &Path, openvr_dir: Option<&Path>) -> anyhow::Result<PathBuf> {
    let vrpath = openvr_dir
        .map(|d| d.join("openvrpaths.vrpath"))
        .unwrap_or_else(openvr_paths_file);
    let mut data: serde_json::Map<String, serde_json::Value> = fs::read_to_string(&vrpath)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let steam_dir = home_dir().join(".local/share/Steam");
    data.entry("config")
        .or_insert_with(|| serde_json::json!([steam_dir.join("config").to_string_lossy()]));
    data.entry("external_drivers")
        .or_insert(serde_json::Value::Null);
    data.entry("jsonid")
        .or_insert_with(|| serde_json::Value::String("vrpathreg".into()));
    data.entry("log")
        .or_insert_with(|| serde_json::json!([steam_dir.join("logs").to_string_lossy()]));
    data.insert("version".into(), serde_json::Value::from(1));
    data.insert(
        "runtime".into(),
        serde_json::json!([runtime_dir.to_string_lossy()]),
    );
    atomic_write_text(
        &vrpath,
        &format!("{}\n", serde_json::to_string_pretty(&data)?),
        0o644,
        None,
    )?;
    Ok(vrpath)
}

pub fn install_xrizer(log_cb: &dyn Fn(&str), stop_flag: Option<&AtomicBool>) -> (bool, String) {
    if let Some(existing) = find_xrizer_dir() {
        let vrpath = ensure_isolated_vrpath("xrizer");
        log_cb(&format!(
            "[xrizer] already installed at {}; isolated manifest -> {:?}",
            existing.display(),
            vrpath
        ));
        return (true, existing.to_string_lossy().to_string());
    }

    let dest = home_dir().join(".local/share/xrizer");
    if let Some(p) = dest.parent() {
        let _ = fs::create_dir_all(p);
    }
    let tmp_zip = dest.with_file_name(".xrizer.zip");
    let stage_dir = dest.with_file_name(".xrizer.stage");

    let (ok_dl, res_dl) = download_github_asset(
        "Supreeeme/xrizer",
        &|n| n.starts_with("xrizer-") && n.ends_with(".zip"),
        &tmp_zip,
        "xrizer",
        log_cb,
        stop_flag,
        false,
    );
    if !ok_dl {
        return (false, res_dl);
    }

    let extract_res: anyhow::Result<String> = (|| {
        if stage_dir.exists() {
            fs::remove_dir_all(&stage_dir)?;
        }
        fs::create_dir_all(&stage_dir)?;
        let file = fs::File::open(&tmp_zip)?;
        let mut archive = zip::ZipArchive::new(file)?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            let name = entry.name().to_string();
            let path = Path::new(&name);
            let comps: Vec<_> = path.components().collect();
            if comps.len() <= 1
                || comps.iter().any(|c| matches!(c, Component::ParentDir))
            {
                continue;
            }
            let rel: PathBuf = comps[1..].iter().collect();
            let target = stage_dir.join(&rel);
            if entry.is_dir() {
                fs::create_dir_all(&target)?;
            } else {
                if let Some(p) = target.parent() {
                    fs::create_dir_all(p)?;
                }
                let mut out = fs::File::create(&target)?;
                std::io::copy(&mut entry, &mut out)?;
            }
        }

        if !stage_dir.join("bin/linux64/vrclient.so").is_file() {
            anyhow::bail!("Downloaded xrizer archive did not contain bin/linux64/vrclient.so");
        }
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
        }
        fs::rename(&stage_dir, &dest)?;
        let vrpath = ensure_isolated_vrpath("xrizer");
        log_cb(&format!(
            "[xrizer] installed -> {} (isolated per-game manifest: {:?})",
            dest.display(),
            vrpath
        ));
        Ok(dest.to_string_lossy().to_string())
    })();

    let _ = fs::remove_file(&tmp_zip);
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    match extract_res {
        Ok(p) => (true, p),
        Err(e) => (false, format!("xrizer install failed: {e}")),
    }
}

// --- Accurate Valve VDF scanner (brace-depth & quoted-string aware) ---

pub fn vdf_token_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""((?:[^"\\]|\\.)*)"|(\{)|(\})"#).unwrap())
}

/// Locate the inner byte span `(open_brace+1, close_brace, key_indent)` of a nested VDF section.
pub fn find_vdf_block_span(text: &str, key_path: &[&str]) -> Option<(usize, usize, String)> {
    let mut stack: Vec<String> = Vec::new();
    let mut pending_key: Option<String> = None;
    let mut pending_key_pos = 0usize;
    let target: Vec<String> = key_path.iter().map(|k| k.to_ascii_lowercase()).collect();

    let mut iter = vdf_token_regex().captures_iter(text);
    while let Some(caps) = iter.next() {
        if let Some(q) = caps.get(1) {
            if pending_key.is_none() {
                pending_key = Some(q.as_str().to_string());
                pending_key_pos = caps.get(0).unwrap().start();
            } else {
                pending_key = None;
            }
        } else if let Some(lb) = caps.get(2) {
            let key = pending_key.take().unwrap_or_default();
            stack.push(key.to_ascii_lowercase());
            if stack.len() >= target.len() && stack[stack.len() - target.len()..] == target[..] {
                let start_inner = lb.end();
                let line_start = text[..pending_key_pos]
                    .rfind('\n')
                    .map(|p| p + 1)
                    .unwrap_or(0);
                let raw_indent = &text[line_start..pending_key_pos];
                let indent = if raw_indent.chars().all(|c| c == ' ' || c == '\t') {
                    raw_indent.to_string()
                } else {
                    String::new()
                };
                let mut sub_depth = 1usize;
                for caps2 in iter.by_ref() {
                    if caps2.get(2).is_some() {
                        sub_depth += 1;
                    } else if let Some(rb) = caps2.get(3) {
                        sub_depth -= 1;
                        if sub_depth == 0 {
                            return Some((start_inner, rb.start(), indent));
                        }
                    }
                }
                return None;
            }
        } else if caps.get(3).is_some() {
            pending_key = None;
            stack.pop();
        }
    }
    None
}

pub fn configure_vr_games_isolation(cfg: &AppConfig, log_cb: &dyn Fn(&str)) -> (bool, String) {
    let (games, changed) = sync_discovered_vr_games(load_games(None), &cfg.companion_cmd);
    if changed || games.is_empty() {
        let _ = save_games(&games, None);
    }

    let (ok_iso, notes) = isolate_global_openvr(Some(&games));
    for note in &notes {
        log_cb(&format!("[isolation] {note}"));
    }

    let mut updated = 0usize;
    for game in &games {
        if game.source == "steam" && !game.steam_appid.is_empty() && game.vr_runtime != "none" {
            let (ok_g, msg_g) = apply_game_steam_launch_options(game, Some(log_cb), Some(cfg));
            if ok_g && msg_g.contains("Updated") {
                updated += 1;
            }
        }
    }

    let (ok_perf, msg_perf) = apply_wivrn_performance_config(cfg);
    if !msg_perf.is_empty() {
        log_cb(&format!("[perf] {msg_perf}"));
    }

    let mut summary = format!(
        "Isolated VR per-game ({} VR game(s), updated {updated} Steam launch option(s))",
        games.len()
    );
    if !notes.is_empty() {
        let preview: Vec<&str> = notes.iter().take(2).map(String::as_str).collect();
        summary.push_str(" · ");
        summary.push_str(&preview.join("; "));
    }
    (ok_iso && ok_perf, summary)
}

fn apply_privileged_system_tuning(
    do_rapl: bool,
    do_firewall: bool,
    do_rt_prio: bool,
    log_cb: &dyn Fn(&str),
) -> (bool, String) {
    let mut cmds = Vec::new();
    let mut labels = Vec::new();

    if do_rapl && !is_rapl_readable() {
        cmds.push("printf 'z /sys/class/powercap/intel-rapl:0/energy_uj 0444 root root -\\n' > /etc/tmpfiles.d/rapl-read.conf && systemd-tmpfiles --create /etc/tmpfiles.d/rapl-read.conf".to_string());
        labels.push("RAPL CPU power");
    }

    if do_firewall {
        if systemd_unit_active("ufw") {
            let (ok_ufw, _) = ufw_allows_wivrn();
            if ok_ufw != Some(true) {
                cmds.push("ufw allow 9757/tcp && ufw allow 9757/udp && ufw allow 5353/udp".into());
                labels.push("UFW WiVRn ports");
            }
        } else if systemd_unit_active("firewalld") && check_firewall().status != "ok" {
            cmds.push("firewall-cmd --permanent --add-port=9757/tcp --add-port=9757/udp --add-service=mdns && firewall-cmd --reload".into());
            labels.push("firewalld WiVRn ports");
        }
    }

    if do_rt_prio {
        let (ok_rt, srv) = has_wivrn_cap_sys_nice();
        if !srv.is_empty() && !ok_rt {
            let setcap_bin = which("setcap")
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| "/usr/sbin/setcap".into());
            let q_sc = shlex::try_quote(&setcap_bin).unwrap_or_else(|_| setcap_bin.as_str().into());
            let q_srv = shlex::try_quote(&srv).unwrap_or_else(|_| srv.as_str().into());
            cmds.push(format!("{q_sc} cap_sys_nice=eip {q_srv}"));
            labels.push("CAP_SYS_NICE (RT frame pacing)");
        }
    }

    if cmds.is_empty() {
        return (true, "Privileged system tweaks already configured.".into());
    }
    if which("pkexec").is_none() {
        return (
            false,
            format!("pkexec not found; run manually with sudo: {}", cmds.join(" && ")),
        );
    }

    log_cb(&format!(
        "[system] Applying system permissions ({}) via pkexec...",
        labels.join(", ")
    ));
    let joined = cmds.join(" && ");
    match Command::new("pkexec").args(["sh", "-c", &joined]).output() {
        Ok(o) if o.status.success() => {
            let msg = format!("Applied system permissions: {}.", labels.join(", "));
            log_cb(&format!("[system] {msg}"));
            (true, msg)
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            (
                false,
                if err.is_empty() {
                    format!("pkexec exit {:?}", o.status.code())
                } else {
                    err
                },
            )
        }
        Err(e) => (false, format!("Cannot run pkexec: {e}")),
    }
}

#[derive(Debug, Clone)]
pub struct AutoSetupPlan {
    pub do_wivrn: bool,
    pub do_wayvr: bool,
    pub do_vrcx: bool,
    pub do_slimevr: bool,
    pub do_rapl: bool,
    pub do_hook: bool,
    pub do_firewall: bool,
    pub do_xrizer: bool,
    pub do_scrcpy: bool,
    pub do_rt_prio: bool,
    pub do_vrchat_launch: bool,
    pub auto_install_deps: bool,
}

pub fn run_auto_setup(
    cfg: &mut AppConfig,
    plan: &AutoSetupPlan,
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> (bool, String) {
    let mut needed: Vec<&str> = vec!["runtime"];
    if cfg.hr_source == "miband7" || cfg.hr_source == "ble_hr" {
        needed.push("ble");
    }
    if plan.do_wivrn && cfg.wivrn_build_mode == "patched" {
        needed.push("wivrn");
    }
    if plan.do_wayvr {
        needed.push("wayvr");
    }
    if plan.do_vrcx && !matches!(cfg.vrcx_mode.as_str(), "skip" | "appimage" | "aur") {
        needed.push("vrcx0");
    }
    if !needed.is_empty() {
        let (ok_d, msg_d) = require_build_deps(&needed, log_cb);
        if !ok_d {
            if !plan.auto_install_deps {
                return (false, msg_d);
            }
            let (ok_i, msg_i) = install_build_deps(&needed, log_cb, stop_flag);
            log_cb(&format!("[deps] {msg_i}"));
            if !ok_i {
                return (false, msg_i);
            }
        }
    }

    if plan.do_wivrn {
        let (ok, msg) = install_wivrn(&cfg.wivrn_build_mode, log_cb, stop_flag);
        if !ok {
            return (false, msg);
        }
    }
    if plan.do_wayvr {
        let (ok, msg) = install_wayvr(&cfg.wayvr_build_mode, cfg, log_cb, stop_flag);
        if !ok {
            return (false, msg);
        }
    }
    if plan.do_vrcx && cfg.vrcx_mode != "skip" {
        let mode = cfg.vrcx_mode.clone();
        let (ok, msg) = install_vrcx0(&mode, cfg, log_cb, stop_flag);
        if !ok {
            return (false, msg);
        }
    }
    if plan.do_slimevr && cfg.slimevr_mode != "skip" {
        let mode = cfg.slimevr_mode.clone();
        let (ok, msg) = install_slimevr(&mode, cfg, log_cb, stop_flag);
        if !ok {
            return (false, msg);
        }
    }
    if plan.do_scrcpy {
        let (ok, msg) = install_scrcpy(log_cb, stop_flag);
        if !ok {
            return (false, msg);
        }
    }
    if plan.do_xrizer {
        let (ok, msg) = install_xrizer(log_cb, stop_flag);
        if !ok {
            return (false, msg);
        }
    }
    if plan.do_rapl || plan.do_firewall || plan.do_rt_prio {
        let (ok, msg) = apply_privileged_system_tuning(
            plan.do_rapl,
            plan.do_firewall,
            plan.do_rt_prio,
            log_cb,
        );
        if !ok {
            return (false, msg);
        }
    }
    if plan.do_hook {
        let (ok, msg) = write_compact_wivrn_session_sh(cfg, None);
        log_cb(&format!("[hook] {msg}"));
        if !ok {
            return (false, msg);
        }
        let _ = ensure_wayvr_default_settings(cfg, false);
    }
    if plan.do_vrchat_launch {
        let (ok, msg) = configure_vr_games_isolation(cfg, log_cb);
        if !ok {
            return (false, msg);
        }
    }
    (true, "Completed".into())
}

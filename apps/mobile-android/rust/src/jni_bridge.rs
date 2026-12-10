//! JNI entry points invoked by Kotlin `labs.elysion.robin.RobinNativeBridge`.

#![cfg(target_os = "android")]

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jboolean;
use std::path::PathBuf;

#[unsafe(no_mangle)]
pub extern "system" fn Java_labs_elysion_robin_RobinNativeBridge_initEngine(
    mut env: JNIEnv,
    _class: JClass,
    config_dir: JString,
) {
    let dir: String = env
        .get_string(&config_dir)
        .map(|s| s.into())
        .unwrap_or_else(|_| "/data/local/tmp".into());
    crate::init_engine(PathBuf::from(dir));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_labs_elysion_robin_RobinNativeBridge_onNetworkAvailable(
    _env: JNIEnv,
    _class: JClass,
) {
    crate::on_network_available();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_labs_elysion_robin_RobinNativeBridge_onAudioRouteChanged(
    _env: JNIEnv,
    _class: JClass,
) {
    crate::on_audio_route_changed();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_labs_elysion_robin_RobinNativeBridge_onAudioFocusChanged(
    _env: JNIEnv,
    _class: JClass,
    has_focus: jboolean,
) {
    crate::on_audio_focus_changed(has_focus != 0);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_labs_elysion_robin_RobinNativeBridge_shutdownEngine(
    _env: JNIEnv,
    _class: JClass,
) {
    crate::shutdown_engine();
}

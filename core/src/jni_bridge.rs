//! JNI surface for dev.swift.mobile.Native (Android only).
use crate::api;
use crate::perf::GraphicsClass;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;

fn s(env: &mut JNIEnv, j: &JString) -> String {
    env.get_string(j).map(|v| v.into()).unwrap_or_default()
}
fn out(env: &JNIEnv, text: String) -> jstring {
    env.new_string(text).map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// Returns the tuning as JSON. `avail_mb` is ActivityManager.MemoryInfo.availMem.
#[no_mangle]
pub extern "system" fn Java_dev_swift_mobile_Native_tune<'l>(
    mut env: JNIEnv<'l>, _c: JClass<'l>, mc: JString<'l>, gpu: JString<'l>, ram_mb: jint, avail_mb: jint,
    cores: jint, w: jint, h: jint, hz: jint, preset: jint, profile: JString<'l>, java_major: jint,
    vulkan: jboolean,
) -> jstring {
    let d = api::device(&s(&mut env, &gpu), ram_mb as u32, avail_mb as u32, cores as u32, w as u32, h as u32, hz as u32);
    let json = api::tune_json(&s(&mut env, &mc), &d, preset, &s(&mut env, &profile), java_major as u32, vulkan != 0);
    out(&env, json)
}

/// Blocking: call from a background thread. Returns "" on success, error text otherwise.
/// `video_class`: -1 leave video settings alone, 0 light, 1 standard, 2 heavy.
#[no_mangle]
pub extern "system" fn Java_dev_swift_mobile_Native_install<'l>(
    mut env: JNIEnv<'l>, _c: JClass<'l>, root: JString<'l>, version: JString<'l>, culling_extras: jboolean,
    video_class: jint,
) -> jstring {
    let opt = api::InstallOptions {
        game: s(&mut env, &version),
        culling_extras: culling_extras != 0,
        first_launch_video: match video_class {
            0 => Some(GraphicsClass::Light),
            1 => Some(GraphicsClass::Standard),
            2 => Some(GraphicsClass::Heavy),
            _ => None,
        },
    };
    let root = api::root_from(&s(&mut env, &root));
    let msg = match api::runtime().block_on(api::install_swift(&root, &opt)) {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    };
    out(&env, msg)
}

/// JSON: {"fraction","line","bytes","files","skipped"}
#[no_mangle]
pub extern "system" fn Java_dev_swift_mobile_Native_status<'l>(env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
    out(&env, api::status_json())
}

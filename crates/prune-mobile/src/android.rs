//! JNI entry points for `eat.prune.core.Core` (apps/android): the same JSON protocol as
//! `ffi.rs`, with events delivered to the Kotlin `EventListener`'s `onEvent(String)`.

use crate::api::{Config, Event};
use jni::JNIEnv;
use jni::JavaVM;
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::jboolean;
use std::ffi::{CString, c_char, c_int};
use std::sync::{Arc, Once, OnceLock};

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// Each formatted tracing line goes to logcat under the tag "prune".
struct Logcat;

impl std::io::Write for Logcat {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(bytes);
        let Ok(line) = CString::new(text.trim_end().replace('\0', "")) else { return Ok(bytes.len()) };
        const INFO: c_int = 4;
        unsafe { __android_log_write(INFO, c"prune".as_ptr(), line.as_ptr()) };
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Logs to logcat, and lets rustls-native-certs (prune-ytm's and prune-lyrics' clients) find the
/// system's CA store, which it doesn't look for on Android.
fn prepare() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
            .with_ansi(false)
            .without_time()
            .with_writer(|| Logcat)
            .try_init();
        let store = ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"]
            .into_iter()
            .find(|dir| std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some()));
        if let Some(dir) = store
            && std::env::var_os("SSL_CERT_DIR").is_none()
        {
            unsafe { std::env::set_var("SSL_CERT_DIR", dir) };
        }
    });
}

/// cpal opens AAudio streams through JNI, so it needs the VM and the app's context (once).
fn share_context(env: &mut JNIEnv, context: &JObject) -> bool {
    static CONTEXT: OnceLock<GlobalRef> = OnceLock::new();
    if CONTEXT.get().is_some() {
        return true;
    }
    let (Ok(vm), Ok(global)) = (env.get_java_vm(), env.new_global_ref(context)) else { return false };
    let global = CONTEXT.get_or_init(|| global);
    unsafe {
        ndk_context::initialize_android_context(vm.get_java_vm_pointer().cast(), global.as_obj().as_raw().cast())
    };
    true
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_eat_prune_core_Core_nativeStart(
    mut env: JNIEnv,
    _class: JClass,
    context: JObject,
    config: JString,
    listener: JObject,
) -> jboolean {
    prepare();
    if !share_context(&mut env, &context) {
        return 0;
    }
    let Ok(config) = env.get_string(&config).map(String::from) else { return 0 };
    let Ok(config) = serde_json::from_str::<Config>(&config) else { return 0 };
    let (Ok(vm), Ok(listener)) = (env.get_java_vm(), env.new_global_ref(listener)) else { return 0 };
    let vm: Arc<JavaVM> = Arc::new(vm);
    let listener: Arc<GlobalRef> = Arc::new(listener);
    let sink = Arc::new(move |event: Event| {
        let Ok(json) = serde_json::to_string(&event) else { return };
        let Ok(mut env) = vm.attach_current_thread_as_daemon() else { return };
        let Ok(s) = env.new_string(json) else { return };
        let _ = env.call_method(listener.as_obj(), "onEvent", "(Ljava/lang/String;)V", &[JValue::Object(&s)]);
        let _ = env.exception_clear();
    });
    crate::ffi::start(config, sink) as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_eat_prune_core_Core_nativeCommand(mut env: JNIEnv, _class: JClass, command: JString) {
    if let Ok(json) = env.get_string(&command).map(String::from) {
        crate::ffi::command_json(&json);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_eat_prune_core_Core_nativeFlush(_env: JNIEnv, _class: JClass) {
    if let Some(r) = crate::ffi::RUNNING.get() {
        r.flush();
    }
}

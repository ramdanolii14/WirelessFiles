//! The Android file picker, native side.
//!
//! The system file picker is Java only. This module calls it through the small
//! helper class `dev.wirelessfiles.FilePicker`, which starts the Storage Access
//! Framework dialog and, when the person picks a file, copies it into the app
//! cache and calls back into the Java helper.
//!
//! Copying is deliberate. The dialog hands back a `content://` URI, and
//! `std::fs` cannot read one. The transfer code therefore only ever sees a real
//! path, exactly as it does on the desktop.

/// Kick off the system picker on the Java main thread.
///
/// The dialog must be started from the activity's own thread. `android_main`
/// runs on a separate thread, so the call is posted to the Java main thread and
/// this function returns immediately.
pub fn launch(app: &android_activity::AndroidApp) -> Result<(), String> {
    let app = app.clone();
    app.clone().run_on_java_main_thread(Box::new(move || {
        if let Err(err) = launch_now(&app) {
            tracing::warn!("file picker failed: {err}");
            wirelessfiles_ui::android_picker::set_error(err);
        }
    }));
    Ok(())
}

/// Hand the interface a launcher that opens the system picker.
///
/// The launcher needs the activity, which only `android_main` has, so it is
/// stashed in a static and the function pointer installed in the interface reads
/// it back. A plain function pointer is used rather than a closure because the
/// interface crate must not depend on `android-activity`.
pub fn register(app: &android_activity::AndroidApp) {
    let _ = APP.set(app.clone());
    wirelessfiles_ui::android_picker::set_launcher(open_with_registered_app);
}

static APP: std::sync::OnceLock<android_activity::AndroidApp> = std::sync::OnceLock::new();

fn open_with_registered_app() -> Result<(), String> {
    match APP.get() {
        Some(app) => launch(app),
        None => Err("the Android activity is not available yet".to_string()),
    }
}

fn launch_now(app: &android_activity::AndroidApp) -> Result<(), String> {
    use jni::objects::{JObject, JValue};
    use jni::refs::LoaderContext;
    use jni::{jni_str, jni_sig};

    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        // The activity is a raw jobject owned by the wrapper. Wrapping it lets it
        // be passed as the argument of the static call, and its class loader is
        // what finds the helper class.
        let activity =
            unsafe { JObject::from_raw(env, app.activity_as_ptr() as jni::sys::jobject) };
        // `find_class` looks through the calling thread's class loader, which on
        // the native main thread is the system one, so the app's own classes are
        // invisible. Loading through the activity's loader is what makes the
        // helper class resolvable at all.
        let class = LoaderContext::FromObject(&activity).load_class(
            env,
            jni_str!("dev.wirelessfiles.FilePicker"),
            true,
        )?;
        env.call_static_method(
            &class,
            jni_str!("open"),
            jni_sig!("(Landroid/app/Activity;)V"),
            &[JValue::Object(&activity)],
        )?;
        Ok(())
    })
    .map_err(|err| format!("cannot open the system file picker: {err}"))
}

/// Called by the Java helper once it has copied a picked file into the cache.
///
/// The `native_method` macro generates the exported JNI symbol and wraps the
/// call in the `EnvUnowned` handling the JVM ABI expects. A hand written
/// `extern "system" fn` that takes `Env` directly receives the raw JNI
/// environment pointer and crashes on the first call.
#[cfg(target_os = "android")]
const _NATIVE_PICKED: jni::NativeMethod = jni::native_method! {
    java_type = "dev.wirelessfiles.FilePicker",
    static extern fn native_picked(path: jni::objects::JString),
};

#[cfg(target_os = "android")]
fn native_picked<'local>(
    env: &mut jni::Env<'local>,
    _class: jni::objects::JClass<'local>,
    path: jni::objects::JString<'local>,
) -> jni::errors::Result<()> {
    let path = match path.mutf8_chars(env) {
        Ok(chars) => chars.to_str().to_string(),
        Err(_) => {
            wirelessfiles_ui::android_picker::set_error("could not read the chosen file path");
            return Ok(());
        }
    };
    tracing::info!("picker returned {path}");
    wirelessfiles_ui::android_picker::push_picked(path);
    Ok(())
}

/// Called by the Java helper when the person cancels or the copy fails.
#[cfg(target_os = "android")]
const _NATIVE_ERROR: jni::NativeMethod = jni::native_method! {
    java_type = "dev.wirelessfiles.FilePicker",
    static extern fn native_error(message: jni::objects::JString),
};

#[cfg(target_os = "android")]
fn native_error<'local>(
    env: &mut jni::Env<'local>,
    _class: jni::objects::JClass<'local>,
    message: jni::objects::JString<'local>,
) -> jni::errors::Result<()> {
    let text = message
        .mutf8_chars(env)
        .map(|chars| chars.to_str().to_string())
        .unwrap_or_else(|_| "the file picker failed".to_string());
    tracing::warn!("picker error: {text}");
    wirelessfiles_ui::android_picker::set_error(text);
    Ok(())
}

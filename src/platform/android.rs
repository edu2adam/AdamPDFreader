//! Android. La parte Java está en `android/app/src/main/java/.../MainActivity.java`:
//! abre el selector de archivos, copia el PDF elegido a la caché privada y avisa acá.

use super::{Insets, PlatformEvent, TextPurpose};
use eframe::egui;
use jni::objects::{JClass, JObject, JString, JValue};
use jni::sys::jint;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use winit::platform::android::activity::AndroidApp;

pub const IS_MOBILE: bool = true;

/// Lo que llega desde Java, a la espera de que la interfaz lo procese.
/// Es global porque Java puede avisar antes de que exista la interfaz.
struct Shared {
    events: Vec<PlatformEvent>,
    insets: Insets,
    ctx: Option<egui::Context>,
    app: Option<AndroidApp>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    events: Vec::new(),
    insets: Insets {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    },
    ctx: None,
    app: None,
});

fn with_shared<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    f(&mut SHARED.lock().unwrap_or_else(|e| e.into_inner()))
}

fn push_event(event: PlatformEvent) {
    let ctx = with_shared(|s| {
        s.events.push(event);
        s.ctx.clone()
    });
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag(crate::APP_NAME),
    );
    with_shared(|s| s.app = Some(app.clone()));

    let result = eframe::run_native(
        crate::APP_NAME,
        eframe::NativeOptions {
            android_app: Some(app),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(crate::controller::App::new(cc, None)))),
    );
    if let Err(e) = result {
        log::error!("La interfaz terminó con error: {e}");
    }

    // winit solo permite un bucle de eventos por proceso. Al cerrar la actividad
    // terminamos el proceso para que la próxima apertura empiece limpia.
    std::process::exit(0);
}

/// Llama a un método de `MainActivity`.
fn call_activity(f: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>) {
    let Some(app) = with_shared(|s| s.app.clone()) else {
        return;
    };
    // SAFETY: `app` está vivo durante toda la función, así que ambos punteros son válidos.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        // SAFETY: la referencia pertenece a `app`. `JObject` no la libera al destruirse.
        let activity = unsafe { JObject::from_raw(env, raw) };
        f(env, &activity)
    });
    if let Err(e) = result {
        log::error!("Falló una llamada a Java: {e}");
    }
}

/// Abre el selector de Android. La respuesta llega después, como `PlatformEvent::OpenFile`.
pub fn pick_file() -> Option<PathBuf> {
    call_activity(|env, activity| {
        env.call_method(activity, jni_str!("pickFile"), jni_sig!("()V"), &[])?;
        Ok(())
    });
    None
}

/// En Android el lugar se elige con [`export_file`].
pub fn save_dialog(_current: &Path, _name: &str) -> Option<PathBuf> {
    None
}

/// Le pide a Android que guarde una copia donde elija el usuario. Al terminar llega
/// `PlatformEvent::Saved`; si se cancela, no llega nada.
pub fn export_file(data: &[u8], name: &str) -> Result<(), String> {
    // `internal_data_path` es ".../files": la carpeta privada de la aplicación.
    let dir = with_shared(|s| s.app.as_ref().and_then(AndroidApp::internal_data_path))
        .ok_or("No se encontró la carpeta de la aplicación.")?;
    let path = dir.join("para-guardar.pdf");
    std::fs::write(&path, data).map_err(|e| format!("No se pudo preparar la copia: {e}"))?;
    let path = path.to_string_lossy().into_owned();
    call_activity(|env, activity| {
        let path = env.new_string(&path)?;
        let name = env.new_string(name)?;
        env.call_method(
            activity,
            jni_str!("saveFile"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
            &[JValue::Object(&path), JValue::Object(&name)],
        )?;
        Ok(())
    });
    Ok(())
}

/// El diálogo lo pone Android.
pub const OWN_PRINT_DIALOG: bool = false;

pub fn find_printers(_ctx: &egui::Context) {}

/// Le entrega el documento al servicio de impresión de Android, que muestra su diálogo.
pub fn print(
    _ctx: &egui::Context,
    doc: Arc<crate::model::pdf::Document>,
    name: String,
    _settings: Option<crate::model::print::Settings>,
) {
    // En otro hilo: si está protegido hay que dibujar todas las páginas.
    crate::model::pdf::render::spawn("imprimir", move || {
        let dir = with_shared(|s| s.app.as_ref().and_then(AndroidApp::internal_data_path));
        let Some(path) = dir.map(|d| d.join("para-imprimir.pdf")) else {
            return;
        };
        if let Err(e) = std::fs::write(&path, crate::model::print::printable(&doc)) {
            push_event(PlatformEvent::Error(format!(
                "No se pudo preparar la impresión: {e}"
            )));
            return;
        }
        let path = path.to_string_lossy().into_owned();
        call_activity(|env, activity| {
            let path = env.new_string(&path)?;
            let name = env.new_string(&name)?;
            env.call_method(
                activity,
                jni_str!("printFile"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::Object(&path), JValue::Object(&name)],
            )?;
            Ok(())
        });
    });
}

/// Oculta o muestra las barras del sistema.
pub fn set_immersive(on: bool) {
    call_activity(|env, activity| {
        env.call_method(
            activity,
            jni_str!("setImmersive"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(on)],
        )?;
        Ok(())
    });
}

/// Deja la aplicación en segundo plano, con el documento abierto.
///
/// Es lo que hace Volver, en lugar de cerrar la actividad: winit ignora el aviso de
/// cierre, y la siguiente apertura encontraría un proceso trabado.
pub fn send_to_background() {
    call_activity(|env, activity| {
        env.call_method(activity, jni_str!("sendToBackground"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

pub fn copy_text(_ctx: &egui::Context, text: String) {
    call_activity(|env, activity| {
        let text = env.new_string(&text)?;
        env.call_method(
            activity,
            jni_str!("copyText"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&text)],
        )?;
        Ok(())
    });
}

/// Pide un texto con un diálogo nativo: así funcionan bien el teclado, los acentos
/// y el autocorrector, que `NativeActivity` no ofrece a los campos de egui.
pub fn ask_text(purpose: TextPurpose, title: &str, initial: &str) {
    call_activity(|env, activity| {
        let title = env.new_string(title)?;
        let initial = env.new_string(initial)?;
        env.call_method(
            activity,
            jni_str!("askText"),
            jni_sig!("(ILjava/lang/String;Ljava/lang/String;)V"),
            &[
                JValue::Int(purpose as jint),
                JValue::Object(&title),
                JValue::Object(&initial),
            ],
        )?;
        Ok(())
    });
}

pub fn drain_events() -> Vec<PlatformEvent> {
    with_shared(|s| std::mem::take(&mut s.events))
}

pub fn insets() -> Insets {
    with_shared(|s| s.insets)
}

pub fn register_context(ctx: &egui::Context) {
    with_shared(|s| s.ctx = Some(ctx.clone()));
}

// --- Funciones que llama MainActivity.java -------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_adamtools_pdfreader_MainActivity_nativeOpenFile<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    path: JString<'l>,
    name: JString<'l>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        push_event(PlatformEvent::OpenFile {
            path: PathBuf::from(path.try_to_string(env)?),
            name: name.try_to_string(env)?,
        });
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_adamtools_pdfreader_MainActivity_nativeText<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    purpose: jint,
    value: JString<'l>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let purpose = match purpose {
            0 => TextPurpose::Search,
            1 => TextPurpose::Password,
            2 => TextPurpose::Page,
            3 => TextPurpose::Note,
            4 => TextPurpose::Field,
            _ => TextPurpose::LongField,
        };
        push_event(PlatformEvent::Text {
            purpose,
            value: value.try_to_string(env)?,
        });
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_adamtools_pdfreader_MainActivity_nativeError<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    message: JString<'l>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        push_event(PlatformEvent::Error(message.try_to_string(env)?));
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_adamtools_pdfreader_MainActivity_nativeBack<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
) {
    push_event(PlatformEvent::Back);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_adamtools_pdfreader_MainActivity_nativeSaved<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
) {
    push_event(PlatformEvent::Saved);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_adamtools_pdfreader_MainActivity_nativeInsets<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
) {
    let ctx = with_shared(|s| {
        s.insets = Insets {
            left: left as f32,
            top: top as f32,
            right: right as f32,
            bottom: bottom as f32,
        };
        s.ctx.clone()
    });
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

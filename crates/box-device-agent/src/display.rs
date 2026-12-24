//! Virtual display creation and logical size, driven from Rust.
//!
//! Android 14 exposes `SurfaceControl.createDisplay` + display transactions;
//! Android 15 removed it, so `DisplayManager.createVirtualDisplay` is used
//! there. Both paths live here and Java only keeps the returned handle.

#![cfg(target_os = "android")]

use jni::JNIEnv;
use jni::objects::{JObject, JValue};
use jni::signature::{Primitive, ReturnType};

/// Clear the pending exception left by a failed optional lookup.
fn clear(env: &mut JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

/// Current logical display size, or the Pixel-5 default when unavailable.
pub fn logical_size(env: &mut JNIEnv<'_>) -> (i32, i32) {
    let result = (|| -> Option<(i32, i32)> {
        let manager = env.find_class("android/hardware/display/DisplayManagerGlobal").ok()?;
        let get_instance = env
            .get_static_method_id(
                &manager,
                "getInstance",
                "()Landroid/hardware/display/DisplayManagerGlobal;",
            )
            .ok()?;
        let instance = unsafe {
            env.call_static_method_unchecked(&manager, get_instance, ReturnType::Object, &[])
        }
        .ok()?
        .l()
        .ok()?;
        let info = env
            .call_method(
                &instance,
                "getDisplayInfo",
                "(I)Landroid/view/DisplayInfo;",
                &[JValue::Int(0)],
            )
            .ok()?
            .l()
            .ok()?;
        if info.is_null() {
            return None;
        }
        let width = env
            .get_field(&info, "logicalWidth", "I")
            .ok()?
            .i()
            .ok()?;
        let height = env
            .get_field(&info, "logicalHeight", "I")
            .ok()?
            .i()
            .ok()?;
        (width > 0 && height > 0).then_some((width, height))
    })();
    match result {
        Some(size) => size,
        None => {
            clear(env);
            (1080, 2340)
        }
    }
}

/// Create a virtual display showing `surface`. Returns the display handle
/// (`IBinder` on Android 14, `VirtualDisplay` on 15).
pub fn create<'local>(
    env: &mut JNIEnv<'local>,
    name: &str,
    phys_width: i32,
    phys_height: i32,
    width: i32,
    height: i32,
    surface: &JObject<'local>,
) -> Result<JObject<'local>, String> {
    let surface_control = env
        .find_class("android/view/SurfaceControl")
        .map_err(|error| format!("SurfaceControl class: {error}"))?;
    let create_display = env
        .get_static_method_id(
            &surface_control,
            "createDisplay",
            "(Ljava/lang/String;Z)Landroid/os/IBinder;",
        )
        .ok();
    if create_display.is_none() {
        clear(env);
    }
    if let Some(create_display) = create_display {
        let display = call_display(
            env,
            &surface_control,
            create_display,
            name,
            surface,
            phys_width,
            phys_height,
            width,
            height,
        )?;
        return Ok(display);
    }

    let display_manager = env
        .find_class("android/hardware/display/DisplayManager")
        .map_err(|error| format!("DisplayManager class: {error}"))?;
    let create_virtual = env
        .get_static_method_id(
            &display_manager,
            "createVirtualDisplay",
            "(Ljava/lang/String;IIILandroid/view/Surface;)Landroid/hardware/display/VirtualDisplay;",
        )
        .map_err(|error| format!("DisplayManager.createVirtualDisplay lookup: {error}"))?;
    let name = env.new_string(name).map_err(|error| format!("display name: {error}"))?;
    unsafe {
        env.call_static_method_unchecked(
            &display_manager,
            create_virtual,
            ReturnType::Object,
            &[
                JValue::Object(&name).as_jni(),
                JValue::Int(width).as_jni(),
                JValue::Int(height).as_jni(),
                JValue::Int(0).as_jni(),
                JValue::Object(surface).as_jni(),
            ],
        )
    }
    .map_err(|error| format!("DisplayManager.createVirtualDisplay: {error}"))?
    .l()
    .map_err(|error| format!("DisplayManager.createVirtualDisplay value: {error}"))
}

#[allow(clippy::too_many_arguments)]
fn call_display<'local>(
    env: &mut JNIEnv<'local>,
    surface_control: &jni::objects::JClass<'local>,
    create_display: jni::objects::JStaticMethodID,
    name: &str,
    surface: &JObject<'local>,
    phys_width: i32,
    phys_height: i32,
    width: i32,
    height: i32,
) -> Result<JObject<'local>, String> {
    let name = env.new_string(name).map_err(|error| format!("display name: {error}"))?;
    let display = unsafe {
        env.call_static_method_unchecked(
            surface_control,
            create_display,
            ReturnType::Object,
            &[JValue::Object(&name).as_jni(), JValue::Bool(0).as_jni()],
        )
    }
    .map_err(|error| format!("SurfaceControl.createDisplay: {error}"))?
    .l()
    .map_err(|error| format!("SurfaceControl.createDisplay value: {error}"))?;

    let open = env
        .get_static_method_id(surface_control, "openTransaction", "()V")
        .map_err(|error| format!("openTransaction lookup: {error}"))?;
    let set_surface = env
        .get_static_method_id(
            surface_control,
            "setDisplaySurface",
            "(Landroid/os/IBinder;Landroid/view/Surface;)V",
        )
        .map_err(|error| format!("setDisplaySurface lookup: {error}"))?;
    let set_projection = env
        .get_static_method_id(
            surface_control,
            "setDisplayProjection",
            "(Landroid/os/IBinder;ILandroid/graphics/Rect;Landroid/graphics/Rect;)V",
        )
        .map_err(|error| format!("setDisplayProjection lookup: {error}"))?;
    let set_layer_stack = env
        .get_static_method_id(
            surface_control,
            "setDisplayLayerStack",
            "(Landroid/os/IBinder;I)V",
        )
        .map_err(|error| format!("setDisplayLayerStack lookup: {error}"))?;
    let close = env
        .get_static_method_id(surface_control, "closeTransaction", "()V")
        .map_err(|error| format!("closeTransaction lookup: {error}"))?;

    let rect_class = env
        .find_class("android/graphics/Rect")
        .map_err(|error| format!("Rect class: {error}"))?;
    let source_rect = env
        .new_object(
            &rect_class,
            "(IIII)V",
            &[
                JValue::Int(0),
                JValue::Int(0),
                JValue::Int(phys_width),
                JValue::Int(phys_height),
            ],
        )
        .map_err(|error| format!("source Rect: {error}"))?;
    let dest_rect = env
        .new_object(
            &rect_class,
            "(IIII)V",
            &[
                JValue::Int(0),
                JValue::Int(0),
                JValue::Int(width),
                JValue::Int(height),
            ],
        )
        .map_err(|error| format!("dest Rect: {error}"))?;

    unsafe {
        env.call_static_method_unchecked(surface_control, open, ReturnType::Primitive(Primitive::Void), &[])
            .map_err(|error| format!("openTransaction: {error}"))?;
        let result = (|| -> Result<(), String> {
            unsafe {
                env.call_static_method_unchecked(
                    surface_control,
                    set_surface,
                    ReturnType::Primitive(Primitive::Void),
                    &[JValue::Object(&display).as_jni(), JValue::Object(surface).as_jni()],
                )
            }
            .map_err(|error| format!("setDisplaySurface: {error}"))?;
            unsafe {
                env.call_static_method_unchecked(
                    surface_control,
                    set_projection,
                    ReturnType::Primitive(Primitive::Void),
                    &[
                        JValue::Object(&display).as_jni(),
                        JValue::Int(0).as_jni(),
                        JValue::Object(&source_rect).as_jni(),
                        JValue::Object(&dest_rect).as_jni(),
                    ],
                )
            }
            .map_err(|error| format!("setDisplayProjection: {error}"))?;
            unsafe {
                env.call_static_method_unchecked(
                    surface_control,
                    set_layer_stack,
                    ReturnType::Primitive(Primitive::Void),
                    &[JValue::Object(&display).as_jni(), JValue::Int(0).as_jni()],
                )
            }
            .map_err(|error| format!("setDisplayLayerStack: {error}"))?;
            Ok(())
        })();
        let _ = unsafe {
            env.call_static_method_unchecked(
                surface_control,
                close,
                ReturnType::Primitive(Primitive::Void),
                &[],
            )
        };
        result?;
    }
    Ok(display)
}

/// Release a handle returned by [`create`].
pub fn destroy(env: &mut JNIEnv<'_>, display: &JObject<'_>) -> Result<(), String> {
    if env
        .is_instance_of(display, "android/os/IBinder")
        .unwrap_or(false)
    {
        let surface_control = env
            .find_class("android/view/SurfaceControl")
            .map_err(|error| error.to_string())?;
        let destroy_display = env
            .get_static_method_id(&surface_control, "destroyDisplay", "(Landroid/os/IBinder;)V")
            .map_err(|error| error.to_string())?;
        unsafe {
            env.call_static_method_unchecked(
                &surface_control,
                destroy_display,
                ReturnType::Primitive(Primitive::Void),
                &[JValue::Object(display).as_jni()],
            )
        }
        .map_err(|error| error.to_string())?;
    } else {
        env.call_method(display, "release", "()V", &[])
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

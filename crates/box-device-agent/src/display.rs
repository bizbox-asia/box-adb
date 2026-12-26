//! Virtual display creation and logical size, driven from Rust.
//!
//! Android 14 exposes `SurfaceControl.createDisplay` + display transactions;
//! Android 15 removed it, so `DisplayManager.createVirtualDisplay` is used
//! there. Both paths live here and Java only keeps the returned handle.

#![cfg(target_os = "android")]

use jni::JNIEnv;
use jni::objects::{JIntArray, JObject, JString, JValue};
use jni::signature::{Primitive, ReturnType};

/// Clear the pending exception left by a failed optional lookup.
fn clear(env: &mut JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

#[derive(Debug, Clone)]
pub struct DisplayInfo {
    pub id: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: i32,
    pub rotation: i32,
    pub layer_stack: i32,
    pub kind: String,
    pub name: String,
}

fn display_kind(type_code: i32) -> &'static str {
    match type_code {
        1 => "internal",
        2 => "external",
        3 => "wifi",
        4 => "overlay",
        5 => "virtual",
        _ => "unknown",
    }
}

/// Query `DisplayManagerGlobal.getDisplayInfo(displayId)`.
pub fn info(env: &mut JNIEnv<'_>, display_id: i32) -> Option<DisplayInfo> {
    let result = (|| -> Option<DisplayInfo> {
        let manager = env
            .find_class("android/hardware/display/DisplayManagerGlobal")
            .ok()?;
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
                &[JValue::Int(display_id)],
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
        if width <= 0 || height <= 0 {
            return None;
        }
        let rotation = env
            .get_field(&info, "rotation", "I")
            .ok()
            .and_then(|value| value.i().ok())
            .unwrap_or(0);
        let layer_stack = env
            .get_field(&info, "layerStack", "I")
            .ok()
            .and_then(|value| value.i().ok())
            .unwrap_or(0);
        let dpi = env
            .get_field(&info, "logicalDensityDpi", "I")
            .ok()
            .and_then(|value| value.i().ok())
            .or_else(|| {
                clear(env);
                env.get_field(&info, "densityDpi", "I")
                    .ok()
                    .and_then(|value| value.i().ok())
            })
            .unwrap_or(0);
        let type_code = env
            .get_field(&info, "type", "I")
            .ok()
            .and_then(|value| value.i().ok())
            .unwrap_or(0);
        let name_obj = env
            .get_field(&info, "name", "Ljava/lang/String;")
            .ok()
            .and_then(|value| value.l().ok())
            .filter(|value| !value.is_null());
        let name = match name_obj {
            Some(value) => {
                let jstr = JString::from(value);
                env.get_string(&jstr).map(Into::into).unwrap_or_default()
            }
            None => String::new(),
        };
        Some(DisplayInfo {
            id: display_id,
            width,
            height,
            dpi,
            rotation,
            layer_stack,
            kind: display_kind(type_code).to_owned(),
            name,
        })
    })();
    if result.is_none() {
        clear(env);
    }
    result
}

/// List all displays reported by `DisplayManagerGlobal.getDisplayIds()`.
pub fn list(env: &mut JNIEnv<'_>) -> Result<Vec<box_proto::DisplayDescriptor>, String> {
    let result = (|| -> Result<Vec<box_proto::DisplayDescriptor>, String> {
        let manager = env
            .find_class("android/hardware/display/DisplayManagerGlobal")
            .map_err(|error| format!("DisplayManagerGlobal class: {error}"))?;
        let get_instance = env
            .get_static_method_id(
                &manager,
                "getInstance",
                "()Landroid/hardware/display/DisplayManagerGlobal;",
            )
            .map_err(|error| format!("DisplayManagerGlobal.getInstance lookup: {error}"))?;
        let instance = unsafe {
            env.call_static_method_unchecked(&manager, get_instance, ReturnType::Object, &[])
        }
        .map_err(|error| format!("DisplayManagerGlobal.getInstance: {error}"))?
        .l()
        .map_err(|error| format!("DisplayManagerGlobal.getInstance value: {error}"))?;
        let ids = env
            .call_method(&instance, "getDisplayIds", "()[I", &[])
            .map_err(|error| format!("getDisplayIds: {error}"))?
            .l()
            .map_err(|error| format!("getDisplayIds value: {error}"))?;
        if ids.is_null() {
            return Ok(Vec::new());
        }
        let ids = JIntArray::from(ids);
        let len = env
            .get_array_length(&ids)
            .map_err(|error| format!("getDisplayIds length: {error}"))?;
        let mut raw = vec![0i32; len as usize];
        env.get_int_array_region(&ids, 0, &mut raw)
            .map_err(|error| format!("getDisplayIds values: {error}"))?;
        let mut displays = Vec::with_capacity(raw.len());
        for id in raw {
            if let Some(info) = info(env, id) {
                displays.push(box_proto::DisplayDescriptor {
                    id: info.id,
                    width: info.width,
                    height: info.height,
                    dpi: info.dpi,
                    rotation: info.rotation,
                    kind: info.kind,
                    name: info.name,
                });
            }
        }
        Ok(displays)
    })();
    if result.is_err() {
        clear(env);
    }
    result
}

/// Current logical display size, or the Pixel-5 default when unavailable.
pub fn logical_size(env: &mut JNIEnv<'_>) -> (i32, i32) {
    info(env, 0)
        .map(|info| (info.width, info.height))
        .filter(|(width, height)| *width > 0 && *height > 0)
        .unwrap_or((1080, 2340))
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
    create_for_display(
        env,
        name,
        phys_width,
        phys_height,
        width,
        height,
        surface,
        0,
        0,
    )
}

/// Create a virtual display mirroring `display_id` whose layer stack is `layer_stack`.
#[allow(clippy::too_many_arguments)]
pub fn create_for_display<'local>(
    env: &mut JNIEnv<'local>,
    name: &str,
    phys_width: i32,
    phys_height: i32,
    width: i32,
    height: i32,
    surface: &JObject<'local>,
    display_id: i32,
    layer_stack: i32,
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
            layer_stack,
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
                JValue::Int(display_id).as_jni(),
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
    layer_stack: i32,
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
                    &[JValue::Object(&display).as_jni(), JValue::Int(layer_stack).as_jni()],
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

/// Create a brand-new virtual display through the Java helper and return its display id.
pub fn create_virtual_display(
    env: &mut JNIEnv<'_>,
    width: i32,
    height: i32,
    dpi: i32,
    surface: &JObject<'_>,
) -> Result<i32, String> {
    let class = env
        .find_class("com/bizbox/boxagent/Server")
        .map_err(|error| format!("Server class: {error}"))?;
    let method = env
        .get_static_method_id(
            &class,
            "createVirtualDisplay",
            "(Landroid/view/Surface;III)I",
        )
        .map_err(|error| format!("Server.createVirtualDisplay lookup: {error}"))?;
    let value = unsafe {
        env.call_static_method_unchecked(
            &class,
            method,
            ReturnType::Primitive(Primitive::Int),
            &[
                JValue::Object(surface).as_jni(),
                JValue::Int(width).as_jni(),
                JValue::Int(height).as_jni(),
                JValue::Int(dpi).as_jni(),
            ],
        )
    }
    .map_err(|error| format!("Server.createVirtualDisplay: {error}"))?
    .i()
    .map_err(|error| format!("Server.createVirtualDisplay value: {error}"))?;
    if value <= 0 {
        Err(format!("Server.createVirtualDisplay failed ({value})"))
    } else {
        Ok(value)
    }
}

/// Release the virtual display created by [`create_virtual_display`].
pub fn release_virtual_display(env: &mut JNIEnv<'_>) -> Result<(), String> {
    let class = env
        .find_class("com/bizbox/boxagent/Server")
        .map_err(|error| format!("Server class: {error}"))?;
    let method = env
        .get_static_method_id(&class, "releaseVirtualDisplay", "()V")
        .map_err(|error| format!("Server.releaseVirtualDisplay lookup: {error}"))?;
    unsafe {
        env.call_static_method_unchecked(
            &class,
            method,
            ReturnType::Primitive(Primitive::Void),
            &[],
        )
    }
    .map_err(|error| format!("Server.releaseVirtualDisplay: {error}"))?;
    Ok(())
}

/// Ask the Java helper for the best camera capture size within `max_size`.
pub fn choose_camera_size(
    env: &mut JNIEnv<'_>,
    facing: &str,
    max_size: i32,
) -> Option<(i32, i32)> {
    let result = (|| -> Option<(i32, i32)> {
        let class = env.find_class("com/bizbox/boxagent/Server").ok()?;
        let method = env
            .get_static_method_id(&class, "chooseCameraSize", "(Ljava/lang/String;I)[I")
            .ok()?;
        let facing = env.new_string(facing).ok()?;
        let array = unsafe {
            env.call_static_method_unchecked(
                &class,
                method,
                ReturnType::Object,
                &[
                    JValue::Object(&facing).as_jni(),
                    JValue::Int(max_size).as_jni(),
                ],
            )
        }
        .ok()?
        .l()
        .ok()?;
        if array.is_null() {
            return None;
        }
        let array = JIntArray::from(array);
        let len = env.get_array_length(&array).ok()?;
        if len < 2 {
            return None;
        }
        let mut raw = [0i32; 2];
        env.get_int_array_region(&array, 0, &mut raw).ok()?;
        (raw[0] > 0 && raw[1] > 0).then_some((raw[0], raw[1]))
    })();
    if result.is_none() {
        clear(env);
    }
    result
}

/// Start camera preview into `surface` through the Java helper.
pub fn start_camera(
    env: &mut JNIEnv<'_>,
    surface: &JObject<'_>,
    facing: &str,
) -> Result<(), String> {
    let result = (|| -> Result<Option<String>, String> {
        let class = env
            .find_class("com/bizbox/boxagent/Server")
            .map_err(|error| format!("Server class: {error}"))?;
        let method = env
            .get_static_method_id(
                &class,
                "startCamera",
                "(Landroid/view/Surface;Ljava/lang/String;)Ljava/lang/String;",
            )
            .map_err(|error| format!("Server.startCamera lookup: {error}"))?;
        let facing = env
            .new_string(facing)
            .map_err(|error| format!("camera facing string: {error}"))?;
        let value = unsafe {
            env.call_static_method_unchecked(
                &class,
                method,
                ReturnType::Object,
                &[
                    JValue::Object(surface).as_jni(),
                    JValue::Object(&facing).as_jni(),
                ],
            )
        }
        .map_err(|error| format!("Server.startCamera: {error}"))?
        .l()
        .map_err(|error| format!("Server.startCamera value: {error}"))?;
        if value.is_null() {
            return Ok(None);
        }
        let message: String = env
            .get_string(&JString::from(value))
            .map_err(|error| format!("Server.startCamera message: {error}"))?
            .into();
        Ok(Some(message))
    })();
    match result {
        Ok(None) => Ok(()),
        Ok(Some(message)) => Err(message),
        Err(error) => {
            clear(env);
            Err(error)
        }
    }
}

/// Stop the camera capture started by [`start_camera`].
pub fn stop_camera(env: &mut JNIEnv<'_>) -> Result<(), String> {
    let class = env
        .find_class("com/bizbox/boxagent/Server")
        .map_err(|error| format!("Server class: {error}"))?;
    let method = env
        .get_static_method_id(&class, "stopCamera", "()V")
        .map_err(|error| format!("Server.stopCamera lookup: {error}"))?;
    unsafe {
        env.call_static_method_unchecked(
            &class,
            method,
            ReturnType::Primitive(Primitive::Void),
            &[],
        )
    }
    .map_err(|error| format!("Server.stopCamera: {error}"))?;
    Ok(())
}

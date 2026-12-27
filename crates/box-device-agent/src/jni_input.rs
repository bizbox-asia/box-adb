//! Android input and clipboard driven directly from Rust (migration Phase 2/4).
//!
//! Java keeps no input logic: this module owns the `InputManager` instance,
//! builds `MotionEvent`/`KeyEvent` objects through JNI, keeps the multi-pointer
//! touch state and talks to the clipboard service.

#![cfg(target_os = "android")]

use jni::JNIEnv;
use jni::objects::{
    GlobalRef, JClass, JFieldID, JLongArray, JMethodID, JObject, JObjectArray, JStaticMethodID,
    JString, JValue,
};
use jni::signature::{Primitive, ReturnType};

use box_proto::{MouseAction, TouchAction};
use std::sync::atomic::{AtomicI32, Ordering};

static TARGET_DISPLAY_ID: AtomicI32 = AtomicI32::new(0);

/// Select the display that injected input events should target (0 = default display).
pub fn set_target_display_id(display_id: i32) {
    TARGET_DISPLAY_ID.store(display_id.max(0), Ordering::Relaxed);
}

/// Display currently targeted by injected input (0 = default display).
pub fn target_display_id() -> i32 {
    TARGET_DISPLAY_ID.load(Ordering::Relaxed)
}

const ACTION_DOWN: i32 = 0;
const ACTION_UP: i32 = 1;
const ACTION_MOVE: i32 = 2;
const ACTION_POINTER_DOWN: i32 = 5;
const ACTION_POINTER_UP: i32 = 6;
const ACTION_HOVER_MOVE: i32 = 7;
const ACTION_SCROLL: i32 = 8;
const ACTION_POINTER_INDEX_SHIFT: i32 = 8;

const TOOL_TYPE_FINGER: i32 = 1;
const TOOL_TYPE_MOUSE: i32 = 3;
const SOURCE_TOUCHSCREEN: i32 = 0x1002;
const SOURCE_MOUSE: i32 = 0x2002;
const AXIS_HSCROLL: i32 = 12;
const AXIS_VSCROLL: i32 = 13;
const KEYCODE_PASTE: i32 = 279;
const MAX_POINTERS: usize = 10;

const MOTION_OBTAIN: &str = "(JJII[Landroid/view/MotionEvent$PointerProperties;\
[Landroid/view/MotionEvent$PointerCoords;IIFFIIII)Landroid/view/MotionEvent;";

// Clipboard AIDL signatures vary per release. The byte string describes each
// argument: c = ClipData, s = calling package, a = attribution tag (null),
// i = int (user/device id).
const SET_CANDIDATES: &[(&str, &[u8])] = &[
    ("(Landroid/content/ClipData;Ljava/lang/String;II)V", b"csii"),
    ("(Landroid/content/ClipData;Ljava/lang/String;I)V", b"csi"),
    ("(Landroid/content/ClipData;Ljava/lang/String;)V", b"cs"),
    ("(Landroid/content/ClipData;Ljava/lang/String;Ljava/lang/String;II)V", b"csaii"),
    ("(Landroid/content/ClipData;Ljava/lang/String;Ljava/lang/String;I)V", b"csai"),
];
const GET_CANDIDATES: &[(&str, &[u8])] = &[
    ("(Ljava/lang/String;II)Landroid/content/ClipData;", b"sii"),
    ("(Ljava/lang/String;I)Landroid/content/ClipData;", b"si"),
    ("(Ljava/lang/String;)Landroid/content/ClipData;", b"s"),
    ("(Ljava/lang/String;Ljava/lang/String;II)Landroid/content/ClipData;", b"saII"),
    ("(Ljava/lang/String;Ljava/lang/String;I)Landroid/content/ClipData;", b"sai"),
];

#[derive(Clone, Copy, Default)]
struct Pointer {
    id: i32,
    x: i32,
    y: i32,
    pressure: f32,
    size: f32,
}

/// JNI handles and touch state owned by Rust.
pub struct InputHandles<'local> {
    manager: GlobalRef,
    inject: JMethodID,
    clock: JClass<'local>,
    uptime: JStaticMethodID,

    motion: JClass<'local>,
    obtain_motion: JStaticMethodID,
    props: JClass<'local>,
    props_ctor: JMethodID,
    props_id: JFieldID,
    props_tool: JFieldID,
    coords: JClass<'local>,
    coords_ctor: JMethodID,
    coords_x: JFieldID,
    coords_y: JFieldID,
    coords_pressure: JFieldID,
    coords_size: JFieldID,

    key: JClass<'local>,
    key_ctor: JMethodID,
    set_display_id: Option<JMethodID>,
    /// `(ids_class, surface_control, ids, token, power)`.
    display: Option<(JClass<'local>, JClass<'local>, JStaticMethodID, JStaticMethodID, JStaticMethodID)>,

    clipboard: Option<GlobalRef>,
    set_clip: Option<(JMethodID, &'static [u8])>,
    get_clip: Option<(JMethodID, &'static [u8])>,

    down_time: i64,
    pointers: [Pointer; MAX_POINTERS],
    active: usize,
}

/// Clear a pending Java exception after a failed optional JNI lookup.
fn clear_exception(env: &mut JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

/// Load a class from `SYSTEMSERVERCLASSPATH` through the system-server loader.
fn system_server_class<'local>(
    env: &mut JNIEnv<'local>,
    bootstrap: &JClass<'local>,
    name: &str,
) -> Option<JClass<'local>> {
    let result = load_system_server_class(env, bootstrap, name);
    if result.is_none() {
        clear_exception(env);
    }
    result
}

fn load_system_server_class<'local>(
    env: &mut JNIEnv<'local>,
    bootstrap: &JClass<'local>,
    name: &str,
) -> Option<JClass<'local>> {
    let classpath = std::env::var("SYSTEMSERVERCLASSPATH").ok()?;
    let factory = env.find_class("com/android/internal/os/ClassLoaderFactory").ok()?;
    let create = match env.get_static_method_id(
        &factory,
        "createClassLoader",
        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/ClassLoader;IZLjava/lang/String;)Ljava/lang/ClassLoader;",
    ) {
        Ok(id) => id,
        Err(_) => {
            let _ = env.exception_clear();
            return None;
        }
    };
    let classpath = env.new_string(classpath).ok()?;
    let null = JObject::null();
    let parent = env
        .call_method(bootstrap, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
        .ok()?
        .l()
        .ok()?;
    let loader = unsafe {
        env.call_static_method_unchecked(
            &factory,
            create,
            ReturnType::Object,
            &[
                JValue::Object(&classpath).as_jni(),
                JValue::Object(&null).as_jni(),
                JValue::Object(&null).as_jni(),
                JValue::Object(&parent).as_jni(),
                JValue::Int(0).as_jni(),
                JValue::Bool(1).as_jni(),
                JValue::Object(&null).as_jni(),
            ],
        )
    }
    .ok()?
    .l()
    .ok()?;
    let name = env.new_string(name).ok()?;
    let class = env
        .call_method(
            &loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name)],
        )
        .ok()?
        .l()
        .ok()?;
    Some(JClass::from(class))
}

impl<'local> InputHandles<'local> {
    pub fn new(env: &mut JNIEnv<'local>) -> Option<Self> {
        let result = Self::init(env);
        if result.is_none() {
            clear_exception(env);
        }
        result
    }

    fn init(env: &mut JNIEnv<'local>) -> Option<Self> {
        let clock = env.find_class("android/os/SystemClock").ok()?;
        let uptime = env.get_static_method_id(&clock, "uptimeMillis", "()J").ok()?;

        // InputManager moved to InputManagerGlobal in Android 14.
        let mut agent = None;
        for name in [
            "android/hardware/input/InputManagerGlobal",
            "android/hardware/input/InputManager",
        ] {
            let Ok(class) = env.find_class(name) else {
                clear_exception(env);
                continue;
            };
            let Ok(get_instance) = env.get_static_method_id(&class, "getInstance", "()Landroid/hardware/input/InputManagerGlobal;")
                .or_else(|_| {
                    let _ = env.exception_clear();
                    env.get_static_method_id(&class, "getInstance", "()Landroid/hardware/input/InputManager;")
                })
            else {
                let _ = env.exception_clear();
                continue;
            };
            let Ok(instance) = (unsafe {
                env.call_static_method_unchecked(&class, get_instance, ReturnType::Object, &[])
            })
            .and_then(|value| value.l()) else {
                let _ = env.exception_clear();
                continue;
            };
            let Ok(manager_class) = env.get_object_class(&instance) else {
                continue;
            };
            let Ok(inject) = env.get_method_id(
                &manager_class,
                "injectInputEvent",
                "(Landroid/view/InputEvent;I)Z",
            ) else {
                let _ = env.exception_clear();
                continue;
            };
            let Ok(manager) = env.new_global_ref(instance) else {
                continue;
            };
            agent = Some((manager, inject));
            break;
        }
        let (manager, inject) = agent?;

        let motion = env.find_class("android/view/MotionEvent").ok()?;
        let obtain_motion = env
            .get_static_method_id(&motion, "obtain", MOTION_OBTAIN)
            .ok()?;
        let props = env
            .find_class("android/view/MotionEvent$PointerProperties")
            .ok()?;
        let props_ctor = env.get_method_id(&props, "<init>", "()V").ok()?;
        let props_id = env.get_field_id(&props, "id", "I").ok()?;
        let props_tool = env.get_field_id(&props, "toolType", "I").ok()?;
        let coords = env
            .find_class("android/view/MotionEvent$PointerCoords")
            .ok()?;
        let coords_ctor = env.get_method_id(&coords, "<init>", "()V").ok()?;
        let coords_x = env.get_field_id(&coords, "x", "F").ok()?;
        let coords_y = env.get_field_id(&coords, "y", "F").ok()?;
        let coords_pressure = env.get_field_id(&coords, "pressure", "F").ok()?;
        let coords_size = env.get_field_id(&coords, "size", "F").ok()?;

        let key = env.find_class("android/view/KeyEvent").ok()?;
        let key_ctor = env.get_method_id(&key, "<init>", "(JJIIIIII)V").ok()?;

        let set_display_id = match env.find_class("android/view/InputEvent") {
            Ok(class) => match env.get_method_id(&class, "setDisplayId", "(I)V") {
                Ok(id) => Some(id),
                Err(_) => {
                    clear_exception(env);
                    None
                }
            },
            Err(_) => {
                clear_exception(env);
                None
            }
        };

        // Every failed lookup leaves a pending exception: clear it before the
        // next GetStaticMethodID or ART aborts the process.
        fn static_method(
            env: &mut JNIEnv<'_>,
            class: &JClass<'_>,
            name: &str,
            sig: &str,
        ) -> Option<JStaticMethodID> {
            match env.get_static_method_id(class, name, sig) {
                Ok(id) => Some(id),
                Err(_) => {
                    let _ = env.exception_clear();
                    None
                }
            }
        }
        let display = env.find_class("android/view/SurfaceControl").ok().and_then(|surface_control| {
            let power = static_method(
                env,
                &surface_control,
                "setDisplayPowerMode",
                "(Landroid/os/IBinder;I)V",
            )?;
            if let (Some(ids), Some(token)) = (
                static_method(env, &surface_control, "getPhysicalDisplayIds", "()[J"),
                static_method(
                    env,
                    &surface_control,
                    "getPhysicalDisplayToken",
                    "(J)Landroid/os/IBinder;",
                ),
            ) {
                let ids_class = env.find_class("android/view/SurfaceControl").ok()?;
                return Some((ids_class, surface_control, ids, token, power));
            }
            // Android 14 moved the display ids to DisplayControl, which is
            // not on the app_process classpath: load it through the
            // system-server class loader (same trick as the old Java code).
            let display_control = match env.find_class("com/android/server/display/DisplayControl") {
                Ok(class) => class,
                Err(_) => {
                    let _ = env.exception_clear();
                    system_server_class(env, &surface_control, "com.android.server.display.DisplayControl")?
                }
            };
            // DisplayControl's native methods live in libandroid_servers,
            // which app_process has not loaded: load it like the Java code did.
            let runtime_class = env.find_class("java/lang/Runtime").ok()?;
            let runtime = env
                .call_static_method(&runtime_class, "getRuntime", "()Ljava/lang/Runtime;", &[])
                .ok()?
                .l()
                .ok()?;
            let load = env
                .get_method_id(
                    &runtime_class,
                    "loadLibrary0",
                    "(Ljava/lang/Class;Ljava/lang/String;)V",
                )
                .ok()?;
            let library = env.new_string("android_servers").ok()?;
            unsafe {
                env.call_method_unchecked(
                    &runtime,
                    load,
                    ReturnType::Primitive(Primitive::Void),
                    &[
                        JValue::Object(&display_control).as_jni(),
                        JValue::Object(&library).as_jni(),
                    ],
                )
            }
            .ok()?;

            let ids = static_method(env, &display_control, "getPhysicalDisplayIds", "()[J")?;
            let token = static_method(
                env,
                &display_control,
                "getPhysicalDisplayToken",
                "(J)Landroid/os/IBinder;",
            )?;
            Some((display_control, surface_control, ids, token, power))
        });
        if display.is_none() {
            clear_exception(env);
        }

        let mut handles = Self {
            manager,
            inject,
            clock,
            uptime,
            motion,
            obtain_motion,
            props,
            props_ctor,
            props_id,
            props_tool,
            coords,
            coords_ctor,
            coords_x,
            coords_y,
            coords_pressure,
            coords_size,
            key,
            key_ctor,
            set_display_id,
            display,
            clipboard: None,
            set_clip: None,
            get_clip: None,
            down_time: 0,
            pointers: [Pointer::default(); MAX_POINTERS],
            active: 0,
        };
        handles.init_clipboard(env);
        Some(handles)
    }

    fn init_clipboard(&mut self, env: &mut JNIEnv<'local>) {
        let result = (|| -> Result<(), String> {
            let service_manager = env
                .find_class("android/os/ServiceManager")
                .map_err(|error| error.to_string())?;
            let get_service = env
                .get_static_method_id(
                    &service_manager,
                    "getService",
                    "(Ljava/lang/String;)Landroid/os/IBinder;",
                )
                .map_err(|error| error.to_string())?;
            let name = env
                .new_string("clipboard")
                .map_err(|error| error.to_string())?;
            let binder = unsafe {
                env.call_static_method_unchecked(
                    &service_manager,
                    get_service,
                    ReturnType::Object,
                    &[JValue::Object(&name).as_jni()],
                )
            }
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
            if binder.is_null() {
                return Err("clipboard service missing".to_owned());
            }
            let stub = env
                .find_class("android/content/IClipboard$Stub")
                .map_err(|error| error.to_string())?;
            let as_interface = env
                .get_static_method_id(
                    &stub,
                    "asInterface",
                    "(Landroid/os/IBinder;)Landroid/content/IClipboard;",
                )
                .map_err(|error| error.to_string())?;
            let clipboard = unsafe {
                env.call_static_method_unchecked(
                    &stub,
                    as_interface,
                    ReturnType::Object,
                    &[JValue::Object(&binder).as_jni()],
                )
            }
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
            let clipboard_class = env
                .get_object_class(&clipboard)
                .map_err(|error| error.to_string())?;

            let set_clip = SET_CANDIDATES.iter().find_map(|(signature, kinds)| {
                let found = env
                    .get_method_id(&clipboard_class, "setPrimaryClip", *signature)
                    .ok();
                if found.is_none() {
                    let _ = env.exception_clear();
                }
                found.map(|id| (id, *kinds))
            });
            let get_clip = GET_CANDIDATES.iter().find_map(|(signature, kinds)| {
                let found = env
                    .get_method_id(&clipboard_class, "getPrimaryClip", *signature)
                    .ok();
                if found.is_none() {
                    let _ = env.exception_clear();
                }
                found.map(|id| (id, *kinds))
            });

            let clipboard = env
                .new_global_ref(clipboard)
                .map_err(|error| error.to_string())?;
            self.clipboard = Some(clipboard);
            self.set_clip = set_clip;
            self.get_clip = get_clip;
            Ok(())
        })();
        if result.is_err() {
            clear_exception(env);
        }
    }

    fn now(&self, env: &mut JNIEnv<'local>) -> i64 {
        let value = unsafe {
            env.call_static_method_unchecked(
                &self.clock,
                self.uptime,
                ReturnType::Primitive(Primitive::Long),
                &[],
            )
        };
        match value.and_then(|value| value.j()) {
            Ok(now) => now,
            Err(_) => {
                clear_exception(env);
                0
            }
        }
    }

    fn inject_event(&mut self, env: &mut JNIEnv<'local>, event: &JObject<'local>) -> Result<(), String> {
        let display_id = TARGET_DISPLAY_ID.load(Ordering::Relaxed);
        if display_id > 0
            && let Some(set_display_id) = self.set_display_id
        {
            let _ = unsafe {
                env.call_method_unchecked(
                    event,
                    set_display_id,
                    ReturnType::Primitive(Primitive::Void),
                    &[JValue::Int(display_id).as_jni()],
                )
            };
        }
        let injected = unsafe {
            env.call_method_unchecked(
                self.manager.as_obj(),
                self.inject,
                ReturnType::Primitive(Primitive::Boolean),
                &[JValue::Object(event).as_jni(), JValue::Int(0).as_jni()],
            )
        }
        .map_err(|error| error.to_string())?
        .z()
        .map_err(|error| error.to_string())?;
        if injected {
            Ok(())
        } else {
            Err("injectInputEvent returned false".to_owned())
        }
    }

    fn pointer_arrays(
        &self,
        env: &mut JNIEnv<'local>,
        pointers: &[Pointer],
        tool_type: i32,
    ) -> Result<(JObjectArray<'local>, JObjectArray<'local>), String> {
        let props = env
            .new_object_array(pointers.len() as i32, &self.props, JObject::null())
            .map_err(|error| error.to_string())?;
        let coords = env
            .new_object_array(pointers.len() as i32, &self.coords, JObject::null())
            .map_err(|error| error.to_string())?;
        for (index, pointer) in pointers.iter().enumerate() {
            let prop = unsafe { env.new_object_unchecked(&self.props, self.props_ctor, &[]) }
                .map_err(|error| error.to_string())?;
            env.set_field_unchecked(&prop, self.props_id, JValue::Int(pointer.id))
                .map_err(|error| error.to_string())?;
            env.set_field_unchecked(&prop, self.props_tool, JValue::Int(tool_type))
                .map_err(|error| error.to_string())?;
            env.set_object_array_element(&props, index as i32, &prop)
                .map_err(|error| error.to_string())?;

            let coord = unsafe { env.new_object_unchecked(&self.coords, self.coords_ctor, &[]) }
                .map_err(|error| error.to_string())?;
            for (field, value) in [
                (self.coords_x, pointer.x as f32),
                (self.coords_y, pointer.y as f32),
                (self.coords_pressure, pointer.pressure),
                (self.coords_size, pointer.size),
            ] {
                env.set_field_unchecked(&coord, field, JValue::Float(value))
                    .map_err(|error| error.to_string())?;
            }
            env.set_object_array_element(&coords, index as i32, &coord)
                .map_err(|error| error.to_string())?;
        }
        Ok((props, coords))
    }

    #[allow(clippy::too_many_arguments)]
    fn obtain(
        &self,
        env: &mut JNIEnv<'local>,
        down_time: i64,
        now: i64,
        action: i32,
        props: &JObjectArray<'local>,
        coords: &JObjectArray<'local>,
        buttons: i32,
        source: i32,
    ) -> Result<JObject<'local>, String> {
        let count = env.get_array_length(props).map_err(|error| error.to_string())? as i32;
        // Local-reference wrappers without ownership: JObject has no Drop.
        let props_obj: JObject<'local> = unsafe { JObject::from_raw(props.as_raw()) };
        let coords_obj: JObject<'local> = unsafe { JObject::from_raw(coords.as_raw()) };
        unsafe {
            env.call_static_method_unchecked(
                &self.motion,
                self.obtain_motion,
                ReturnType::Object,
                &[
                    JValue::Long(down_time).as_jni(),
                    JValue::Long(now).as_jni(),
                    JValue::Int(action).as_jni(),
                    JValue::Int(count).as_jni(),
                    JValue::Object(&props_obj).as_jni(),
                    JValue::Object(&coords_obj).as_jni(),
                    JValue::Int(0).as_jni(),
                    JValue::Int(buttons).as_jni(),
                    JValue::Float(1.0).as_jni(),
                    JValue::Float(1.0).as_jni(),
                    JValue::Int(0).as_jni(),
                    JValue::Int(0).as_jni(),
                    JValue::Int(source).as_jni(),
                    JValue::Int(0).as_jni(),
                ],
            )
        }
        .map_err(|error| error.to_string())?
        .l()
        .map_err(|error| error.to_string())
    }

    pub fn inject_touch(
        &mut self,
        env: &mut JNIEnv<'local>,
        action: TouchAction,
        pointer_id: u64,
        x: i32,
        y: i32,
    ) -> Result<(), String> {
        let now = self.now(env);
        let id = pointer_id as i32;
        let index = (0..self.active).find(|slot| self.pointers[*slot].id == id);
        let event_action;
        match action {
            TouchAction::Down => {
                let slot = match index {
                    Some(slot) => slot,
                    None => {
                        if self.active >= MAX_POINTERS {
                            return Err("too many pointers".to_owned());
                        }
                        let slot = self.active;
                        self.pointers[slot].id = id;
                        self.active += 1;
                        slot
                    }
                };
                self.pointers[slot].x = x;
                self.pointers[slot].y = y;
                self.pointers[slot].pressure = 1.0;
                self.pointers[slot].size = 1.0;
                if self.active == 1 {
                    self.down_time = now;
                    event_action = ACTION_DOWN;
                } else {
                    event_action =
                        ACTION_POINTER_DOWN | ((slot as i32) << ACTION_POINTER_INDEX_SHIFT);
                }
            }
            TouchAction::Move => {
                let Some(slot) = index else {
                    return Err("pointer not down".to_owned());
                };
                self.pointers[slot].x = x;
                self.pointers[slot].y = y;
                event_action = ACTION_MOVE;
            }
            TouchAction::Up => {
                let Some(slot) = index else {
                    return Err("pointer not down".to_owned());
                };
                self.pointers[slot].x = x;
                self.pointers[slot].y = y;
                self.pointers[slot].pressure = 0.0;
                event_action = if self.active == 1 {
                    ACTION_UP
                } else {
                    ACTION_POINTER_UP | ((slot as i32) << ACTION_POINTER_INDEX_SHIFT)
                };
            }
        }

        let pointers = self.pointers[..self.active].to_vec();
        let (props, coords) = self.pointer_arrays(env, &pointers, TOOL_TYPE_FINGER)?;
        let event = self.obtain(
            env,
            self.down_time,
            now,
            event_action,
            &props,
            &coords,
            0,
            SOURCE_TOUCHSCREEN,
        )?;
        let result = self.inject_event(env, &event);
        let _ = env.call_method(&event, "recycle", "()V", &[]);

        if matches!(action, TouchAction::Up) {
            let slot = index.unwrap_or(0);
            for i in slot..self.active.saturating_sub(1) {
                self.pointers[i] = self.pointers[i + 1];
            }
            self.active = self.active.saturating_sub(1);
            if self.active == 0 {
                self.down_time = 0;
            }
        }
        result
    }

    pub fn inject_key_meta(
        &mut self,
        env: &mut JNIEnv<'local>,
        keycode: i32,
        metastate: i32,
    ) -> Result<(), String> {
        let now = self.now(env);
        let mut ok = true;
        for action in [0i32, 1i32] {
            let event = unsafe {
                env.new_object_unchecked(
                    &self.key,
                    self.key_ctor,
                    &[
                        JValue::Long(now).as_jni(),
                        JValue::Long(now).as_jni(),
                        JValue::Int(action).as_jni(),
                        JValue::Int(keycode).as_jni(),
                        JValue::Int(0).as_jni(),
                        JValue::Int(metastate).as_jni(),
                        JValue::Int(-1).as_jni(),
                        JValue::Int(0).as_jni(),
                    ],
                )
            }
            .map_err(|error| error.to_string())?;
            if self.inject_event(env, &event).is_err() {
                ok = false;
            }
        }
        if ok {
            Ok(())
        } else {
            Err("key injection failed".to_owned())
        }
    }

    pub fn inject_key(&mut self, env: &mut JNIEnv<'local>, keycode: i32) -> Result<(), String> {
        self.inject_key_meta(env, keycode, 0)
    }

    /// Type text by injecting the key events the virtual keyboard character map
    /// produces for it (`--legacy-paste`). Characters the device layout cannot
    /// type are skipped by `KeyCharacterMap`.
    pub fn inject_text(&mut self, env: &mut JNIEnv<'local>, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let kcm_class = env
            .find_class("android/view/KeyCharacterMap")
            .map_err(|error| error.to_string())?;
        // KeyCharacterMap.VIRTUAL_KEYBOARD == -1
        let kcm = env
            .call_static_method(
                &kcm_class,
                "load",
                "(I)Landroid/view/KeyCharacterMap;",
                &[JValue::Int(-1)],
            )
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
        let string = env.new_string(text).map_err(|error| error.to_string())?;
        let chars = env
            .call_method(&string, "toCharArray", "()[C", &[])
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
        let events = env
            .call_method(
                &kcm,
                "getEvents",
                "([C)[Landroid/view/KeyEvent;",
                &[JValue::Object(&chars)],
            )
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
        if events.is_null() {
            return Err("no key events for text".to_owned());
        }
        let events = JObjectArray::from(events);
        let count = env
            .get_array_length(&events)
            .map_err(|error| error.to_string())?;
        for index in 0..count {
            let event = env
                .get_object_array_element(&events, index)
                .map_err(|error| error.to_string())?;
            self.inject_event(env, &event)?;
        }
        Ok(())
    }

    pub fn inject_scroll(
        &mut self,
        env: &mut JNIEnv<'local>,
        x: i32,
        y: i32,
        hscroll: i32,
        vscroll: i32,
    ) -> Result<(), String> {
        let now = self.now(env);
        let pointers = [Pointer {
            id: 0,
            x,
            y,
            pressure: 0.0,
            size: 0.0,
        }];
        let (props, coords) = self.pointer_arrays(env, &pointers, TOOL_TYPE_MOUSE)?;
        let coord = env
            .get_object_array_element(&coords, 0)
            .map_err(|error| error.to_string())?;
        for (axis, value) in [(AXIS_HSCROLL, hscroll), (AXIS_VSCROLL, vscroll)] {
            env.call_method(
                &coord,
                "setAxisValue",
                "(IF)V",
                &[JValue::Int(axis), JValue::Float(value as f32)],
            )
            .map_err(|error| error.to_string())?;
        }
        let event = self.obtain(env, now, now, ACTION_SCROLL, &props, &coords, 0, SOURCE_MOUSE)?;
        let result = self.inject_event(env, &event);
        let _ = env.call_method(&event, "recycle", "()V", &[]);
        result
    }

    pub fn inject_mouse(
        &mut self,
        env: &mut JNIEnv<'local>,
        action: MouseAction,
        buttons: u32,
        x: i32,
        y: i32,
    ) -> Result<(), String> {
        let now = self.now(env);
        let event_action = match action {
            MouseAction::HoverMove => ACTION_HOVER_MOVE,
            MouseAction::Down => ACTION_DOWN,
            MouseAction::Up => ACTION_UP,
            MouseAction::Move => ACTION_MOVE,
        };
        let pressure = if matches!(action, MouseAction::Down | MouseAction::Move) {
            1.0
        } else {
            0.0
        };
        let pointers = [Pointer {
            id: 0,
            x,
            y,
            pressure,
            size: 0.0,
        }];
        let (props, coords) = self.pointer_arrays(env, &pointers, TOOL_TYPE_MOUSE)?;
        let event = self.obtain(
            env,
            now,
            now,
            event_action,
            &props,
            &coords,
            buttons as i32,
            SOURCE_MOUSE,
        )?;
        let result = self.inject_event(env, &event);
        let _ = env.call_method(&event, "recycle", "()V", &[]);
        result
    }

    /// Turn the physical display on/off through `SurfaceControl` (Android 14+
    /// exposes the display ids there; older trees also have the delegate).
    pub fn set_display_power(
        &mut self,
        env: &mut JNIEnv<'local>,
        mode: i32,
    ) -> Result<(), String> {
        let Some((ids_class, surface_control, ids, token, power)) = &self.display else {
            return Err("display power API unavailable".to_owned());
        };
        let ids = unsafe {
            env.call_static_method_unchecked(ids_class, *ids, ReturnType::Array, &[])
        }
        .map_err(|error| error.to_string())?
        .l()
        .map_err(|error| error.to_string())?;
        let ids = JLongArray::from(ids);
        let len = env
            .get_array_length(&ids)
            .map_err(|error| error.to_string())?;
        let mut raw = vec![0i64; len as usize];
        env.get_long_array_region(&ids, 0, &mut raw)
            .map_err(|error| error.to_string())?;
        let mut any = false;
        for id in raw {
            let token = unsafe {
                env.call_static_method_unchecked(
                    ids_class,
                    *token,
                    ReturnType::Object,
                    &[JValue::Long(id).as_jni()],
                )
            }
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
            if token.is_null() {
                continue;
            }
            unsafe {
                env.call_static_method_unchecked(
                    surface_control,
                    *power,
                    ReturnType::Primitive(Primitive::Void),
                    &[JValue::Object(&token).as_jni(), JValue::Int(mode).as_jni()],
                )
            }
            .map_err(|error| error.to_string())?;
            any = true;
        }
        if any {
            Ok(())
        } else {
            Err("no physical display token".to_owned())
        }
    }

    pub fn set_clipboard(
        &mut self,
        env: &mut JNIEnv<'local>,
        text: &str,
        paste: bool,
    ) -> Result<(), String> {
        let Some(clipboard) = self.clipboard.as_ref() else {
            return Err("clipboard service unavailable".to_owned());
        };
        let Some((method, kinds)) = self.set_clip else {
            return Err("setPrimaryClip unavailable".to_owned());
        };
        let clip_class = env
            .find_class("android/content/ClipData")
            .map_err(|error| error.to_string())?;
        let new_plain = env
            .get_static_method_id(
                &clip_class,
                "newPlainText",
                "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;",
            )
            .map_err(|error| error.to_string())?;
        let label = env
            .new_string("boxremote")
            .map_err(|error| error.to_string())?;
        let value = env.new_string(text).map_err(|error| error.to_string())?;
        let clip = unsafe {
            env.call_static_method_unchecked(
                &clip_class,
                new_plain,
                ReturnType::Object,
                &[
                    JValue::Object(&label).as_jni(),
                    JValue::Object(&value).as_jni(),
                ],
            )
        }
        .map_err(|error| error.to_string())?
        .l()
        .map_err(|error| error.to_string())?;
        let package = env
            .new_string("com.android.shell")
            .map_err(|error| error.to_string())?;

        let null = JObject::null();
        let mut args = Vec::with_capacity(kinds.len());
        for kind in kinds {
            args.push(match kind {
                b'c' => JValue::Object(&clip).as_jni(),
                b's' => JValue::Object(&package).as_jni(),
                b'a' => JValue::Object(&null).as_jni(),
                _ => JValue::Int(0).as_jni(),
            });
        }
        unsafe {
            env.call_method_unchecked(
                clipboard.as_obj(),
                method,
                ReturnType::Primitive(Primitive::Void),
                &args,
            )
        }
        .map_err(|error| error.to_string())?;
        if paste {
            self.inject_key(env, KEYCODE_PASTE)?;
        }
        Ok(())
    }

    pub fn get_clipboard(&mut self, env: &mut JNIEnv<'local>) -> Result<String, String> {
        let Some(clipboard) = self.clipboard.as_ref() else {
            return Err("clipboard service unavailable".to_owned());
        };
        let Some((method, kinds)) = self.get_clip else {
            return Err("getPrimaryClip unavailable".to_owned());
        };
        let package = env
            .new_string("com.android.shell")
            .map_err(|error| error.to_string())?;
        let null = JObject::null();
        let mut args = Vec::with_capacity(kinds.len());
        for kind in kinds {
            args.push(match kind {
                b's' => JValue::Object(&package).as_jni(),
                b'a' => JValue::Object(&null).as_jni(),
                _ => JValue::Int(0).as_jni(),
            });
        }
        let clip = unsafe {
            env.call_method_unchecked(clipboard.as_obj(), method, ReturnType::Object, &args)
        }
        .map_err(|error| error.to_string())?
        .l()
        .map_err(|error| error.to_string())?;
        if clip.is_null() {
            return Ok(String::new());
        }
        let item = env
            .call_method(
                &clip,
                "getItemAt",
                "(I)Landroid/content/ClipData$Item;",
                &[JValue::Int(0)],
            )
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
        if item.is_null() {
            return Ok(String::new());
        }
        let text = env
            .call_method(&item, "getText", "()Ljava/lang/CharSequence;", &[])
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
        if text.is_null() {
            return Ok(String::new());
        }
        let text = env
            .call_method(&text, "toString", "()Ljava/lang/String;", &[])
            .map_err(|error| error.to_string())?
            .l()
            .map_err(|error| error.to_string())?;
        env.get_string(&JString::from(text))
            .map(Into::into)
            .map_err(|error| error.to_string())
    }
}

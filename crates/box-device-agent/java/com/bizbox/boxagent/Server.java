package com.bizbox.boxagent;

import android.app.UiAutomation;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Bitmap;
import android.graphics.Rect;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.hardware.display.VirtualDisplay;
import android.media.MediaCodec;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.view.Surface;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;

import java.io.ByteArrayOutputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Thin Android shim for `app_process`.
 * Implements #1 (in-RAM getprop + persistent sh), #2 (warm frame reader in Rust),
 * #3 (persistent video/control daemon), and #4 (binary P5UI + event cache).
 */
public final class Server {
    private Server() {}

    private static UiAutomation sUiAutomation;

    /** Rust owns the event journal; Java only forwards accessibility events. */
    private static native void nativeUiEvent(AccessibilityEvent event);

    private static final UiAutomation.OnAccessibilityEventListener sUiListener =
        new UiAutomation.OnAccessibilityEventListener() {
            @Override
            public void onAccessibilityEvent(AccessibilityEvent event) {
                nativeUiEvent(event);
            }
        };


    private static native int nativeStartServer(String ctrlSocket);
    private static native int nativeSendVideoFrame(
        int width, int height, long ptsUs, boolean isConfig, boolean isKeyframe, byte[] data
    );
    private static native byte[] nativeLatestFrame();
    private static native void nativeAudioLoop(String audSocket);
    private static native void nativeVideoLoop(String vidSocket, int maxSize, String videoConfig);

    private static native int nativeSendAudioFrame(
        int sampleRate, int channels, long ptsUs, byte[] data
    );

    public static void main(String[] args) {
        String libPath = args.length > 0 ? args[0] : "/data/local/tmp/libbox_agent.so";
        String ctrlSocket = args.length > 1 ? args[1] : "pixel5_remote_ctrl";
        String vidSocket = args.length > 2 ? args[2] : "";
        String audSocket = args.length > 3 ? args[3] : "";
        final int maxSize = args.length > 4 ? Integer.parseInt(args[4]) : 1280;
        String videoConfig = args.length > 5 ? args[5] : "";

        // Android releases this lock when the owning process exits.
        if (ctrlSocket.matches("box_adb_[0-9a-f]{24}_ctrl")) {
            try (java.io.RandomAccessFile lockFile = new java.io.RandomAccessFile(
                    "/data/local/tmp/" + ctrlSocket + ".lock", "rw");
                 java.nio.channels.FileLock lock = lockFile.getChannel().tryLock()) {
                if (lock != null) {
                    run(libPath, ctrlSocket, vidSocket, audSocket, maxSize, videoConfig);
                }
            } catch (java.io.IOException e) {
                throw new IllegalStateException("Cannot lock agent " + ctrlSocket, e);
            }
            return;
        }
        run(libPath, ctrlSocket, vidSocket, audSocket, maxSize, videoConfig);
    }

    private static void run(String libPath, String ctrlSocket, String vidSocket, String audSocket, int maxSize, String videoConfig) {
        System.load(libPath);

        if (!vidSocket.isEmpty()) {
            final String vSock = vidSocket;
            final String vConfig = videoConfig;
            Thread vidThread = new Thread(new Runnable() {
                @Override
                public void run() {
                    runVideoLoop(vSock, maxSize, vConfig);
                }
            }, "box-video");
            vidThread.setDaemon(true);
            vidThread.start();
        }

        if (!audSocket.isEmpty()) {
            final String aSock = audSocket;
            Thread audThread = new Thread(new Runnable() {
                @Override
                public void run() {
                    runAudioLoop(aSock);
                }
            }, "box-audio");
            audThread.setDaemon(true);
            audThread.start();
        }

        int rc = nativeStartServer(ctrlSocket);
        if (rc != 0) {
            System.err.println("box-agent nativeStartServer failed: " + rc);
        }
        System.exit(rc);
    }

    private static int sFramePhysW = 0;
    private static int sFramePhysH = 0;

    private static int[] scaleImageToMax(int w, int h, int maxSize) {
        if (w <= 0 || h <= 0 || maxSize < 0) {
            return null;
        }
        if (maxSize == 0 || (w <= maxSize && h <= maxSize)) {
            return new int[]{w, h};
        }
        int sw, sh;
        if (w >= h) {
            sw = maxSize;
            sh = (int) (((long) h * (long) maxSize) / (long) w);
        } else {
            sh = maxSize;
            sw = (int) (((long) w * (long) maxSize) / (long) h);
        }
        return new int[]{Math.max(1, sw), Math.max(1, sh)};
    }

    private static int[] scaleToMax(int w, int h, int maxSize) {
        if (w < 16 || h < 16 || maxSize < 0 || (maxSize > 0 && maxSize < 16)) {
            return null;
        }
        if (maxSize == 0 || (w <= maxSize && h <= maxSize)) {
            return new int[]{w & ~1, h & ~1};
        }
        int sw, sh;
        if (w >= h) {
            sw = maxSize;
            sh = (int) (((long) h * (long) maxSize) / (long) w);
        } else {
            sh = maxSize;
            sw = (int) (((long) w * (long) maxSize) / (long) h);
        }
        int aw = sw & ~7;
        int ah = sh & ~7;
        if (aw < 16 || ah < 16) {
            return null;
        }
        return new int[]{aw, ah};
    }

    /** #3: Persistent video daemon loop — stays alive across client disconnects. */
    /**
     * Bridge probe: let VirtualDisplay render into the H.264 input surface
     * created by Rust, then drain the encoded output in Rust.
     */
    /**
     * NDK video session: Rust owns the H.264 encoder and forwards frames over
     * the video socket, Java only owns the VirtualDisplay.
     * Returns 0 (size changed), 1 (client gone) or -1 (error).
     */
    private static void runVideoLoop(String vidSocket, int maxSize, String videoConfig) {
        nativeVideoLoop(vidSocket, maxSize, videoConfig);
    }
    private static void runAudioLoop(String audSocket) {
        nativeAudioLoop(audSocket);
    }

    // Video helpers: new virtual displays and camera capture into the encoder surface.
    private static final int VIRTUAL_DISPLAY_FLAG_PUBLIC = 1;
    private static final int VIRTUAL_DISPLAY_FLAG_PRESENTATION = 2;
    private static final int VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY = 1 << 3;
    private static final int VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH = 1 << 6;
    private static final int VIRTUAL_DISPLAY_FLAG_ROTATES_WITH_CONTENT = 1 << 7;
    private static final int VIRTUAL_DISPLAY_FLAG_DESTROY_CONTENT_ON_REMOVAL = 1 << 8;
    private static final int VIRTUAL_DISPLAY_FLAG_SHOULD_SHOW_SYSTEM_DECORATIONS = 1 << 9;
    private static final int VIRTUAL_DISPLAY_FLAG_TRUSTED = 1 << 10;
    private static final int VIRTUAL_DISPLAY_FLAG_OWN_DISPLAY_GROUP = 1 << 11;
    private static final int VIRTUAL_DISPLAY_FLAG_ALWAYS_UNLOCKED = 1 << 12;
    private static final int VIRTUAL_DISPLAY_FLAG_TOUCH_FEEDBACK_DISABLED = 1 << 13;
    private static final int VIRTUAL_DISPLAY_FLAG_OWN_FOCUS = 1 << 14;
    private static final int VIRTUAL_DISPLAY_FLAG_DEVICE_DISPLAY_GROUP = 1 << 15;

    private static VirtualDisplay sVirtualDisplay;
    private static final Object sVideoLock = new Object();
    private static Context sFakeContext;
    private static CameraManager sCameraManager;
    private static HandlerThread sCameraThread;
    private static CameraDevice sCameraDevice;
    private static CameraCaptureSession sCameraSession;

    /** Create a new virtual display rendering into the encoder surface. Returns its display id or -1. */
    public static int createVirtualDisplay(Surface surface, int width, int height, int dpi) {
        synchronized (sVideoLock) {
            try {
                releaseVirtualDisplayLocked();
                Context context = getFakeContext();
                Constructor<android.hardware.display.DisplayManager> ctor =
                        android.hardware.display.DisplayManager.class.getDeclaredConstructor(Context.class);
                ctor.setAccessible(true);
                android.hardware.display.DisplayManager dm = ctor.newInstance(context);
                int flags = VIRTUAL_DISPLAY_FLAG_PUBLIC
                        | VIRTUAL_DISPLAY_FLAG_PRESENTATION
                        | VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH
                        | VIRTUAL_DISPLAY_FLAG_ROTATES_WITH_CONTENT
                        | VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY
                        | VIRTUAL_DISPLAY_FLAG_SHOULD_SHOW_SYSTEM_DECORATIONS
                        | VIRTUAL_DISPLAY_FLAG_DESTROY_CONTENT_ON_REMOVAL
                        | VIRTUAL_DISPLAY_FLAG_TRUSTED
                        | VIRTUAL_DISPLAY_FLAG_OWN_DISPLAY_GROUP
                        | VIRTUAL_DISPLAY_FLAG_ALWAYS_UNLOCKED
                        | VIRTUAL_DISPLAY_FLAG_TOUCH_FEEDBACK_DISABLED
                        | VIRTUAL_DISPLAY_FLAG_OWN_FOCUS
                        | VIRTUAL_DISPLAY_FLAG_DEVICE_DISPLAY_GROUP;
                VirtualDisplay display = dm.createVirtualDisplay(
                        "box-adb", width, height, dpi, surface, flags);
                if (display == null) {
                    return -1;
                }
                sVirtualDisplay = display;
                return display.getDisplay().getDisplayId();
            } catch (Throwable t) {
                System.err.println("box-agent: createVirtualDisplay failed: " + t);
                t.printStackTrace(System.err);
                return -1;
            }
        }
    }

    /** Release the virtual display created by {@link #createVirtualDisplay}. */
    public static void releaseVirtualDisplay() {
        synchronized (sVideoLock) {
            releaseVirtualDisplayLocked();
        }
    }

    private static void releaseVirtualDisplayLocked() {
        if (sVirtualDisplay != null) {
            try {
                sVirtualDisplay.release();
            } catch (Throwable ignored) {}
            sVirtualDisplay = null;
        }
    }

    /** Choose the largest camera output size within maxSize (0 = unlimited). */
    public static int[] chooseCameraSize(String facing, int maxSize) {
        try {
            CameraManager manager = getCameraManager();
            String cameraId = findCameraId(manager, facing);
            if (cameraId == null) {
                return null;
            }
            CameraCharacteristics characteristics = manager.getCameraCharacteristics(cameraId);
            StreamConfigurationMap configs =
                    characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
            if (configs == null) {
                return null;
            }
            android.util.Size[] sizes = configs.getOutputSizes(MediaCodec.class);
            if (sizes == null || sizes.length == 0) {
                return null;
            }
            android.util.Size best = null;
            for (android.util.Size size : sizes) {
                if (maxSize > 0 && (size.getWidth() > maxSize || size.getHeight() > maxSize)) {
                    continue;
                }
                if (best == null
                        || size.getWidth() > best.getWidth()
                        || (size.getWidth() == best.getWidth()
                                && size.getHeight() > best.getHeight())) {
                    best = size;
                }
            }
            if (best == null) {
                return null;
            }
            return new int[]{best.getWidth(), best.getHeight()};
        } catch (Throwable t) {
            System.err.println("box-agent: chooseCameraSize failed: " + t);
            return null;
        }
    }

    /** Start the selected camera streaming into the encoder surface. Returns null on success. */
    public static String startCamera(final Surface surface, String facing) {
        try {
            stopCamera();
            final CameraManager manager = getCameraManager();
            final String cameraId = findCameraId(manager, facing);
            if (cameraId == null) {
                return "No matching camera found";
            }
            sCameraThread = new HandlerThread("box-camera");
            sCameraThread.start();
            final Handler handler = new Handler(sCameraThread.getLooper());
            final CountDownLatch opened = new CountDownLatch(1);
            final AtomicReference<String> openError = new AtomicReference<>();
            manager.openCamera(cameraId, new CameraDevice.StateCallback() {
                @Override
                public void onOpened(CameraDevice camera) {
                    sCameraDevice = camera;
                    opened.countDown();
                }

                @Override
                public void onDisconnected(CameraDevice camera) {
                    openError.set("Camera disconnected");
                    camera.close();
                    opened.countDown();
                }

                @Override
                public void onError(CameraDevice camera, int error) {
                    openError.set("Camera error " + error);
                    camera.close();
                    opened.countDown();
                }
            }, handler);
            if (!opened.await(5, TimeUnit.SECONDS)) {
                stopCamera();
                return "Timed out opening camera";
            }
            if (openError.get() != null) {
                String error = openError.get();
                stopCamera();
                return error;
            }
            final CameraDevice device = sCameraDevice;
            final CountDownLatch configured = new CountDownLatch(1);
            final AtomicReference<String> sessionError = new AtomicReference<>();
            final List<Surface> outputs = Collections.singletonList(surface);
            device.createCaptureSession(outputs, new CameraCaptureSession.StateCallback() {
                @Override
                public void onConfigured(CameraCaptureSession session) {
                    try {
                        sCameraSession = session;
                        CaptureRequest.Builder builder =
                                device.createCaptureRequest(CameraDevice.TEMPLATE_RECORD);
                        builder.addTarget(surface);
                        session.setRepeatingRequest(builder.build(), null, handler);
                        configured.countDown();
                    } catch (Throwable t) {
                        sessionError.set("Camera request failed: " + t);
                        configured.countDown();
                    }
                }

                @Override
                public void onConfigureFailed(CameraCaptureSession session) {
                    sessionError.set("Camera session configuration failed");
                    configured.countDown();
                }
            }, handler);
            if (!configured.await(5, TimeUnit.SECONDS)) {
                stopCamera();
                return "Timed out configuring camera";
            }
            if (sessionError.get() != null) {
                String error = sessionError.get();
                stopCamera();
                return error;
            }
            return null;
        } catch (Throwable t) {
            stopCamera();
            return "Camera start failed: " + t;
        }
    }

    /** Stop camera capture started by {@link #startCamera}. */
    public static void stopCamera() {
        if (sCameraSession != null) {
            try {
                sCameraSession.stopRepeating();
            } catch (Throwable ignored) {}
            try {
                sCameraSession.close();
            } catch (Throwable ignored) {}
            sCameraSession = null;
        }
        if (sCameraDevice != null) {
            try {
                sCameraDevice.close();
            } catch (Throwable ignored) {}
            sCameraDevice = null;
        }
        if (sCameraThread != null) {
            try {
                sCameraThread.quitSafely();
            } catch (Throwable ignored) {}
            sCameraThread = null;
        }
    }

    private static CameraManager getCameraManager() throws Exception {
        if (sCameraManager != null) {
            return sCameraManager;
        }
        Constructor<CameraManager> ctor =
                CameraManager.class.getDeclaredConstructor(Context.class);
        ctor.setAccessible(true);
        sCameraManager = ctor.newInstance(getFakeContext());
        return sCameraManager;
    }

    private static String findCameraId(CameraManager manager, String facing)
            throws CameraAccessException {
        String[] ids = manager.getCameraIdList();
        if (ids == null || ids.length == 0) {
            return null;
        }
        int wanted;
        boolean filter = true;
        if ("front".equals(facing)) {
            wanted = CameraCharacteristics.LENS_FACING_FRONT;
        } else if ("back".equals(facing)) {
            wanted = CameraCharacteristics.LENS_FACING_BACK;
        } else if ("external".equals(facing)) {
            wanted = CameraCharacteristics.LENS_FACING_EXTERNAL;
        } else {
            wanted = -1;
            filter = false;
        }
        if (!filter) {
            return ids[0];
        }
        for (String id : ids) {
            Integer lens = manager.getCameraCharacteristics(id)
                    .get(CameraCharacteristics.LENS_FACING);
            if (lens != null && lens == wanted) {
                return id;
            }
        }
        return null;
    }

    private static Context getFakeContext() throws Exception {
        if (sFakeContext != null) {
            return sFakeContext;
        }
        if (Looper.myLooper() == null) {
            Looper.prepare();
        }
        Class<?> atClass = Class.forName("android.app.ActivityThread");
        Constructor<?> ctor = atClass.getDeclaredConstructor();
        ctor.setAccessible(true);
        Object activityThread = ctor.newInstance();
        Field current = atClass.getDeclaredField("sCurrentActivityThread");
        current.setAccessible(true);
        current.set(null, activityThread);
        Field systemThread = atClass.getDeclaredField("mSystemThread");
        systemThread.setAccessible(true);
        systemThread.setBoolean(activityThread, true);
        if (Build.VERSION.SDK_INT >= 31) {
            try {
                Class<?> ccClass = Class.forName("android.app.ConfigurationController");
                Class<?> atiClass = Class.forName("android.app.ActivityThreadInternal");
                Constructor<?> ccCtor = ccClass.getDeclaredConstructor(atiClass);
                ccCtor.setAccessible(true);
                Object controller = ccCtor.newInstance(activityThread);
                Field field = atClass.getDeclaredField("mConfigurationController");
                field.setAccessible(true);
                field.set(activityThread, controller);
            } catch (Throwable ignored) {}
        }
        try {
            Class<?> bindClass = Class.forName("android.app.ActivityThread$AppBindData");
            Constructor<?> bindCtor = bindClass.getDeclaredConstructor();
            bindCtor.setAccessible(true);
            Object bindData = bindCtor.newInstance();
            android.content.pm.ApplicationInfo appInfo = new android.content.pm.ApplicationInfo();
            appInfo.packageName = "com.android.shell";
            Field appInfoField = bindClass.getDeclaredField("appInfo");
            appInfoField.setAccessible(true);
            appInfoField.set(bindData, appInfo);
            Field bound = atClass.getDeclaredField("mBoundApplication");
            bound.setAccessible(true);
            bound.set(activityThread, bindData);
        } catch (Throwable ignored) {}
        Method getSystemContext = atClass.getDeclaredMethod("getSystemContext");
        getSystemContext.setAccessible(true);
        Context system = (Context) getSystemContext.invoke(activityThread);
        if (Build.VERSION.SDK_INT >= 31) {
            sFakeContext = new Api31FakeContext(system);
        } else {
            sFakeContext = new FakeContext(system);
        }
        return sFakeContext;
    }

    private static class FakeContext extends ContextWrapper {
        FakeContext(Context base) {
            super(base);
        }

        @Override
        public String getPackageName() {
            return "com.android.shell";
        }

        @Override
        public String getOpPackageName() {
            return "com.android.shell";
        }

        @Override
        public Context getApplicationContext() {
            return this;
        }

        @Override
        public Context createPackageContext(String packageName, int flags) {
            return this;
        }

        @Override
        public Object getSystemService(String name) {
            Object service = super.getSystemService(name);
            if (service == null) {
                return null;
            }
            if (Context.CLIPBOARD_SERVICE.equals(name)
                    || "semclipboard".equals(name)
                    || Context.ACTIVITY_SERVICE.equals(name)) {
                try {
                    Field field = service.getClass().getDeclaredField("mContext");
                    field.setAccessible(true);
                    field.set(service, this);
                } catch (ReflectiveOperationException e) {
                    throw new RuntimeException(e);
                }
            }
            return service;
        }
    }

    private static final class Api31FakeContext extends FakeContext {
        Api31FakeContext(Context base) {
            super(base);
        }

        @Override
        public android.content.AttributionSource getAttributionSource() {
            android.content.AttributionSource.Builder builder =
                    new android.content.AttributionSource.Builder(2000);
            builder.setPackageName("com.android.shell");
            return builder.build();
        }
    }

    /** Resolve an exact package name or a '?' app-name prefix to a package, or null. */
    public static String resolveAppName(String name) {
        try {
            PackageManager pm = getFakeContext().getPackageManager();
            if (!name.startsWith("?")) {
                pm.getPackageInfo(name, 0);
                return name;
            }
            String prefix = name.substring(1).toLowerCase(Locale.ROOT);
            if (prefix.isEmpty()) {
                return null;
            }
            Intent intent = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
            List<ResolveInfo> apps = pm.queryIntentActivities(intent, 0);
            String best = null;
            String bestLabel = null;
            for (ResolveInfo info : apps) {
                CharSequence label = info.loadLabel(pm);
                if (label == null) {
                    continue;
                }
                String text = label.toString();
                if (!text.toLowerCase(Locale.ROOT).startsWith(prefix)) {
                    continue;
                }
                if (bestLabel == null || text.compareToIgnoreCase(bestLabel) < 0) {
                    bestLabel = text;
                    best = info.activityInfo.packageName;
                }
            }
            return best;
        } catch (Throwable t) {
            return null;
        }
    }

    /** Signal user activity on a display so it does not time out (--keep-active). */
    public static boolean keepActive(int displayId) {
        try {
            android.os.PowerManager pm = (android.os.PowerManager)
                    getFakeContext().getSystemService(Context.POWER_SERVICE);
            if (pm == null) {
                return false;
            }
            long time = android.os.SystemClock.uptimeMillis();
            Class<?> cls = android.os.PowerManager.class;
            try {
                Method m = cls.getMethod("userActivity", int.class, long.class, int.class, int.class);
                m.invoke(pm, displayId, time, 0, 0);
                return true;
            } catch (NoSuchMethodException ignored) {
            }
            try {
                Method m = cls.getMethod("userActivity", long.class, int.class, int.class);
                m.invoke(pm, time, 0, 0);
                return true;
            } catch (NoSuchMethodException ignored) {
            }
            Method m = cls.getMethod("userActivity", long.class, boolean.class);
            m.invoke(pm, time, false);
            return true;
        } catch (Throwable t) {
            return false;
        }
    }

    /** #2: Warm frame GetFrame (Rust AImageReader for 720p, UiAutomation.takeScreenshot otherwise). */
    public static byte[] getFrame(int maxSize, int format, int quality) {        if (maxSize < 0) return new byte[0];
        boolean wantWarmScaled = maxSize > 0 && maxSize <= 720;
        if (wantWarmScaled) {
            try {
                byte[] frame = nativeLatestFrame();
                if (frame != null && frame.length >= 4) {
                    int w = ((frame[0] & 0xFF) << 8) | (frame[1] & 0xFF);
                    int h = ((frame[2] & 0xFF) << 8) | (frame[3] & 0xFF);
                if (w > 0 && h > 0 && maxSize <= Math.max(w, h)) {
                    if (format == 2 && w <= maxSize && h <= maxSize) {
                        return frame;
                    }
                    Bitmap bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
                    bmp.copyPixelsFromBuffer(ByteBuffer.wrap(frame, 4, w * h * 4));
                    int[] scaled = scaleImageToMax(w, h, maxSize);
                    if (scaled == null) {
                        bmp.recycle();
                        return new byte[0];
                    }
                    if (scaled[0] != w || scaled[1] != h) {
                        Bitmap resized = Bitmap.createScaledBitmap(bmp, scaled[0], scaled[1], false);
                        if (resized != bmp) bmp.recycle();
                        bmp = resized;
                        w = scaled[0];
                        h = scaled[1];
                    }
                    if (format == 2) {
                        byte[] out = new byte[4 + w * h * 4];
                        out[0] = (byte) ((w >> 8) & 0xFF);
                        out[1] = (byte) (w & 0xFF);
                        out[2] = (byte) ((h >> 8) & 0xFF);
                        out[3] = (byte) (h & 0xFF);
                        bmp.copyPixelsToBuffer(ByteBuffer.wrap(out, 4, w * h * 4));
                        bmp.recycle();
                        return out;
                    }
                    ByteArrayOutputStream baos = new ByteArrayOutputStream(32 * 1024);
                    baos.write((w >> 8) & 0xFF);
                    baos.write(w & 0xFF);
                    baos.write((h >> 8) & 0xFF);
                    baos.write(h & 0xFF);
                    bmp.compress(format == 1 ? Bitmap.CompressFormat.PNG : Bitmap.CompressFormat.JPEG,
                            Math.max(10, Math.min(100, quality)), baos);
                    bmp.recycle();
                    return baos.toByteArray();
                }
                }
            } catch (Throwable ignored) {}
        }

        // Fallback to UiAutomation.takeScreenshot() on very first frame
        if (sUiAutomation == null) return new byte[0];
        try {
            Bitmap bmp = sUiAutomation.takeScreenshot();
            if (bmp == null) return new byte[0];
            int w = bmp.getWidth();
            int h = bmp.getHeight();
            int[] scaled = scaleImageToMax(w, h, maxSize);
            if (scaled == null) {
                bmp.recycle();
                return new byte[0];
            }
            if (scaled[0] != w || scaled[1] != h) {
                Bitmap resized = Bitmap.createScaledBitmap(bmp, scaled[0], scaled[1], false);
                if (resized != bmp) bmp.recycle();
                bmp = resized;
                w = scaled[0];
                h = scaled[1];
            }
            if (format == 2) {
                byte[] out = new byte[4 + w * h * 4];
                out[0] = (byte) ((w >> 8) & 0xFF);
                out[1] = (byte) (w & 0xFF);
                out[2] = (byte) ((h >> 8) & 0xFF);
                out[3] = (byte) (h & 0xFF);
                bmp.copyPixelsToBuffer(ByteBuffer.wrap(out, 4, w * h * 4));
                bmp.recycle();
                return out;
            }
            ByteArrayOutputStream baos = new ByteArrayOutputStream(32 * 1024);
            baos.write((w >> 8) & 0xFF);
            baos.write(w & 0xFF);
            baos.write((h >> 8) & 0xFF);
            baos.write(h & 0xFF);
            bmp.compress(format == 1 ? Bitmap.CompressFormat.PNG : Bitmap.CompressFormat.JPEG,
                    Math.max(10, Math.min(100, quality)), baos);
            bmp.recycle();
            return baos.toByteArray();
        } catch (Throwable t) {
            return new byte[0];
        }
    }

    private static final int UI_MAX_WINDOWS = 32;
    private static final int UI_MAX_NODES = 400;

    private static final int UI_FLAG_CLICKABLE = 1 << 0;
    private static final int UI_FLAG_LONG_CLICKABLE = 1 << 1;
    private static final int UI_FLAG_ENABLED = 1 << 2;
    private static final int UI_FLAG_FOCUSABLE = 1 << 3;
    private static final int UI_FLAG_FOCUSED = 1 << 4;
    private static final int UI_FLAG_SELECTED = 1 << 5;
    private static final int UI_FLAG_CHECKABLE = 1 << 6;
    private static final int UI_FLAG_CHECKED = 1 << 7;
    private static final int UI_FLAG_SCROLLABLE = 1 << 8;
    private static final int UI_FLAG_EDITABLE = 1 << 9;
    private static final int UI_FLAG_PASSWORD = 1 << 10;
    private static final int UI_FLAG_VISIBLE = 1 << 11;

    private static final int UI_ACTION_CLICK = 1;
    private static final int UI_ACTION_LONG_CLICK = 1 << 1;
    private static final int UI_ACTION_SET_TEXT = 1 << 2;
    private static final int UI_ACTION_SCROLL_FORWARD = 1 << 3;
    private static final int UI_ACTION_SCROLL_BACKWARD = 1 << 4;
    private static final int UI_ACTION_SHOW_ON_SCREEN = 1 << 5;
    private static final int UI_ACTION_EXPAND = 1 << 6;
    private static final int UI_ACTION_COLLAPSE = 1 << 7;
    private static final int UI_ACTION_DISMISS = 1 << 8;
    private static final int UI_ACTION_CHECK = 1 << 9;
    private static final int UI_ACTION_UNCHECK = 1 << 10;
    private static final int UI_ACTION_SELECT = 1 << 11;
    private static final int UI_ACTION_FOCUS = 1 << 12;
    private static final int UI_ACTION_COPY = 1 << 13;
    private static final int UI_ACTION_PASTE = 1 << 14;
    private static final int UI_ACTION_CUT = 1 << 15;

    // ---- Phase 1 JNI facade: Rust owns the walk, Java only exposes nodes ----

    private static final java.util.HashMap<Long, AccessibilityNodeInfo> sFacadeNodes =
        new java.util.HashMap<Long, AccessibilityNodeInfo>();
    private static java.util.List<AccessibilityWindowInfo> sFacadeWindows = null;
    private static long sFacadeHandle = 1;

    /** Drop every node handle from the previous walk. */
    public static void uiReset() {
        sFacadeNodes.clear();
        sFacadeWindows = null;
    }

    private static long uiHandle(AccessibilityNodeInfo node) {
        if (node == null) return 0;
        long handle = sFacadeHandle++;
        sFacadeNodes.put(Long.valueOf(handle), node);
        return handle;
    }

    /** Windows whose root resolves, fetched once per walk. */
    private static java.util.List<AccessibilityWindowInfo> uiWindows() {
        if (sFacadeWindows == null) {
            java.util.List<AccessibilityWindowInfo> found =
                new java.util.ArrayList<AccessibilityWindowInfo>();
            if (sUiAutomation != null) {
                try {
                    java.util.List<AccessibilityWindowInfo> wins = sUiAutomation.getWindows();
                    if (wins != null) {
                        for (AccessibilityWindowInfo win : wins) {
                            if (win != null && win.getRoot() != null) found.add(win);
                        }
                    }
                } catch (Throwable ignored) {}
            }
            sFacadeWindows = found;
        }
        return sFacadeWindows;
    }

    public static int uiWindowCount() {
        return uiWindows().size();
    }

    private static AccessibilityWindowInfo uiWindow(int index) {
        if (index < 0) return null;
        java.util.List<AccessibilityWindowInfo> wins = uiWindows();
        return index < wins.size() ? wins.get(index) : null;
    }

    /** Packed window props: id, layer, bounds, kind, active|focused<<1, title. */
    public static byte[] uiWindowProps(int index) {
        AccessibilityWindowInfo win = uiWindow(index);
        if (win == null) return null;
        ByteArrayOutputStream out = new ByteArrayOutputStream(64);
        writeIntBe(out, win.getId());
        writeIntBe(out, win.getLayer());
        Rect rect = new Rect();
        win.getBoundsInScreen(rect);
        writeIntBe(out, rect.left);
        writeIntBe(out, rect.top);
        writeIntBe(out, rect.right);
        writeIntBe(out, rect.bottom);
        int kind;
        switch (win.getType()) {
            case AccessibilityWindowInfo.TYPE_APPLICATION: kind = 0; break;
            case AccessibilityWindowInfo.TYPE_INPUT_METHOD: kind = 1; break;
            case AccessibilityWindowInfo.TYPE_SYSTEM: kind = 2; break;
            case AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY: kind = 3; break;
            default: kind = 4;
        }
        out.write(kind);
        out.write((win.isActive() ? 1 : 0) | (win.isFocused() ? 2 : 0));
        String title = "";
        if (Build.VERSION.SDK_INT >= 24) {
            try { title = str(win.getTitle()); } catch (Throwable ignored) {}
        }
        writeStrBe(out, title);
        return out.toByteArray();
    }

    public static long uiWindowRoot(int index) {
        AccessibilityWindowInfo win = uiWindow(index);
        return win == null ? 0 : uiHandle(win.getRoot());
    }

    public static int uiChildCount(long handle) {
        AccessibilityNodeInfo node = sFacadeNodes.get(Long.valueOf(handle));
        return node == null ? 0 : node.getChildCount();
    }

    public static long[] uiChildren(long handle) {
        AccessibilityNodeInfo node = sFacadeNodes.get(Long.valueOf(handle));
        if (node == null) return new long[0];
        int count = node.getChildCount();
        long[] out = new long[count];
        for (int i = 0; i < count; i++) out[i] = uiHandle(node.getChild(i));
        return out;
    }

    /** Packed node props: windowId, bounds, actions, flags, then 7 strings. */
    public static byte[] uiNodeProps(long handle) {
        AccessibilityNodeInfo node = sFacadeNodes.get(Long.valueOf(handle));
        if (node == null) return null;
        ByteArrayOutputStream out = new ByteArrayOutputStream(256);
        writeIntBe(out, node.getWindowId());
        Rect rect = new Rect();
        node.getBoundsInScreen(rect);
        writeIntBe(out, rect.left);
        writeIntBe(out, rect.top);
        writeIntBe(out, rect.right);
        writeIntBe(out, rect.bottom);
        writeIntBe(out, nodeActions(node));
        int flags = (node.isClickable() ? UI_FLAG_CLICKABLE : 0)
            | (node.isLongClickable() ? UI_FLAG_LONG_CLICKABLE : 0)
            | (node.isEnabled() ? UI_FLAG_ENABLED : 0)
            | (node.isFocusable() ? UI_FLAG_FOCUSABLE : 0)
            | (node.isFocused() ? UI_FLAG_FOCUSED : 0)
            | (node.isSelected() ? UI_FLAG_SELECTED : 0)
            | (node.isCheckable() ? UI_FLAG_CHECKABLE : 0)
            | (node.isChecked() ? UI_FLAG_CHECKED : 0)
            | (node.isScrollable() ? UI_FLAG_SCROLLABLE : 0)
            | (node.isEditable() ? UI_FLAG_EDITABLE : 0)
            | (node.isPassword() ? UI_FLAG_PASSWORD : 0)
            | (node.isVisibleToUser() ? UI_FLAG_VISIBLE : 0);
        writeIntBe(out, flags);
        writeStrBe(out, str(node.getViewIdResourceName()));
        writeStrBe(out, str(node.getText()));
        writeStrBe(out, str(node.getContentDescription()));
        String hint = "";
        String stateDesc = "";
        try {
            if (Build.VERSION.SDK_INT >= 26) hint = str(node.getHintText());
            if (Build.VERSION.SDK_INT >= 30) stateDesc = str(node.getStateDescription());
        } catch (Throwable ignored) {}
        writeStrBe(out, hint);
        writeStrBe(out, stateDesc);
        writeStrBe(out, str(node.getClassName()));
        writeStrBe(out, str(node.getPackageName()));
        return out.toByteArray();
    }

    public static boolean uiPerform(long handle, int action, String text) {
        AccessibilityNodeInfo node = sFacadeNodes.get(Long.valueOf(handle));
        if (node == null) return false;
        switch (action) {
            case UI_ACTION_CLICK:
                return node.performAction(AccessibilityNodeInfo.ACTION_CLICK);
            case UI_ACTION_LONG_CLICK:
                return node.performAction(AccessibilityNodeInfo.ACTION_LONG_CLICK);
            case UI_ACTION_SCROLL_FORWARD:
                return node.performAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD);
            case UI_ACTION_SCROLL_BACKWARD:
                return node.performAction(AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD);
            case UI_ACTION_FOCUS:
                return node.performAction(AccessibilityNodeInfo.ACTION_FOCUS);
            case UI_ACTION_SELECT:
                return node.performAction(AccessibilityNodeInfo.ACTION_SELECT);
            case UI_ACTION_SHOW_ON_SCREEN:
                return node.performAction(
                    AccessibilityNodeInfo.AccessibilityAction.ACTION_SHOW_ON_SCREEN.getId());
            case UI_ACTION_EXPAND:
                return node.performAction(AccessibilityNodeInfo.ACTION_EXPAND);
            case UI_ACTION_COLLAPSE:
                return node.performAction(AccessibilityNodeInfo.ACTION_COLLAPSE);
            case UI_ACTION_DISMISS:
                return node.performAction(AccessibilityNodeInfo.ACTION_DISMISS);
            case UI_ACTION_COPY:
                return node.performAction(AccessibilityNodeInfo.ACTION_COPY);
            case UI_ACTION_PASTE:
                return node.performAction(AccessibilityNodeInfo.ACTION_PASTE);
            case UI_ACTION_CUT:
                return node.performAction(AccessibilityNodeInfo.ACTION_CUT);
            case UI_ACTION_SET_TEXT:
                android.os.Bundle args = new android.os.Bundle();
                args.putCharSequence(
                    AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text);
                return node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args);
            default:
                return false;
        }
    }

    private static String str(CharSequence value) {
        return value == null ? "" : value.toString();
    }

    private static int nodeActions(AccessibilityNodeInfo node) {
        int actions = 0;
        try {
            if (node.isClickable()) actions |= UI_ACTION_CLICK;
            if (node.isLongClickable()) actions |= UI_ACTION_LONG_CLICK;
            for (AccessibilityNodeInfo.AccessibilityAction action : node.getActionList()) {
                int id = action.getId();
                if (id == AccessibilityNodeInfo.ACTION_SET_TEXT) actions |= UI_ACTION_SET_TEXT;
                else if (id == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) actions |= UI_ACTION_SCROLL_FORWARD;
                else if (id == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD) actions |= UI_ACTION_SCROLL_BACKWARD;
                else if (id == AccessibilityNodeInfo.ACTION_EXPAND) actions |= UI_ACTION_EXPAND;
                else if (id == AccessibilityNodeInfo.ACTION_COLLAPSE) actions |= UI_ACTION_COLLAPSE;
                else if (id == AccessibilityNodeInfo.ACTION_DISMISS) actions |= UI_ACTION_DISMISS;
                else if (id == AccessibilityNodeInfo.ACTION_SELECT) actions |= UI_ACTION_SELECT;
                else if (id == AccessibilityNodeInfo.ACTION_FOCUS) actions |= UI_ACTION_FOCUS;
                else if (id == AccessibilityNodeInfo.ACTION_COPY) actions |= UI_ACTION_COPY;
                else if (id == AccessibilityNodeInfo.ACTION_PASTE) actions |= UI_ACTION_PASTE;
                else if (id == AccessibilityNodeInfo.ACTION_CUT) actions |= UI_ACTION_CUT;
            }
        } catch (Throwable ignored) {}
        return actions;
    }

    private static void writeIntBe(ByteArrayOutputStream baos, int v) {
        baos.write((v >> 24) & 0xFF);
        baos.write((v >> 16) & 0xFF);
        baos.write((v >> 8) & 0xFF);
        baos.write(v & 0xFF);
    }

    private static void writeStrBe(ByteArrayOutputStream baos, String s) {
        byte[] b = s.getBytes(StandardCharsets.UTF_8);
        int len = Math.min(b.length, 65535);
        while (len > 0 && len < b.length && (b[len] & 0xC0) == 0x80) {
            len--;
        }
        baos.write((len >> 8) & 0xFF);
        baos.write(len & 0xFF);
        baos.write(b, 0, len);
    }

}

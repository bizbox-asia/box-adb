package com.bizbox.boxagent;

import android.app.UiAutomation;
import android.content.ClipData;
import android.graphics.Bitmap;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.Image;
import android.media.ImageReader;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.media.MediaRecorder;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.Deque;

/**
 * Thin Android shim for `app_process`.
 * Implements #1 (in-RAM getprop + persistent sh), #2 (warm ImageReader GetFrame),
 * #3 (persistent video/control daemon), and #4 (binary P5UI + event cache).
 */
public final class Server {
    private Server() {}

    private static Object sInputManager;
    private static Method sInjectMethod;
    private static Method sGetPhysicalDisplayIds;
    private static Method sGetPhysicalDisplayToken;
    private static Method sSetDisplayPowerMethod;
    private static Object sIClipboard;
    private static Method sSetPrimaryClipMethod;
    private static int sSetPrimaryClipArgCount;
    private static Method sSysPropGet;
    private static UiAutomation sUiAutomation;
    private static volatile boolean sUiDirty = true;
    private static volatile long sUiGeneration = 0;

    /** Rust owns the event journal; Java only forwards accessibility events. */
    private static native void nativeUiEvent(
        long seq, int type, int windowId, String pkg, String cls, String text);
    private static volatile boolean sUiBinDirty = true;
    private static volatile String sCachedUiJson = "[]";
    private static volatile byte[] sCachedUiBin = new byte[]{0, 0};

    private static BufferedWriter sShellIn;
    private static BufferedReader sShellOut;
    private static final Object sShellLock = new Object();

    private static ImageReader sFrameReader;
    private static Object sFrameDisplay;
    private static volatile byte[] sLastFrameRgba;
    private static volatile int sLastFrameW = 0;
    private static volatile int sLastFrameH = 0;
    private static final Object sFrameLock = new Object();

    private static final int MAX_POINTERS = 10;
    private static int sActivePointers = 0;
    private static final long[] sPointerIds = new long[MAX_POINTERS];
    private static final MotionEvent.PointerProperties[] sTouchProps = new MotionEvent.PointerProperties[MAX_POINTERS];
    private static final MotionEvent.PointerCoords[] sTouchCoords = new MotionEvent.PointerCoords[MAX_POINTERS];
    private static long sTouchDownTime = 0;

    static {
        for (int i = 0; i < MAX_POINTERS; i++) {
            sTouchProps[i] = new MotionEvent.PointerProperties();
            sTouchProps[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            sTouchCoords[i] = new MotionEvent.PointerCoords();
        }
    }

    private static native int nativeStartServer(String ctrlSocket);
    private static native int nativeAcceptVideoClient(String vidSocket);
    private static native int nativeSendVideoFrame(
        int width, int height, long ptsUs, boolean isConfig, boolean isKeyframe, byte[] data
    );
    private static native Surface nativeVideoStart(int width, int height, int bitrate, int fps);
    private static native String nativeVideoDrain(int timeoutMs);
    private static native int nativeVideoStream(int sliceMs);
    private static native String nativeVideoStats();
    private static native void nativeVideoStop();
    private static native int nativeAcceptAudioClient(String audSocket);
    private static native int nativeSendAudioFrame(
        int sampleRate, int channels, long ptsUs, byte[] data
    );

    public static void main(String[] args) {
        String libPath = args.length > 0 ? args[0] : "/data/local/tmp/libbox_agent.so";
        String ctrlSocket = args.length > 1 ? args[1] : "pixel5_remote_ctrl";
        String vidSocket = args.length > 2 ? args[2] : "";
        String audSocket = args.length > 3 ? args[3] : "";
        final int maxSize = args.length > 4 ? Integer.parseInt(args[4]) : 1280;

        // Android releases this lock when the owning process exits.
        if (ctrlSocket.matches("box_adb_[0-9a-f]{24}_ctrl")) {
            try (java.io.RandomAccessFile lockFile = new java.io.RandomAccessFile(
                    "/data/local/tmp/" + ctrlSocket + ".lock", "rw");
                 java.nio.channels.FileLock lock = lockFile.getChannel().tryLock()) {
                if (lock != null) {
                    run(libPath, ctrlSocket, vidSocket, audSocket, maxSize);
                }
            } catch (java.io.IOException e) {
                throw new IllegalStateException("Cannot lock agent " + ctrlSocket, e);
            }
            return;
        }
        run(libPath, ctrlSocket, vidSocket, audSocket, maxSize);
    }

    private static void run(String libPath, String ctrlSocket, String vidSocket, String audSocket, int maxSize) {
        prepareLooper();
        initCaches(!ctrlSocket.startsWith("box_adb_m_"));
        System.load(libPath);

        if (!vidSocket.isEmpty()) {
            final String vSock = vidSocket;
            Thread vidThread = new Thread(new Runnable() {
                @Override
                public void run() {
                    runVideoLoop(vSock, maxSize);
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

        if ("1".equals(System.getenv("BOX_VIDEO_PROBE"))) {
            Thread probeThread = new Thread(new Runnable() {
                @Override
                public void run() {
                    try { Thread.sleep(3000); } catch (InterruptedException ignored) {}
                    ndkVideoProbe();
                    javaVideoProbe();
                }
            }, "ndk-video-probe");
            probeThread.setDaemon(true);
            probeThread.start();
        }

        int rc = nativeStartServer(ctrlSocket);
        if (rc != 0) {
            System.err.println("box-agent nativeStartServer failed: " + rc);
        }
        System.exit(rc);
    }

    @SuppressWarnings("deprecation")
    private static void prepareLooper() {
        if (Looper.getMainLooper() == null) {
            Looper.prepareMainLooper();
        }
    }

    private static void initCaches(boolean useUiAutomation) {
        try {
            Class<?> sp = Class.forName("android.os.SystemProperties");
            sSysPropGet = sp.getMethod("get", String.class);
        } catch (Throwable ignored) {}

        try {
            Class<?> imClass = (Build.VERSION.SDK_INT >= 34)
                ? Class.forName("android.hardware.input.InputManagerGlobal")
                : Class.forName("android.hardware.input.InputManager");
            sInputManager = imClass.getMethod("getInstance").invoke(null);
            sInjectMethod = imClass.getMethod("injectInputEvent", InputEvent.class, int.class);
        } catch (Throwable ignored) {}

        for (String className : new String[]{"com.android.server.display.DisplayControl", "android.view.SurfaceControl"}) {
            try {
                Class<?> displayControl = loadDisplayControl(className);
                Method ids = displayControl.getMethod("getPhysicalDisplayIds");
                Method token = displayControl.getMethod("getPhysicalDisplayToken", long.class);
                Class<?> surfaceControl = Class.forName("android.view.SurfaceControl");
                sSetDisplayPowerMethod = surfaceControl.getMethod("setDisplayPowerMode", IBinder.class, int.class);
                sGetPhysicalDisplayIds = ids;
                sGetPhysicalDisplayToken = token;
                break;
            } catch (Throwable ignored) {}
        }

        try {
            Class<?> sm = Class.forName("android.os.ServiceManager");
            IBinder binder = (IBinder) sm.getMethod("getService", String.class).invoke(null, "clipboard");
            Class<?> stub = Class.forName("android.content.IClipboard$Stub");
            sIClipboard = stub.getMethod("asInterface", IBinder.class).invoke(null, binder);
            for (Method m : sIClipboard.getClass().getMethods()) {
                if ("setPrimaryClip".equals(m.getName())) {
                    sSetPrimaryClipMethod = m;
                    sSetPrimaryClipArgCount = m.getParameterTypes().length;
                    break;
                }
            }
        } catch (Throwable ignored) {}

        if (useUiAutomation) {
            try {
                HandlerThread ht = new HandlerThread("box-uiautomation");
                ht.start();
                Class<?> connCls = Class.forName("android.app.UiAutomationConnection");
                Object conn = connCls.getDeclaredConstructor().newInstance();
                Class<?> iface = Class.forName("android.app.IUiAutomationConnection");
                Constructor<UiAutomation> ctor = UiAutomation.class.getDeclaredConstructor(Looper.class, iface);
                ctor.setAccessible(true);
                UiAutomation uia = ctor.newInstance(ht.getLooper(), conn);
                try {
                    Method connectFlags = UiAutomation.class.getDeclaredMethod("connect", int.class);
                    connectFlags.setAccessible(true);
                    connectFlags.invoke(uia, 1); // FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES
                } catch (NoSuchMethodException missing) {
                    Method connect = UiAutomation.class.getDeclaredMethod("connect");
                    connect.setAccessible(true);
                    connect.invoke(uia);
                }
                try {
                    android.accessibilityservice.AccessibilityServiceInfo serviceInfo = uia.getServiceInfo();
                    if (serviceInfo != null) {
                        serviceInfo.flags |= android.accessibilityservice.AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
                                | android.accessibilityservice.AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS;
                        uia.setServiceInfo(serviceInfo);
                    }
                } catch (Throwable ignored) {}
                uia.setOnAccessibilityEventListener(new UiAutomation.OnAccessibilityEventListener() {
                    @Override
                    public void onAccessibilityEvent(AccessibilityEvent event) {
                        int t = event.getEventType();
                        if (t == AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED
                                || t == AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED
                                || t == AccessibilityEvent.TYPE_VIEW_SCROLLED
                                || t == AccessibilityEvent.TYPE_WINDOWS_CHANGED
                                || t == AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED) {
                            sUiDirty = true;
                            sUiBinDirty = true;
                            sUiGeneration++;
                        }
                        recordUiEvent(event, t);
                    }
                });
                sUiAutomation = uia;
            } catch (Throwable ignored) {}
        }

        // #1: Persistent /system/bin/sh worker
        try {
            Process proc = new ProcessBuilder("/system/bin/sh").redirectErrorStream(true).start();
            sShellIn = new BufferedWriter(new OutputStreamWriter(proc.getOutputStream(), StandardCharsets.UTF_8));
            sShellOut = new BufferedReader(new InputStreamReader(proc.getInputStream(), StandardCharsets.UTF_8));
        } catch (Throwable ignored) {}
    }

    private static Class<?> loadDisplayControl(String name) throws ReflectiveOperationException {
        try {
            return Class.forName(name);
        } catch (ClassNotFoundException missing) {
            if (!"com.android.server.display.DisplayControl".equals(name)) throw missing;
            // Android 14+ hosts this API and its JNI outside the app-process classpath.
            String classpath = System.getenv("SYSTEMSERVERCLASSPATH");
            if (classpath == null || classpath.isEmpty()) throw missing;
            Class<?> factory = Class.forName("com.android.internal.os.ClassLoaderFactory");
            Method create = factory.getDeclaredMethod("createClassLoader",
                    String.class, String.class, String.class, ClassLoader.class,
                    int.class, boolean.class, String.class);
            ClassLoader loader = (ClassLoader) create.invoke(null, classpath, null, null,
                    Server.class.getClassLoader(), 0, true, null);
            Class<?> control = loader.loadClass(name);
            Method load = Runtime.class.getDeclaredMethod("loadLibrary0", Class.class, String.class);
            load.setAccessible(true);
            load.invoke(Runtime.getRuntime(), control, "android_servers");
            return control;
        }
    }

    private static int sFramePhysW = 0;
    private static int sFramePhysH = 0;

    private static void ensureWarmFrameReader() {
        synchronized (sFrameLock) {
            int[] phys = queryLogicalSize();
            if (sFrameReader != null && phys[0] == sFramePhysW && phys[1] == sFramePhysH) {
                return;
            }
            if (sFrameDisplay != null) {
                destroyVirtualDisplay(sFrameDisplay);
                sFrameDisplay = null;
            }
            if (sFrameReader != null) {
                try { sFrameReader.close(); } catch (Throwable ignored) {}
                sFrameReader = null;
            }
            HandlerThread ht = null;
            ImageReader reader = null;
            try {
                int[] scaled = scaleImageToMax(phys[0], phys[1], 720);
                if (scaled == null) return;
                final int fw = scaled[0];
                final int fh = scaled[1];
                ht = new HandlerThread("box-frame-reader");
                ht.start();
                Handler handler = new Handler(ht.getLooper());
                reader = ImageReader.newInstance(fw, fh, PixelFormat.RGBA_8888, 2);
                reader.setOnImageAvailableListener(new ImageReader.OnImageAvailableListener() {
                    @Override
                    public void onImageAvailable(ImageReader r) {
                        Image img = null;
                        try {
                            img = r.acquireLatestImage();
                            if (img == null) return;
                            Image.Plane plane = img.getPlanes()[0];
                            ByteBuffer buf = plane.getBuffer();
                            int rowStride = plane.getRowStride();
                            int pixelStride = plane.getPixelStride();
                            byte[] rgba = new byte[fw * fh * 4];
                            if (rowStride == fw * 4 && pixelStride == 4) {
                                buf.get(rgba);
                            } else {
                                byte[] row = new byte[rowStride];
                                for (int y = 0; y < fh; y++) {
                                    buf.position(y * rowStride);
                                    buf.get(row, 0, Math.min(rowStride, buf.remaining()));
                                    System.arraycopy(row, 0, rgba, y * fw * 4, fw * 4);
                                }
                            }
                            sLastFrameW = fw;
                            sLastFrameH = fh;
                            sLastFrameRgba = rgba;
                        } catch (Throwable ignored) {
                        } finally {
                            if (img != null) img.close();
                        }
                    }
                }, handler);
                Object display = createVirtualDisplaySurface("box-fast-frame", phys[0], phys[1], fw, fh, reader.getSurface());
                sFrameDisplay = display;
                sFrameReader = reader;
                sFramePhysW = phys[0];
                sFramePhysH = phys[1];
            } catch (Throwable ignored) {
                if (reader != null) {
                    try { reader.close(); } catch (Throwable ignored2) {}
                }
                if (ht != null) {
                    try { ht.quitSafely(); } catch (Throwable ignored2) {}
                }
            }
        }
    }

    /** #1: Fast shell execution (in-RAM simple getprop + persistent sh pipe). */
    public static String execShell(String cmd) {
        if (cmd == null) return "";
        String trimmed = cmd.trim();
        if (trimmed.startsWith("getprop ") && sSysPropGet != null) {
            String key = trimmed.substring(8).trim();
            if (key.matches("[A-Za-z0-9_.-]+")) {
                try {
                    Object val = sSysPropGet.invoke(null, key);
                    return (val != null ? val.toString() : "") + "\n";
                } catch (Throwable ignored) {}
            }
        }
        synchronized (sShellLock) {
            if (sShellIn == null || sShellOut == null) return "";
            try {
                final String sentinel = "__BOX_SH_DONE_" + Long.toHexString(System.nanoTime()) + "__";
                sShellIn.write(trimmed);
                sShellIn.newLine();
                sShellIn.write("echo " + sentinel);
                sShellIn.newLine();
                sShellIn.flush();
                StringBuilder out = new StringBuilder();
                String line;
                while ((line = sShellOut.readLine()) != null) {
                    if (sentinel.equals(line)) break;
                    out.append(line).append('\n');
                }
                return out.toString();
            } catch (Throwable t) {
                return "";
            }
        }
    }

    private static int[] queryLogicalSize() {
        try {
            Class<?> dmg = Class.forName("android.hardware.display.DisplayManagerGlobal");
            Object inst = dmg.getMethod("getInstance").invoke(null);
            Object info = dmg.getMethod("getDisplayInfo", int.class).invoke(inst, 0);
            if (info != null) {
                Field fw = info.getClass().getField("logicalWidth");
                Field fh = info.getClass().getField("logicalHeight");
                int w = fw.getInt(info);
                int h = fh.getInt(info);
                if (w > 0 && h > 0) return new int[]{w, h};
            }
        } catch (Throwable ignored) {}
        return new int[]{1080, 2340};
    }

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
    private static void ndkVideoProbe() {
        Object display = null;
        Surface surface = null;
        try {
            int[] phys = queryLogicalSize();
            int width = Math.min(640, phys[0]);
            int height = Math.min(480, phys[1]);
            surface = nativeVideoStart(width, height, 2_000_000, 30);
            if (surface == null) {
                System.out.println("ndk-video: nativeVideoStart failed");
                return;
            }
            display = createVirtualDisplaySurface("box-ndk-probe", phys[0], phys[1], width, height, surface);
            System.out.println("ndk-video: display=" + (display != null) + " size=" + width + "x" + height);
            Thread.sleep(1200);
            String stats = nativeVideoDrain(1500);
            System.out.println("ndk-video: " + stats);
        } catch (Throwable t) {
            System.out.println("ndk-video: error " + t);
        } finally {
            destroyVirtualDisplay(display);
            if (surface != null) {
                try { surface.release(); } catch (Throwable ignored) {}
            }
            nativeVideoStop();
        }
    }

    /**
     * NDK video session: Rust owns the H.264 encoder and forwards frames over
     * the video socket, Java only owns the VirtualDisplay.
     * Returns 0 (size changed), 1 (client gone) or -1 (error).
     */
    private static int runNdkVideoSession(int[] phys, int width, int height) {
        Surface surface = null;
        Object display = null;
        int slices = 0;
        try {
            int probeRc = nativeSendVideoFrame(width, height, 0, false, true, new byte[]{1, 2, 3});
            System.out.println("ndk-loop: probe send=" + probeRc);
            surface = nativeVideoStart(width, height, 4_000_000, 30);
            System.out.println("ndk-loop: start=" + (surface != null) + " " + width + "x" + height);
            if (surface == null) return -1;
            display = createVirtualDisplaySurface("box-mirror-ndk", phys[0], phys[1], width, height, surface);
            System.out.println("ndk-loop: display=" + (display != null));
            while (true) {
                int sent = nativeVideoStream(500);
                if (sent < 0) {
                    System.out.println("ndk-loop: stream rc=" + sent);
                    return 1;
                }
                if (slices++ == 3) {
                    System.out.println("ndk-loop: stats " + nativeVideoStats());
                }
                int[] now = queryLogicalSize();
                if (now[0] != phys[0] || now[1] != phys[1]) return 0;
            }
        } catch (Throwable t) {
            return -1;
        } finally {
            destroyVirtualDisplay(display);
            if (surface != null) {
                try { surface.release(); } catch (Throwable ignored) {}
            }
            nativeVideoStop();
        }
    }

    /** Same display + encoder settings as {@link #ndkVideoProbe}, but the Java codec. */
    private static void javaVideoProbe() {
        MediaCodec codec = null;
        Surface surface = null;
        Object display = null;
        try {
            int[] phys = queryLogicalSize();
            int width = Math.min(640, phys[0]);
            int height = Math.min(480, phys[1]);
            MediaFormat fmt = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height);
            fmt.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
            fmt.setInteger(MediaFormat.KEY_BIT_RATE, 2_000_000);
            fmt.setInteger(MediaFormat.KEY_FRAME_RATE, 30);
            fmt.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2);
            fmt.setInteger(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000);
            codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC);
            codec.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            surface = codec.createInputSurface();
            codec.start();
            display = createVirtualDisplaySurface("box-java-probe", phys[0], phys[1], width, height, surface);
            Thread.sleep(1200);

            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
            long firstPts = -1;
            long lastPts = -1;
            int frames = 0;
            int bytes = 0;
            long deadline = SystemClock.uptimeMillis() + 1500;
            while (SystemClock.uptimeMillis() < deadline) {
                int idx = codec.dequeueOutputBuffer(info, 100_000);
                if (idx >= 0) {
                    if (info.size > 0) {
                        frames++;
                        bytes += info.size;
                        if (firstPts < 0) firstPts = info.presentationTimeUs;
                        lastPts = info.presentationTimeUs;
                    }
                    codec.releaseOutputBuffer(idx, false);
                }
            }
            double fps = (frames > 1 && lastPts > firstPts)
                ? (frames - 1) * 1_000_000.0 / (lastPts - firstPts) : 0;
            System.out.println(String.format(
                java.util.Locale.US,
                "java-video: display=%s frames=%d bytes=%d fps=%.1f",
                display != null, frames, bytes, fps));
        } catch (Throwable t) {
            System.out.println("java-video: error " + t);
        } finally {
            destroyVirtualDisplay(display);
            if (codec != null) {
                try { codec.stop(); } catch (Throwable ignored) {}
                try { codec.release(); } catch (Throwable ignored) {}
            }
            if (surface != null) {
                try { surface.release(); } catch (Throwable ignored) {}
            }
        }
    }

    private static void runVideoLoop(String vidSocket, int maxSize) {
        while (true) {
            if (nativeAcceptVideoClient(vidSocket) != 0) {
                return;
            }
            boolean clientAlive = true;
            int consecutiveErrors = 0;
            while (clientAlive) {
                int[] phys = queryLogicalSize();
                int[] enc = scaleToMax(phys[0], phys[1], maxSize);
                if (enc == null) {
                    clientAlive = false;
                    break;
                }
                int width = enc[0];
                int height = enc[1];

                // NDK encoder is the default; BOX_VIDEO_NDK=0 keeps the Java loop.
                if (!"0".equals(System.getenv("BOX_VIDEO_NDK"))) {
                    int rc = runNdkVideoSession(phys, width, height);
                    if (rc == 1) clientAlive = false;
                    continue;
                }

                MediaCodec codec = null;
                Object display = null;
                Surface surface = null;
                try {
                    MediaFormat fmt = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height);
                    fmt.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
                    fmt.setInteger(MediaFormat.KEY_BIT_RATE, 4_000_000);
                    fmt.setInteger(MediaFormat.KEY_FRAME_RATE, 30);
                    fmt.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2);
                    fmt.setInteger(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000);
                    try {
                        if (Build.VERSION.SDK_INT >= 30) {
                            fmt.setInteger(MediaFormat.KEY_LATENCY, 0);
                        }
                        fmt.setInteger(MediaFormat.KEY_PRIORITY, 0);
                        fmt.setInteger("max-bframes", 0);
                        fmt.setInteger(MediaFormat.KEY_OPERATING_RATE, 60);
                    } catch (Throwable ignored) {}

                    codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC);
                    codec.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                    surface = codec.createInputSurface();
                    codec.start();

                    display = createVirtualDisplaySurface("box-mirror", phys[0], phys[1], width, height, surface);

                    MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
                    int frameCounter = 0;
                    while (clientAlive) {
                        if ((++frameCounter % 15) == 0) {
                            int[] now = queryLogicalSize();
                            if (now[0] != phys[0] || now[1] != phys[1]) {
                                break;
                            }
                        }
                        int idx = codec.dequeueOutputBuffer(info, 40_000);
                        if (idx >= 0) {
                            ByteBuffer buf = codec.getOutputBuffer(idx);
                            if (buf != null && info.size > 0) {
                                byte[] bytes = new byte[info.size];
                                buf.position(info.offset);
                                buf.get(bytes);
                                boolean isConfig = (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0;
                                boolean isKey = (info.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0;
                                int rc = nativeSendVideoFrame(width, height, info.presentationTimeUs, isConfig, isKey, bytes);
                                if (rc != 0) {
                                    clientAlive = false;
                                    codec.releaseOutputBuffer(idx, false);
                                    break;
                                }
                                consecutiveErrors = 0;
                            }
                            codec.releaseOutputBuffer(idx, false);
                        }
                    }
                } catch (Throwable t) {
                    if (++consecutiveErrors >= 5) {
                        clientAlive = false;
                    } else {
                        try { Thread.sleep(150); } catch (InterruptedException ignored) {}
                    }
                } finally {
                    if (codec != null) {
                        try { codec.stop(); } catch (Throwable ignored) {}
                        try { codec.release(); } catch (Throwable ignored) {}
                    }
                    if (surface != null) {
                        try { surface.release(); } catch (Throwable ignored) {}
                    }
                    destroyVirtualDisplay(display);
                }
            }
        }
    }

    private static void runAudioLoop(String audSocket) {
        while (true) {
            if (nativeAcceptAudioClient(audSocket) != 0) {
                return;
            }
            final int rate = 48_000;
            final int minBuf = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_STEREO, AudioFormat.ENCODING_PCM_16BIT);
            if (minBuf <= 0) return;
            AudioRecord rec = null;
            try {
                rec = new AudioRecord(
                    MediaRecorder.AudioSource.MIC, rate,
                    AudioFormat.CHANNEL_IN_STEREO, AudioFormat.ENCODING_PCM_16BIT,
                    Math.max(minBuf, 4096)
                );
                rec.startRecording();
                byte[] buf = new byte[2048];
                while (true) {
                    int n = rec.read(buf, 0, buf.length);
                    if (n <= 0) {
                        break;
                    }
                    byte[] slice = new byte[n];
                    System.arraycopy(buf, 0, slice, 0, n);
                    if (nativeSendAudioFrame(rate, 2, SystemClock.elapsedRealtimeNanos() / 1000L, slice) != 0) {
                        break;
                    }
                }
            } catch (Throwable ignored) {
            } finally {
                if (rec != null) {
                    try { rec.stop(); } catch (Throwable ignored) {}
                    try { rec.release(); } catch (Throwable ignored) {}
                }
            }
        }
    }

    private static Object createVirtualDisplaySurface(
        String name, int physW, int physH, int w, int h, Surface surface
    ) throws Exception {
        Class<?> sc = Class.forName("android.view.SurfaceControl");
        Method createDisplay = null;
        try {
            createDisplay = sc.getMethod("createDisplay", String.class, boolean.class);
        } catch (NoSuchMethodException removedOn15) {
            // Android 15 removed SurfaceControl.createDisplay; use DisplayManager.
        }
        if (createDisplay != null) {
            IBinder display = (IBinder) createDisplay.invoke(null, name, false);
            Method openTx = sc.getMethod("openTransaction");
            Method setSurface = sc.getMethod("setDisplaySurface", IBinder.class, Surface.class);
            Method setProjection = sc.getMethod("setDisplayProjection", IBinder.class, int.class, Rect.class, Rect.class);
            Method setLayerStack = sc.getMethod("setDisplayLayerStack", IBinder.class, int.class);
            Method closeTx = sc.getMethod("closeTransaction");

            openTx.invoke(null);
            try {
                setSurface.invoke(null, display, surface);
                setProjection.invoke(null, display, 0, new Rect(0, 0, physW, physH), new Rect(0, 0, w, h));
                setLayerStack.invoke(null, display, 0);
            } finally {
                closeTx.invoke(null);
            }
            return display;
        }
        Class<?> dm = Class.forName("android.hardware.display.DisplayManager");
        Method createVirtual = dm.getMethod(
            "createVirtualDisplay", String.class, int.class, int.class, int.class, Surface.class);
        return createVirtual.invoke(null, name, w, h, 0, surface);
    }

    private static void destroyVirtualDisplay(Object display) {
        if (display == null) return;
        try {
            if (display instanceof IBinder) {
                Class<?> sc = Class.forName("android.view.SurfaceControl");
                sc.getMethod("destroyDisplay", IBinder.class).invoke(null, display);
            } else {
                ((android.hardware.display.VirtualDisplay) display).release();
            }
        } catch (Throwable ignored) {}
    }

    public static boolean setDisplayPower(int mode) {
        try {
            if (sGetPhysicalDisplayIds == null || sGetPhysicalDisplayToken == null
                    || sSetDisplayPowerMethod == null) {
                System.err.println("box-agent: physical display power API unavailable");
                return false;
            }
            long[] ids = (long[]) sGetPhysicalDisplayIds.invoke(null);
            if (ids == null || ids.length == 0) return false;
            boolean anyOk = false;
            for (long id : ids) {
                IBinder token = (IBinder) sGetPhysicalDisplayToken.invoke(null, id);
                if (token != null) {
                    sSetDisplayPowerMethod.invoke(null, token, mode);
                    anyOk = true;
                }
            }
            return anyOk;
        } catch (Throwable t) {
            System.err.println("box-agent: display power failed: " + t);
            if (t.getCause() != null) {
                System.err.println("box-agent: display power cause: " + t.getCause());
            }
            return false;
        }
    }

    public static boolean setClipboard(String text, boolean paste) {
        try {
            if (sIClipboard == null || sSetPrimaryClipMethod == null) {
                return false;
            }
            ClipData clip = ClipData.newPlainText("boxremote", text);
            Object[] args = new Object[sSetPrimaryClipArgCount];
            args[0] = clip;
            if (sSetPrimaryClipArgCount > 1) args[1] = "com.android.shell";
            Class<?>[] pts = sSetPrimaryClipMethod.getParameterTypes();
            for (int i = 2; i < sSetPrimaryClipArgCount; i++) {
                if (pts[i] == int.class) args[i] = 0;
            }
            sSetPrimaryClipMethod.invoke(sIClipboard, args);
            return !paste || injectKey(KeyEvent.KEYCODE_PASTE);
        } catch (Throwable t) {
            return false;
        }
    }

    public static String getClipboard() {
        try {
            if (sIClipboard == null) return null;
            Method m = null;
            for (Method cand : sIClipboard.getClass().getMethods()) {
                if ("getPrimaryClip".equals(cand.getName())) {
                    m = cand;
                    break;
                }
            }
            if (m == null) return null;
            Class<?>[] pts = m.getParameterTypes();
            Object[] args = new Object[pts.length];
            if (pts.length >= 1 && pts[0] == String.class) args[0] = "com.android.shell";
            for (int i = 1; i < pts.length; i++) {
                if (pts[i] == int.class) args[i] = 0;
            }
            Object clipObj = m.invoke(sIClipboard, args);
            if (!(clipObj instanceof ClipData)) return "";
            ClipData clip = (ClipData) clipObj;
            if (clip.getItemCount() <= 0) return "";
            CharSequence cs = clip.getItemAt(0).getText();
            return cs != null ? cs.toString() : "";
        } catch (Throwable t) {
            return null;
        }
    }

    public static boolean injectTouch(int action, long pointerId, int x, int y) {
        try {
            long now = SystemClock.uptimeMillis();
            synchronized (sTouchProps) {
                int idx = -1;
                for (int i = 0; i < sActivePointers; i++) {
                    if (sPointerIds[i] == pointerId) {
                        idx = i;
                        break;
                    }
                }

                int meAction;
                if (action == 0) {
                    if (idx < 0) {
                        if (sActivePointers >= MAX_POINTERS) return false;
                        idx = sActivePointers++;
                        sPointerIds[idx] = pointerId;
                    }
                    sTouchProps[idx].id = (int) (pointerId & 31);
                    sTouchProps[idx].toolType = MotionEvent.TOOL_TYPE_FINGER;
                    sTouchCoords[idx].x = x;
                    sTouchCoords[idx].y = y;
                    sTouchCoords[idx].pressure = 1f;
                    sTouchCoords[idx].size = 1f;
                    if (sActivePointers == 1) {
                        sTouchDownTime = now;
                        meAction = MotionEvent.ACTION_DOWN;
                    } else {
                        meAction = MotionEvent.ACTION_POINTER_DOWN | (idx << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
                    }
                    MotionEvent event = MotionEvent.obtain(
                        sTouchDownTime, now, meAction, sActivePointers, sTouchProps, sTouchCoords,
                        0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0
                    );
                    boolean ok = injectInputEvent(event);
                    event.recycle();
                    return ok;
                } else if (action == 2) {
                    if (idx < 0) return false;
                    sTouchCoords[idx].x = x;
                    sTouchCoords[idx].y = y;
                    MotionEvent event = MotionEvent.obtain(
                        sTouchDownTime, now, MotionEvent.ACTION_MOVE, sActivePointers, sTouchProps, sTouchCoords,
                        0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0
                    );
                    boolean ok = injectInputEvent(event);
                    event.recycle();
                    return ok;
                } else {
                    if (idx < 0) return false;
                    sTouchCoords[idx].x = x;
                    sTouchCoords[idx].y = y;
                    sTouchCoords[idx].pressure = 0f;
                    meAction = (sActivePointers == 1)
                        ? MotionEvent.ACTION_UP
                        : (MotionEvent.ACTION_POINTER_UP | (idx << MotionEvent.ACTION_POINTER_INDEX_SHIFT));
                    MotionEvent event = MotionEvent.obtain(
                        sTouchDownTime, now, meAction, sActivePointers, sTouchProps, sTouchCoords,
                        0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0
                    );
                    boolean ok = injectInputEvent(event);
                    event.recycle();
                    for (int i = idx; i < sActivePointers - 1; i++) {
                        sPointerIds[i] = sPointerIds[i + 1];
                        sTouchProps[i].id = sTouchProps[i + 1].id;
                        sTouchCoords[i].x = sTouchCoords[i + 1].x;
                        sTouchCoords[i].y = sTouchCoords[i + 1].y;
                        sTouchCoords[i].pressure = sTouchCoords[i + 1].pressure;
                        sTouchCoords[i].size = sTouchCoords[i + 1].size;
                    }
                    sActivePointers--;
                    return ok;
                }
            }
        } catch (Throwable t) {
            return false;
        }
    }

    public static boolean injectMouse(int action, int buttons, int x, int y) {
        try {
            long now = SystemClock.uptimeMillis();
            int meAction;
            switch (action) {
                case 0: meAction = MotionEvent.ACTION_HOVER_MOVE; break;
                case 1: meAction = MotionEvent.ACTION_DOWN; break;
                case 2: meAction = MotionEvent.ACTION_UP; break;
                default: meAction = MotionEvent.ACTION_MOVE; break;
            }
            MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[1];
            props[0] = new MotionEvent.PointerProperties();
            props[0].id = 0;
            props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
            MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
            coords[0] = new MotionEvent.PointerCoords();
            coords[0].x = x;
            coords[0].y = y;
            coords[0].pressure = (action == 2 || action == 0) ? 0f : 1f;
            MotionEvent event = MotionEvent.obtain(
                now, now, meAction, 1, props, coords,
                0, buttons, 1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0
            );
            boolean ok = injectInputEvent(event);
            event.recycle();
            return ok;
        } catch (Throwable t) {
            return false;
        }
    }

    /** #2: Warm ImageReader GetFrame (uses 720p cache when maxSize <= 720, native takeScreenshot when maxSize == 0 or > 720). */
    public static byte[] getFrame(int maxSize, int format, int quality) {
        if (maxSize < 0) return new byte[0];
        boolean wantWarmScaled = maxSize > 0 && maxSize <= 720;
        if (wantWarmScaled) {
            ensureWarmFrameReader();
            try {
                byte[] rgba = sLastFrameRgba;
                int w = sLastFrameW;
                int h = sLastFrameH;
                if (rgba != null && w > 0 && h > 0 && maxSize <= Math.max(w, h)) {
                    if (format == 2 && w <= maxSize && h <= maxSize) {
                        byte[] out = new byte[4 + rgba.length];
                        out[0] = (byte) ((w >> 8) & 0xFF);
                        out[1] = (byte) (w & 0xFF);
                        out[2] = (byte) ((h >> 8) & 0xFF);
                        out[3] = (byte) (h & 0xFF);
                        System.arraycopy(rgba, 0, out, 4, rgba.length);
                        return out;
                    }
                    Bitmap bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
                    bmp.copyPixelsFromBuffer(ByteBuffer.wrap(rgba));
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

    private static final MotionEvent.PointerProperties[] sScrollProps = { new MotionEvent.PointerProperties() };
    private static final MotionEvent.PointerCoords[] sScrollCoords = { new MotionEvent.PointerCoords() };

    public static boolean injectScroll(int x, int y, int hscroll, int vscroll) {
        try {
            long now = SystemClock.uptimeMillis();
            synchronized (sScrollProps) {
                sScrollProps[0].clear();
                sScrollProps[0].id = 0;
                sScrollProps[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
                sScrollCoords[0].clear();
                sScrollCoords[0].x = x;
                sScrollCoords[0].y = y;
                sScrollCoords[0].setAxisValue(MotionEvent.AXIS_HSCROLL, hscroll);
                sScrollCoords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, vscroll);
                MotionEvent event = MotionEvent.obtain(
                    now, now, MotionEvent.ACTION_SCROLL, 1, sScrollProps, sScrollCoords,
                    0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0
                );
                boolean ok = injectInputEvent(event);
                event.recycle();
                return ok;
            }
        } catch (Throwable t) {
            return false;
        }
    }

    public static boolean injectKey(int keycode) {
        return injectKeyMeta(keycode, 0);
    }

    public static boolean injectKeyMeta(int keycode, int metastate) {
        try {
            long now = SystemClock.uptimeMillis();
            KeyEvent down = new KeyEvent(now, now, KeyEvent.ACTION_DOWN, keycode, 0, metastate, KeyCharacterMap.VIRTUAL_KEYBOARD, 0);
            KeyEvent up = new KeyEvent(now, now, KeyEvent.ACTION_UP, keycode, 0, metastate, KeyCharacterMap.VIRTUAL_KEYBOARD, 0);
            return injectInputEvent(down) && injectInputEvent(up);
        } catch (Throwable t) {
            return false;
        }
    }

    private static boolean injectInputEvent(InputEvent event) throws Exception {
        if (sInputManager == null || sInjectMethod == null) return false;
        return Boolean.TRUE.equals(sInjectMethod.invoke(sInputManager, event, 0));
    }

    private static volatile int sLastUiWindowId = -1;
    private static volatile String sLastUiPackage = "";

    private static AccessibilityNodeInfo resolveActiveRoot() {
        if (sUiAutomation == null) return null;
        AccessibilityNodeInfo root = null;
        try {
            java.util.List<AccessibilityWindowInfo> wins = sUiAutomation.getWindows();
            if (wins != null) {
                for (AccessibilityWindowInfo win : wins) {
                    if (win != null && win.isActive() && win.isFocused()
                            && win.getType() == AccessibilityWindowInfo.TYPE_APPLICATION) {
                        root = win.getRoot();
                        if (root != null) break;
                    }
                }
            }
        } catch (Throwable ignored) {}
        if (root == null) {
            root = sUiAutomation.getRootInActiveWindow();
        }
        if (root != null) {
            int wid = root.getWindowId();
            CharSequence p = root.getPackageName();
            String pkg = p != null ? p.toString() : "";
            if (wid != sLastUiWindowId || !pkg.equals(sLastUiPackage)) {
                sLastUiWindowId = wid;
                sLastUiPackage = pkg;
                sUiBinDirty = true;
                sUiDirty = true;
                sUiGeneration++;
            }
        }
        return root;
    }

    /** #4: Binary P5UI tree export with event + active-window cache. */
    public static byte[] getUiTreeBin() {
        try {
            return getUiTreeBin(resolveActiveRoot(), false);
        } catch (Throwable error) {
            return new byte[]{0, 0};
        }
    }

    public static byte[] getUiSnapshot(boolean refresh) {
        try {
            AccessibilityNodeInfo root = resolveActiveRoot();
            if (root == null) return null;
            CharSequence name = root.getPackageName();
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            writeStrBe(out, name == null ? "" : name.toString());
            byte[] nodes = getUiTreeBin(root, refresh);
            out.write(nodes, 0, nodes.length);
            return out.toByteArray();
        } catch (Throwable error) {
            return null;
        }
    }

    private static void recordUiEvent(AccessibilityEvent event, int type) {
        try {
            String text = "";
            java.util.List<CharSequence> parts = event.getText();
            if (parts != null && !parts.isEmpty()) {
                StringBuilder sb = new StringBuilder();
                for (CharSequence part : parts) sb.append(part);
                text = sb.toString();
            }
            nativeUiEvent(
                0L,
                type,
                event.getWindowId(),
                event.getPackageName() == null ? "" : event.getPackageName().toString(),
                event.getClassName() == null ? "" : event.getClassName().toString(),
                text);
        } catch (Throwable ignored) {
            // Old .so without the native sink: events are simply not journaled.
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

    private static final class UiRec {
        int windowId;
        int parent;
        int depth;
        int actions;
        int left, top, right, bottom;
        int flags;
        String id, text, desc, hint, stateDesc, cls, pkg, path;
    }

    // ---- Phase 1 JNI facade: Rust owns the walk, Java only exposes nodes ----

    private static final java.util.HashMap<Long, AccessibilityNodeInfo> sFacadeNodes =
        new java.util.HashMap<Long, AccessibilityNodeInfo>();
    private static long sFacadeHandle = 1;

    /** Monotonic counter bumped whenever the UI tree may have changed. */
    public static long uiGeneration() {
        return sUiGeneration;
    }

    /** Drop every node handle from the previous walk. */
    public static void uiReset() {
        sFacadeNodes.clear();
    }

    private static long uiHandle(AccessibilityNodeInfo node) {
        if (node == null) return 0;
        long handle = sFacadeHandle++;
        sFacadeNodes.put(Long.valueOf(handle), node);
        return handle;
    }

    public static int uiWindowCount() {
        if (sUiAutomation == null) return 0;
        try {
            java.util.List<AccessibilityWindowInfo> wins = sUiAutomation.getWindows();
            if (wins == null) return 0;
            int count = 0;
            for (AccessibilityWindowInfo win : wins) {
                if (win != null && win.getRoot() != null) count++;
            }
            return count;
        } catch (Throwable ignored) {
            return 0;
        }
    }

    private static AccessibilityWindowInfo uiWindow(int index) {
        if (sUiAutomation == null || index < 0) return null;
        try {
            java.util.List<AccessibilityWindowInfo> wins = sUiAutomation.getWindows();
            if (wins == null) return null;
            int seen = 0;
            for (AccessibilityWindowInfo win : wins) {
                if (win == null || win.getRoot() == null) continue;
                if (seen++ == index) return win;
            }
        } catch (Throwable ignored) {}
        return null;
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

    private static void writeShortBe(ByteArrayOutputStream out, int v) {
        out.write((v >> 8) & 0xFF);
        out.write(v & 0xFF);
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

    /** #4: binary P5UI v2 tree (multi-window, hierarchy, full node attributes). */
    private static byte[] getUiTreeBin(AccessibilityNodeInfo root, boolean refresh) {
        try {
            if (sUiAutomation == null) return new byte[]{0, 0};
            if (!refresh && !sUiBinDirty && sCachedUiBin != null) {
                return sCachedUiBin;
            }

            java.util.List<AccessibilityWindowInfo> windows = null;
            try {
                windows = sUiAutomation.getWindows();
            } catch (Throwable ignored) {}
            java.util.ArrayList<AccessibilityWindowInfo> active =
                new java.util.ArrayList<AccessibilityWindowInfo>();
            if (windows != null) {
                for (AccessibilityWindowInfo win : windows) {
                    if (win != null && win.getRoot() != null) active.add(win);
                }
            }

            java.util.ArrayList<UiRec> recs = new java.util.ArrayList<UiRec>();
            ByteArrayOutputStream winOut = new ByteArrayOutputStream(256);
            Rect rect = new Rect();
            int windowCount = 0;
            if (!active.isEmpty()) {
                for (AccessibilityWindowInfo win : active) {
                    if (windowCount >= UI_MAX_WINDOWS) break;
                    AccessibilityNodeInfo winRoot = win.getRoot();
                    if (winRoot == null) continue;
                    int kind;
                    switch (win.getType()) {
                        case AccessibilityWindowInfo.TYPE_APPLICATION: kind = 0; break;
                        case AccessibilityWindowInfo.TYPE_INPUT_METHOD: kind = 1; break;
                        case AccessibilityWindowInfo.TYPE_SYSTEM: kind = 2; break;
                        case AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY: kind = 3; break;
                        default: kind = 4;
                    }
                    writeIntBe(winOut, win.getId());
                    winOut.write(kind);
                    writeIntBe(winOut, win.getLayer());
                    winOut.write((win.isActive() ? 1 : 0) | (win.isFocused() ? 2 : 0));
                    win.getBoundsInScreen(rect);
                    writeIntBe(winOut, rect.left);
                    writeIntBe(winOut, rect.top);
                    writeIntBe(winOut, rect.right);
                    writeIntBe(winOut, rect.bottom);
                    String title = "";
                    if (Build.VERSION.SDK_INT >= 24) {
                        try { title = str(win.getTitle()); } catch (Throwable ignored) {}
                    }
                    writeStrBe(winOut, title);
                    windowCount++;
                    collectWindowNodes(winRoot, win.getId(), recs);
                }
            } else if (root != null) {
                writeIntBe(winOut, root.getWindowId());
                winOut.write(0);
                writeIntBe(winOut, 0);
                winOut.write(3);
                root.getBoundsInScreen(rect);
                writeIntBe(winOut, rect.left);
                writeIntBe(winOut, rect.top);
                writeIntBe(winOut, rect.right);
                writeIntBe(winOut, rect.bottom);
                writeStrBe(winOut, "");
                windowCount = 1;
                collectWindowNodes(root, root.getWindowId(), recs);
            }

            ByteArrayOutputStream baos = new ByteArrayOutputStream(4096 + recs.size() * 48);
            baos.write(0xFF);
            baos.write(2);
            writeStrBe(baos, ""); // activity is not available from the shim
            baos.write(windowCount);
            baos.write(winOut.toByteArray(), 0, winOut.size());
            writeShortBe(baos, recs.size());
            for (UiRec rec : recs) {
                writeIntBe(baos, rec.windowId);
                writeShortBe(baos, rec.parent & 0xFFFF);
                writeShortBe(baos, rec.depth);
                writeIntBe(baos, rec.actions);
                writeIntBe(baos, rec.left);
                writeIntBe(baos, rec.top);
                writeIntBe(baos, rec.right);
                writeIntBe(baos, rec.bottom);
                writeShortBe(baos, rec.flags);
                writeStrBe(baos, rec.id);
                writeStrBe(baos, rec.text);
                writeStrBe(baos, rec.desc);
                writeStrBe(baos, rec.hint);
                writeStrBe(baos, rec.stateDesc);
                writeStrBe(baos, rec.cls);
                writeStrBe(baos, rec.pkg);
                writeStrBe(baos, rec.path);
            }
            byte[] out = baos.toByteArray();
            sCachedUiBin = out;
            sUiBinDirty = false;
            return out;
        } catch (Throwable t) {
            return new byte[]{0, 0};
        }
    }

    /** Walk one window, keeping the nearest included ancestor as parent. */
    private static void collectWindowNodes(
            AccessibilityNodeInfo windowRoot, int windowId, java.util.ArrayList<UiRec> recs) {
        Deque<Object[]> stack = new ArrayDeque<Object[]>();
        stack.push(new Object[]{windowRoot, -1, 0, "0"});
        Rect rect = new Rect();
        while (!stack.isEmpty() && recs.size() < UI_MAX_NODES) {
            Object[] item = stack.pop();
            AccessibilityNodeInfo node = (AccessibilityNodeInfo) item[0];
            int parent = (Integer) item[1];
            int depth = (Integer) item[2];
            String path = (String) item[3];
            if (node == null || !node.isVisibleToUser()) continue;

            String text = str(node.getText());
            String desc = str(node.getContentDescription());
            String hint = "";
            String stateDesc = "";
            try {
                if (Build.VERSION.SDK_INT >= 26) hint = str(node.getHintText());
                if (Build.VERSION.SDK_INT >= 30) stateDesc = str(node.getStateDescription());
            } catch (Throwable ignored) {}
            String id = str(node.getViewIdResourceName());
            String cls = str(node.getClassName());
            String pkg = str(node.getPackageName());
            int actions = nodeActions(node);

            boolean include = node.isClickable() || node.isLongClickable()
                || node.isScrollable() || node.isEditable() || node.isCheckable()
                || node.isFocusable() || node.isFocused() || node.isSelected()
                || !text.isEmpty() || !desc.isEmpty() || !hint.isEmpty()
                || !stateDesc.isEmpty() || actions != 0;
            int self = parent;
            if (include) {
                UiRec rec = new UiRec();
                rec.windowId = windowId;
                rec.parent = parent;
                rec.depth = depth;
                rec.actions = actions;
                node.getBoundsInScreen(rect);
                rec.left = rect.left;
                rec.top = rect.top;
                rec.right = rect.right;
                rec.bottom = rect.bottom;
                rec.flags = (node.isClickable() ? UI_FLAG_CLICKABLE : 0)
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
                    | UI_FLAG_VISIBLE;
                rec.id = id;
                rec.text = text;
                rec.desc = desc;
                rec.hint = hint;
                rec.stateDesc = stateDesc;
                rec.cls = cls;
                rec.pkg = pkg;
                rec.path = path;
                self = recs.size();
                recs.add(rec);
            }
            for (int i = node.getChildCount() - 1; i >= 0; i--) {
                AccessibilityNodeInfo child = node.getChild(i);
                if (child != null) {
                    stack.push(new Object[]{child, self, depth + 1, path + "/" + i});
                }
            }
        }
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

    public static String getUiTreeJson() {
        if (sUiAutomation == null) return "[]";
        try {
            AccessibilityNodeInfo root = resolveActiveRoot();
            if (root == null) return "[]";
            if (!sUiDirty && sCachedUiJson != null) {
                return sCachedUiJson;
            }
            StringBuilder sb = new StringBuilder(4096);
            sb.append('[');
            Deque<AccessibilityNodeInfo> stack = new ArrayDeque<>();
            stack.push(root);
            Rect rect = new Rect();
            boolean first = true;
            int count = 0;

            while (!stack.isEmpty() && count < 400) {
                AccessibilityNodeInfo node = stack.pop();
                if (!node.isVisibleToUser()) {
                    continue;
                }
                CharSequence txt = node.getText();
                CharSequence desc = node.getContentDescription();
                String id = node.getViewIdResourceName();
                boolean clickable = node.isClickable();

                if (clickable || (txt != null && txt.length() > 0) || (desc != null && desc.length() > 0)) {
                    node.getBoundsInScreen(rect);
                    if (!first) sb.append(',');
                    first = false;
                    sb.append("{\"id\":\"");
                    appendEscaped(sb, id != null ? id : "");
                    sb.append("\",\"text\":\"");
                    appendEscaped(sb, txt != null ? txt.toString() : "");
                    sb.append("\",\"desc\":\"");
                    appendEscaped(sb, desc != null ? desc.toString() : "");
                    sb.append("\",\"clickable\":").append(clickable);
                    sb.append(",\"bounds\":[")
                      .append(rect.left).append(',').append(rect.top).append(',')
                      .append(rect.right).append(',').append(rect.bottom).append("]}");
                    count++;
                }

                for (int i = node.getChildCount() - 1; i >= 0; i--) {
                    AccessibilityNodeInfo child = node.getChild(i);
                    if (child != null) stack.push(child);
                }
            }
            sb.append(']');
            String out = sb.toString();
            sCachedUiJson = out;
            sUiDirty = false;
            return out;
        } catch (Throwable t) {
            return "[]";
        }
    }

    public static String findUiNodeJson(String query) {
        if (sUiAutomation == null || query == null || query.isEmpty()) return "[]";
        try {
            AccessibilityNodeInfo root = resolveActiveRoot();
            if (root == null) return "[]";
            java.util.ArrayList<String[]> selectors = new java.util.ArrayList<String[]>();
            for (String part : query.split(";")) {
                int eq = part.indexOf('=');
                if (eq > 0) {
                    selectors.add(new String[]{part.substring(0, eq).trim(), part.substring(eq + 1).trim()});
                }
            }
            boolean plain = selectors.isEmpty();
            String q = query.toLowerCase();
            Deque<Object[]> stack = new ArrayDeque<Object[]>();
            stack.push(new Object[]{root, "0"});
            Rect rect = new Rect();

            while (!stack.isEmpty()) {
                Object[] item = stack.pop();
                AccessibilityNodeInfo node = (AccessibilityNodeInfo) item[0];
                String path = (String) item[1];
                if (node.isVisibleToUser()) {
                    String tStr = str(node.getText());
                    String dStr = str(node.getContentDescription());
                    String iStr = str(node.getViewIdResourceName());
                    String cStr = str(node.getClassName());
                    boolean match = plain
                        ? (tStr.toLowerCase().contains(q) || dStr.toLowerCase().contains(q)
                            || iStr.toLowerCase().contains(q))
                        : matchesSelectors(node, selectors, tStr, dStr, iStr, cStr);
                    if (match) {
                        node.getBoundsInScreen(rect);
                        StringBuilder sb = new StringBuilder(256);
                        sb.append("[{\"id\":\"");
                        appendEscaped(sb, iStr);
                        sb.append("\",\"text\":\"");
                        appendEscaped(sb, tStr);
                        sb.append("\",\"desc\":\"");
                        appendEscaped(sb, dStr);
                        sb.append("\",\"class\":\"");
                        appendEscaped(sb, cStr);
                        sb.append("\",\"clickable\":").append(node.isClickable());
                        sb.append(",\"enabled\":").append(node.isEnabled());
                        sb.append(",\"scrollable\":").append(node.isScrollable());
                        sb.append(",\"checked\":").append(node.isChecked());
                        sb.append(",\"editable\":").append(node.isEditable());
                        sb.append(",\"password\":").append(node.isPassword());
                        sb.append(",\"actions\":").append(nodeActions(node));
                        sb.append(",\"path\":\"");
                        appendEscaped(sb, path);
                        sb.append("\",\"bounds\":[")
                          .append(rect.left).append(',').append(rect.top).append(',')
                          .append(rect.right).append(',').append(rect.bottom).append("]}]");
                        return sb.toString();
                    }
                }
                for (int i = node.getChildCount() - 1; i >= 0; i--) {
                    AccessibilityNodeInfo child = node.getChild(i);
                    if (child != null) stack.push(new Object[]{child, path + "/" + i});
                }
            }
            return "[]";
        } catch (Throwable t) {
            return "[]";
        }
    }

    private static boolean matchesSelectors(AccessibilityNodeInfo node, java.util.ArrayList<String[]> selectors,
            String text, String desc, String id, String cls) {
        for (String[] sel : selectors) {
            String key = sel[0];
            String value = sel[1];
            switch (key) {
                case "id_suffix": if (!id.endsWith(value)) return false; break;
                case "id_contains": if (!id.contains(value)) return false; break;
                case "text": if (!text.equals(value)) return false; break;
                case "text_contains": if (!text.toLowerCase().contains(value.toLowerCase())) return false; break;
                case "desc_contains": if (!desc.toLowerCase().contains(value.toLowerCase())) return false; break;
                case "class_contains": if (!cls.contains(value)) return false; break;
                case "enabled": if (node.isEnabled() != Boolean.parseBoolean(value)) return false; break;
                case "clickable": if (node.isClickable() != Boolean.parseBoolean(value)) return false; break;
                case "scrollable": if (node.isScrollable() != Boolean.parseBoolean(value)) return false; break;
                case "checked": if (node.isChecked() != Boolean.parseBoolean(value)) return false; break;
                case "editable": if (node.isEditable() != Boolean.parseBoolean(value)) return false; break;
                case "password": if (node.isPassword() != Boolean.parseBoolean(value)) return false; break;
                default: return false;
            }
        }
        return true;
    }

    private static void appendEscaped(StringBuilder sb, String s) {
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '"': sb.append("\\\""); break;
                case '\\': sb.append("\\\\"); break;
                case '\n': sb.append("\\n"); break;
                case '\r': sb.append("\\r"); break;
                case '\t': sb.append("\\t"); break;
                default:
                    if (c >= 0x20) sb.append(c);
            }
        }
    }
}

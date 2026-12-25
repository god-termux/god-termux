package dev.gpui.mobile;

import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.view.View;
import android.view.WindowInsets;
import android.view.accessibility.AccessibilityManager;

/** The only door between Android and Rust. Nothing is decided in Java, see src/java.rs. */
final class Rust implements Runnable, View.OnApplyWindowInsetsListener, AccessibilityManager.AccessibilityStateChangeListener,
        NsdManager.DiscoveryListener, NsdManager.ResolveListener {
    static { System.loadLibrary("terminal_demo"); }

    private final long task;
    Rust(long task) { this.task = task; }

    /** Reports an event. True when Rust has dealt with it. */
    static native boolean on(String event, Object self, Object arg, int number);
    private static native void runTask(long task);

    @Override public void run() { runTask(task); }
    @Override public void onAccessibilityStateChanged(boolean on) { on("accessibility", null, null, on ? 1 : 0); }
    @Override public void onServiceFound(NsdServiceInfo info) { on("nsd found", null, info, 0); }
    @Override public void onServiceLost(NsdServiceInfo info) { on("nsd lost", null, info, 0); }
    @Override public void onServiceResolved(NsdServiceInfo info) { on("nsd resolved", null, info, 0); }
    @Override public void onResolveFailed(NsdServiceInfo info, int error) { on("nsd failed", null, info, error); }
    @Override public void onStartDiscoveryFailed(String type, int error) { on("nsd error", null, null, error); }
    @Override public void onStopDiscoveryFailed(String type, int error) {}
    @Override public void onDiscoveryStarted(String type) {}
    @Override public void onDiscoveryStopped(String type) {}
    @Override public WindowInsets onApplyWindowInsets(View view, WindowInsets insets) {
        on("insets", view, insets, 0);
        return view.onApplyWindowInsets(insets);
    }
}

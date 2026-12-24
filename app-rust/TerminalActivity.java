package dev.gpui.mobile;

import android.app.NativeActivity;
import android.os.Bundle;
import android.view.KeyEvent;

/** The window. Android has to find it as a class; everything it does is in src/jni_bridge.rs. */
public final class TerminalActivity extends NativeActivity {
    @Override protected void onCreate(Bundle state) {
        Rust.on("create", this, null, 0);
        super.onCreate(state);
        Rust.on("created", this, null, 0);
    }
    @Override protected void onResume() { super.onResume(); Rust.on("resume", this, null, 0); }
    @Override protected void onPause() { Rust.on("pause", this, null, 0); super.onPause(); }
    @Override protected void onDestroy() { super.onDestroy(); Rust.on("destroy", this, null, 0); }
    @Override public void onRequestPermissionsResult(int code, String[] names, int[] results) {
        super.onRequestPermissionsResult(code, names, results);
        if (results.length > 0) Rust.on("permissions", this, null, code);
    }
    @Override public boolean dispatchKeyEvent(KeyEvent e) {
        return Rust.on("key", this, e, 0) || super.dispatchKeyEvent(e);
    }
}

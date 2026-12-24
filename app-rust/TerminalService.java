package dev.gpui.mobile;

import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

/** Keeps the process and its sessions alive in the background, see src/service.rs. */
public final class TerminalService extends Service {
    @Override public int onStartCommand(Intent intent, int flags, int id) {
        Rust.on("service", this, intent, 0);
        return START_NOT_STICKY;
    }
    @Override public void onDestroy() { Rust.on("service gone", this, null, 0); super.onDestroy(); }
    @Override public IBinder onBind(Intent intent) { return null; }
}

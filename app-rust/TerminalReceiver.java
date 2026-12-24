package dev.gpui.mobile;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/**
 * Requests from this app's own shell, see src/intake.rs. Not exported, so other apps cannot send them.
 * The build adds a subclass with the class name that the unmodified Termux scripts expect.
 */
public class TerminalReceiver extends BroadcastReceiver {
    @Override public void onReceive(Context context, Intent intent) { Rust.on("receive", context, intent, 0); }
}

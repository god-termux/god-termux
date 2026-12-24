package dev.gpui.mobile;

import android.app.Activity;
import android.os.Bundle;

/** The "Share" target, see src/intake.rs. */
public final class ShareActivity extends Activity {
    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        Rust.on("share", this, getIntent(), state == null ? 0 : 1);
    }
}
